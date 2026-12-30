//! The texture conversion: converts every streamed texture into the
//! `assets` cache before the title starts. The boot
//! runs it when the stamp does not match ([`super::stamp`]), and
//! `enginehook prewarm` runs the same step. Two sources, in order, on the
//! caller's worker pool:
//!
//! - **the store walk** ([`super::walk`]): every page of every `.ttpf`
//!   store under the title root that an earlier stamp does not list with the
//!   same identity, one job per page, progress as a count;
//! - **play's list** ([`super::convert_list`]): what play missed since (a
//!   store the walk did not see, e.g. a later patch), one job per record.
//!
//! Per record, the same code for both:
//!
//! 1. units already stored are counted and skipped;
//! 2. each unit's key is computed again from the record's facts
//!    ([`super::units::unit_key`]) and must equal the recorded one;
//! 3. each archive must still have the identity the key names
//!    ([`super::stored::file_identity_under`] the title root): a changed or
//!    missing archive drops a listed record (its key is never asked again);
//! 4. the reads land in a staging buffer laid out as play's: each at its
//!    staging offset, read from its archive and decoded by play's own
//!    decoder ([`crate::dstorage::title::decode_pool::Decoder`]); the reads must cover the
//!    console image without overlapping, else the record is refused by name
//!    and stays uncached (no guessed byte is ever stored). Only the reads
//!    that hold bytes of a missing unit are done ([`needed`]);
//! 5. each missing unit is converted by play's own detile into its
//!    copyable-footprint image
//!    ([`enginehook_d3d12::texture::stored::ChainSource::convert`]),
//!    GDeflate-compressed ([`PREWARM_LEVEL`]) and stored.
//!
//! **Cross-check**: a listed unit the walk also produced (same archive,
//! descriptor, top mip and subresources) must carry the walk's key; if not,
//! the record is refused by name ([`WALK_MISMATCH`]) and never stored.
//!
//! The list is then rewritten without the records converted, stored or
//! dropped; a record refused for its shape stays listed (play does not list
//! its keys again) and is counted by name at every prewarm.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::os::windows::ffi::OsStringExt;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use enginehook_cache::{AssetStore, Codec as _, GDeflate, Level};
use enginehook_contract::boot_step;
use enginehook_contract::progress::{DiskWork, Signal, note};
use enginehook_contract::refusal::Refusal;
use enginehook_d3d12::texture::stored::ChainSource;
use enginehook_d3d12::workers::Pool;
use windows::Win32::Graphics::Direct3D12::ID3D12Device;

use super::convert_list::{self, Listed, ListedRead, Unit};
use crate::dstorage::title::decode_pool::Decoder;
use crate::dstorage::title::request::{Codec, Read};
use super::stored::{KIND_TEXTURE_MIPS, ReadId, file_identity_under};
use super::units::{unit_bytes, unit_key};
use super::walk::{self, Walked};

/// VINT, 2026-12-30. Prefer faster preparation for new entries. Every
/// GDeflate level has the same lossless stream format. Keep prior units.
pub const PREWARM_LEVEL: Level = Level::Fastest;

/// An archive the record read is no longer where play opened it.
pub const ARCHIVE_MISSING: Refusal = Refusal::new("stored-convert-archive-missing");
/// An archive changed since play keyed on it (size or write time).
pub const ARCHIVE_CHANGED: Refusal = Refusal::new("stored-convert-archive-changed");
/// A read past the archive's end, or a failed read.
pub const ARCHIVE_READ: Refusal = Refusal::new("stored-convert-archive-read");
/// A listed key that the record's own facts do not give again.
pub const KEY_MISMATCH: Refusal = Refusal::new("stored-convert-key");
/// A codec byte no codec has, or a plain read whose sizes differ.
pub const CODEC: Refusal = Refusal::new("stored-convert-codec");
/// The reads leave a byte of the console image unwritten.
pub const UNCOVERED: Refusal = Refusal::new("stored-convert-uncovered");
/// Two reads write the same staging bytes (their order would decide).
pub const OVERLAP: Refusal = Refusal::new("stored-convert-overlap");
/// A record whose sizes do not fit this host.
pub const SIZE: Refusal = Refusal::new("stored-convert-size");
/// A conversion unwound (a defect in a decoder or the detile).
pub const PANICKED: Refusal = Refusal::new("stored-convert-panicked");
/// The caller cancelled the conversion (the progress window closed): what
/// was stored stays, the list is kept and no stamp is written.
pub const CANCELLED: Refusal = Refusal::new("stored-convert-cancelled");
/// A listed unit whose key differs from the store walk's for the same
/// archive, descriptor, top mip and subresources.
pub const WALK_MISMATCH: Refusal = Refusal::new("stored-convert-walk-mismatch");

/// What one source of the prewarm did.
#[derive(Debug, Default)]
pub struct Section {
    /// Records (walk: one per page and read stream; list: one per upgrade).
    pub records: usize,
    /// Units the records hold (one DirectStorage load each in play).
    pub units: usize,
    /// The most units one record holds.
    pub max_units: usize,
    /// Units converted and stored (dry run: that would be).
    pub converted: usize,
    /// Units already stored.
    pub already: usize,
    /// Units the walk could not key (`prewarm-unit-unkeyed`).
    pub unkeyed: usize,
    /// Records (walk: pages) refused, by refusal name.
    pub refused: BTreeMap<&'static str, usize>,
    /// Actual source requests for missing units, excluding metadata probes.
    pub source_reads: u64,
    pub source_bytes: u64,
    /// Converted image bytes and their stored (compressed) bytes (dry run:
    /// the console bytes of the units to convert, nothing stored).
    pub raw_bytes: u64,
    pub stored_bytes: u64,
}

/// What the prewarm did.
#[derive(Debug, Default)]
pub struct Report {
    /// `.ttpf` stores walked, and their pages; stores an earlier stamp
    /// lists unchanged (not walked).
    pub stores: usize,
    pub unchanged: usize,
    pub pages: usize,
    pub walk: Section,
    pub list: Section,
    /// Listed records dropped (their archive changed) and left listed.
    pub dropped: usize,
    pub kept: usize,
}

/// One record's outcome.
#[derive(Clone, Copy, Debug, Default)]
struct Outcome {
    converted: usize,
    source_reads: u64,
    source_bytes: u64,
    already: usize,
    raw: u64,
    stored: u64,
    refused: Option<Refusal>,
}

/// Whether a refused record leaves the list: its key can never be asked
/// again (the archive changed) or its record is not one play wrote.
pub fn drops(refusal: Refusal) -> bool {
    refusal == ARCHIVE_MISSING || refusal == ARCHIVE_CHANGED || refusal == KEY_MISMATCH
}

/// The staging length of `reads` landing a console image of `image` bytes
/// (pure): every image byte written by exactly one read, else [`UNCOVERED`]
/// or [`OVERLAP`]. Reads may end past the image (play's staging does).
pub fn staging_len(reads: &[ReadId], image: usize) -> Result<usize, Refusal> {
    let mut spans = reads
        .iter()
        .map(|r| {
            let start = usize::try_from(r.staging_offset).map_err(|_| SIZE)?;
            let end = start.checked_add(r.destination_size as usize).ok_or(SIZE)?;
            Ok((start, end))
        })
        .collect::<Result<Vec<_>, Refusal>>()?;
    spans.sort_unstable();
    let mut covered = 0;
    for &(start, end) in &spans {
        if start < covered {
            return Err(OVERLAP);
        }
        if start > covered && start < image {
            return Err(UNCOVERED);
        }
        covered = end;
    }
    if covered < image {
        return Err(UNCOVERED);
    }
    Ok(covered.max(image))
}

/// The bytes of `u` in the record's staged image (pure).
fn staged(listed: &Listed, u: &Unit) -> Result<(u64, u64), Refusal> {
    let (desc, layout) = crate::dstorage::textures::stream::desc_shape(&listed.desc)?;
    let texture = crate::dstorage::textures::stream::StreamTexture { desc, format: u32::from(listed.desc[7]), layout };
    let layout = crate::dstorage::textures::stream::chain_layout(&texture, listed.top)?;
    Ok(unit_bytes(&layout, desc.mips, listed.top, u.id.first, u.id.count))
}

/// Whether `read` holds a byte of one of the `wanted` ranges (pure).
fn needed(read: &ReadId, wanted: &[(u64, u64)]) -> bool {
    let end = read.staging_offset + u64::from(read.destination_size);
    wanted.iter().any(|&(lo, hi)| read.staging_offset < hi && lo < end)
}

/// A default Windows file handle serializes synchronous offset reads. Open
/// independent handles lazily per archive and reader, never via try_clone.
/// A worker uses one reader for the entire record. With one reader this
/// retains the original scheduling and handle count.
type OpenFile = Arc<Result<std::fs::File, Refusal>>;
type Reader = Mutex<HashMap<Vec<u16>, OpenFile>>;

struct Archives {
    root: Vec<u16>,
    readers: Vec<Reader>,
}

impl Archives {
    fn new(root: Vec<u16>, readers: usize) -> Self {
        Self { root, readers: (0..readers.clamp(1, 8)).map(|_| Reader::default()).collect() }
    }

    fn open(&self, reader: usize, path: &[u16], archive: u64) -> Result<OpenFile, Refusal> {
        let mut map = self.readers[reader % self.readers.len()].lock().unwrap_or_else(|p| p.into_inner());
        let entry = map.get(path).cloned().unwrap_or_else(|| {
            let opened = Arc::new(std::fs::File::open(std::ffi::OsString::from_wide(path)).map_err(|_| ARCHIVE_MISSING));
            map.insert(path.to_vec(), opened.clone());
            opened
        });
        drop(map);
        if let Err(refusal) = entry.as_ref() {
            return Err(*refusal);
        }
        if file_identity_under(&self.root, path) != archive {
            return Err(ARCHIVE_CHANGED);
        }
        Ok(entry)
    }

    // All split chunks for a page normally identify the same file. Check
    // every distinct run of paths and identities, even for skipped reads.
    // Never carry a validation result across records or past the final stamp.
    fn for_record(&self, reader: usize, reads: &[ListedRead]) -> Result<Vec<OpenFile>, Refusal> {
        let mut files: Vec<OpenFile> = Vec::with_capacity(reads.len());
        for (index, read) in reads.iter().enumerate() {
            let file = if index != 0 && reads[index - 1].path == read.path && reads[index - 1].id.archive == read.id.archive {
                files[index - 1].clone()
            } else {
                self.open(reader, &read.path, read.id.archive)?
            };
            files.push(file);
        }
        Ok(files)
    }
}

fn read_at(file: &std::fs::File, mut offset: u64, mut out: &mut [u8]) -> Result<(), Refusal> {
    use std::os::windows::fs::FileExt;
    let _disk = DiskWork::enter();
    while !out.is_empty() {
        let n = file.seek_read(out, offset).map_err(|_| ARCHIVE_READ)?;
        if n == 0 {
            return Err(ARCHIVE_READ);
        }
        offset += n as u64;
        out = &mut out[n..];
    }
    Ok(())
}

thread_local! {
    /// The converting thread's decoder, source buffer, image and codec.
    static WORK: RefCell<Work> = RefCell::new(Work::default());
}

#[derive(Default)]
struct Work {
    decoder: Decoder,
    source: Vec<u8>,
    staging: Vec<u8>,
    image: Vec<u8>,
    packed: Vec<u8>,
    codec: Option<GDeflate>,
}

/// Lands `read` in `staging` (play's layout) from `file`.
fn land(work: &mut Work, file: &std::fs::File, read: &ListedRead) -> Result<(), Refusal> {
    let id = read.id;
    let codec = Codec::of_code(id.codec).ok_or(CODEC)?;
    let at = usize::try_from(id.staging_offset).map_err(|_| SIZE)?;
    let len = id.destination_size as usize;
    let destination = work.staging.get_mut(at..at + len).ok_or(SIZE)?;
    if codec == Codec::Plain {
        if id.source_size != id.destination_size {
            return Err(CODEC);
        }
        return read_at(file, id.offset, destination);
    }
    work.source.clear();
    enginehook_telemetry::zeroed!(PREWARM_READ, id.source_size, work.source.resize(id.source_size as usize, 0));
    read_at(file, id.offset, &mut work.source)?;
    let read = Read { codec, offset: id.offset, source_size: id.source_size, destination: destination.as_mut_ptr(), destination_size: id.destination_size };
    work.decoder.decode(&work.source, read)
}

/// What every conversion shares.
struct Context<'a> {
    cache: &'a AssetStore,
    /// `None`: a dry run (nothing read, converted or stored).
    device: Option<SharedDevice<'a>>,
    archives: Archives,
    dll_dir: &'a Path,
}

/// Converts one record (see the module).
fn convert(listed: &Listed, ctx: &Context<'_>) -> Outcome {
    let todo: Vec<&Unit> = listed.units.iter().filter(|u| !ctx.cache.contains(u.key)).collect();
    let mut outcome = Outcome { already: listed.units.len() - todo.len(), ..Outcome::default() };
    if todo.is_empty() {
        return outcome;
    }
    let converted = WORK.with_borrow_mut(|work| convert_units(listed, &todo, work, ctx, &mut outcome));
    if let Err(refusal) = converted {
        outcome.refused = Some(refusal);
    }
    outcome
}

fn convert_units(listed: &Listed, todo: &[&Unit], work: &mut Work, ctx: &Context<'_>, outcome: &mut Outcome) -> Result<(), Refusal> {
    for u in &listed.units {
        if unit_key(&listed.desc, &listed.facts, &u.id) != u.key || listed.reads.iter().any(|r| r.id.archive != u.id.archive) {
            return Err(KEY_MISMATCH);
        }
    }
    let reader = enginehook_d3d12::workers::worker_index().map_or(0, |i| i + 1);
    let files = ctx.archives.for_record(reader, &listed.reads)?;
    let ids: Vec<ReadId> = listed.reads.iter().map(|r| r.id).collect();
    let image = usize::try_from(listed.image).map_err(|_| SIZE)?;
    let len = staging_len(&ids, image)?;
    let Some(device) = &ctx.device else {
        // The dry run: what would be converted, in console bytes.
        outcome.converted += todo.len();
        outcome.raw += todo.iter().map(|u| u.id.size).sum::<u64>();
        return Ok(());
    };
    work.staging.clear();
    enginehook_telemetry::zeroed!(PREWARM_IMAGE, len, work.staging.resize(len, 0));
    let wanted = todo.iter().map(|u| staged(listed, u)).collect::<Result<Vec<_>, Refusal>>()?;
    for (read, file) in listed.reads.iter().zip(&files).filter(|(r, _)| needed(&r.id, &wanted)) {
        let file = file.as_ref().as_ref().map_err(|r| *r)?;
        land(work, file, read)?;
        outcome.source_reads += 1;
        outcome.source_bytes += u64::from(read.id.source_size);
        note(Signal::Convert);
    }
    if work.codec.is_none() {
        // One thread each: the conversion's count is the number of workers.
        work.codec = Some(GDeflate::load(ctx.dll_dir, 1, PREWARM_LEVEL)?);
    }
    let plan = listed.facts.plan();
    let source = ChainSource::new(&plan, &work.staging[..image], listed.top)?;
    for u in todo {
        source.convert(device.0, u.id.first, u.id.count, &mut work.image)?;
        let raw_len = u32::try_from(work.image.len()).map_err(|_| SIZE)?;
        let mut packed = std::mem::take(&mut work.packed);
        packed.clear();
        work.codec.as_ref().ok_or(SIZE)?.compress(&work.image, &mut packed)?;
        outcome.raw += u64::from(raw_len);
        outcome.stored += packed.len() as u64;
        ctx.cache.put_wait(u.key, KIND_TEXTURE_MIPS, raw_len, packed)?;
        note(Signal::Convert);
        outcome.converted += 1;
    }
    Ok(())
}

/// The device the conversion asks for footprints (`GetCopyableFootprints`
/// is free-threaded on a D3D12 device).
struct SharedDevice<'a>(&'a ID3D12Device);
// SAFETY: D3D12 device methods are free-threaded.
unsafe impl Sync for SharedDevice<'_> {}

/// A unit's place: archive, descriptor, top mip, subresources (the
/// cross-check's index).
type Place = (u64, [u8; 14], u32, u32, u32);

fn place(listed: &Listed, u: &Unit) -> Place {
    (u.id.archive, listed.desc, listed.top, u.id.first, u.id.count)
}

fn tally(section: &mut Section, listed: &Listed, o: &Outcome) {
    section.records += 1;
    section.units += listed.units.len();
    section.max_units = section.max_units.max(listed.units.len());
    section.source_reads += o.source_reads;
    section.source_bytes += o.source_bytes;
    section.converted += o.converted;
    section.already += o.already;
    section.raw_bytes += o.raw;
    section.stored_bytes += o.stored;
}

fn run_guarded(f: impl FnOnce() -> Outcome) -> Outcome {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).unwrap_or(Outcome { refused: Some(PANICKED), ..Outcome::default() })
}

/// Where the conversion is: the source (`store walk`, `play's list`), its
/// position among the sources, their count, and jobs done / total of it.
/// Must stay cheap.
pub type Progress<'a> = &'a (dyn Fn(&str, usize, usize, u64, u64) + Sync);

/// The sources, in order.
pub const SOURCES: [&str; 2] = ["store walk", "play's list"];

/// The prewarm of the cache under `cache_root` for the title image
/// `image_hash` installed at `title_dir` (see the module), on `pool`.
/// `device` `None` is a dry run: every store and the list are walked and
/// keyed and the cache is asked, nothing is read, converted or stored and
/// the list is kept. `dll_dir` holds `dstorage.dll` (the GDeflate codec).
/// Stores whose identity is in `unchanged` are not walked, unless the cache
/// starts empty. `cancel` is checked per job: when set, the jobs left do
/// nothing, what was stored is finished and [`CANCELLED`] answered. Every store opened, read landed, unit
/// stored and job finished is a watchdog signal ([`Signal::Convert`]).
#[allow(clippy::too_many_arguments)]
pub fn prewarm(
    device: Option<&ID3D12Device>,
    pool: &Pool,
    cache_root: &Path,
    image_hash: &str,
    title_dir: &Path,
    dll_dir: &Path,
    unchanged: &[u64],
    cancel: &AtomicBool,
    progress: Progress,
) -> Result<Report, Refusal> {
    use std::os::windows::ffi::OsStrExt;
    let migrated = |m: enginehook_cache::Migrate| match m {
        enginehook_cache::Migrate::Begin { units, bytes } => println!("prewarm        textures migrating {units} units, {:.1} GiB", bytes as f64 / (1u64 << 30) as f64),
        enginehook_cache::Migrate::Copied { units, bytes } => println!("prewarm          migrated {units} units, {:.1} GiB", bytes as f64 / (1u64 << 30) as f64),
        enginehook_cache::Migrate::Done { units, bytes, secs } => println!("prewarm        textures migrated {units} units, {:.1} GiB in {secs:.0} s", bytes as f64 / (1u64 << 30) as f64),
    };
    super::stored::adopt_earlier(cache_root)?;
    let opening = |e: enginehook_cache::Opening| match e {
        enginehook_cache::Opening::Migrate(m) => migrated(m),
        enginehook_cache::Opening::Recheck(r) => super::stamp::rechecked("textures", r, progress),
    };
    let cache = AssetStore::open_write_with(cache_root, "assets", &super::stored::identity(), &opening)?;
    let unchanged = super::stamp::spared(cache_root, &cache, unchanged, device.is_none())?;
    let identity = convert_list::identity(image_hash);
    let list_path = cache.dir().join(convert_list::FILE);
    let records = convert_list::read(&list_path, &identity)?;
    let readers = usize::from(enginehook_settings::hub::settings().texture_readers).min(pool.workers() + 1);
    let ctx = Context {
        cache: &cache,
        device: device.map(SharedDevice),
        archives: Archives::new(title_dir.as_os_str().encode_wide().collect(), readers),
        dll_dir,
    };
    let mut report = Report::default();
    // The walk: every page of every store, one job each.
    let wanted: HashSet<Place> = records.iter().flat_map(|l| l.units.iter().map(move |u| place(l, u))).collect();
    let walked_keys: Mutex<HashMap<Place, enginehook_cache::Key>> = Mutex::new(HashMap::new());
    let mut stores = Vec::new();
    for path in walk::stores(title_dir) {
        let opened = Walked::open(title_dir, &path);
        note(Signal::Convert);
        match opened {
            Ok(w) if unchanged.contains(&w.archive) => report.unchanged += 1,
            Ok(w) => stores.push(w),
            Err(refusal) => *report.walk.refused.entry(refusal.name()).or_default() += 1,
        }
    }
    report.stores = stores.len();
    let jobs: Vec<(usize, usize)> = stores.iter().enumerate().flat_map(|(s, w)| (0..w.store.pages.len()).map(move |p| (s, p))).collect();
    report.pages = jobs.len();
    let walk: Mutex<(Section, usize)> = Mutex::new((Section::default(), 0));
    let done = AtomicUsize::new(0);
    let step = (jobs.len() / 100).max(1);
    let run = |i: usize| -> Result<(), Refusal> {
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        // A writer that stopped (a full disk) stores nothing more: no unit is
        // converted for nothing, and the conversion ends with its refusal.
        if let Some(refusal) = cache.failed() {
            return Err(refusal);
        }
        let (s, p) = jobs[i];
        let mut section = Section::default();
        match stores[s].records(p) {
            Ok((listed, unkeyed)) => {
                section.unkeyed += unkeyed;
                for l in &listed {
                    let o = run_guarded(|| convert(l, &ctx));
                    tally(&mut section, l, &o);
                    if let Some(refusal) = o.refused {
                        *section.refused.entry(refusal.name()).or_default() += 1;
                    }
                    if !wanted.is_empty() {
                        let mut keys = walked_keys.lock().unwrap_or_else(|e| e.into_inner());
                        for u in &l.units {
                            let at = place(l, u);
                            if wanted.contains(&at) {
                                keys.insert(at, u.key);
                            }
                        }
                    }
                }
            }
            Err(refusal) => *section.refused.entry(refusal.name()).or_default() += 1,
        }
        merge(&mut walk.lock().unwrap_or_else(|e| e.into_inner()).0, section);
        note(Signal::Convert);
        let n = done.fetch_add(1, Ordering::Relaxed) + 1;
        if n.is_multiple_of(step) || n == jobs.len() {
            progress(SOURCES[0], 0, SOURCES.len(), n as u64, jobs.len() as u64);
        }
        Ok(())
    };
    pool.run_batch(jobs.len(), &run, PANICKED)?;
    report.walk = {
        let mut w = walk.into_inner().unwrap_or_else(|e| e.into_inner()).0;
        for (name, n) in std::mem::take(&mut report.walk.refused) {
            *w.refused.entry(name).or_default() += n;
        }
        w
    };
    // Play's list, cross-checked against the walk.
    let walked_keys = walked_keys.into_inner().unwrap_or_else(|e| e.into_inner());
    let outcomes: Vec<OnceLock<Outcome>> = (0..records.len()).map(|_| OnceLock::new()).collect();
    let listed_done = AtomicUsize::new(0);
    let run = |i: usize| -> Result<(), Refusal> {
        if cancel.load(Ordering::Relaxed) {
            return Ok(());
        }
        if let Some(refusal) = cache.failed() {
            return Err(refusal);
        }
        let l = &records[i];
        let mismatch = l.units.iter().any(|u| walked_keys.get(&place(l, u)).is_some_and(|k| *k != u.key));
        let outcome = if mismatch { Outcome { refused: Some(WALK_MISMATCH), ..Outcome::default() } } else { run_guarded(|| convert(l, &ctx)) };
        let _ = outcomes[i].set(outcome);
        note(Signal::Convert);
        let n = listed_done.fetch_add(1, Ordering::Relaxed) + 1;
        progress(SOURCES[1], 1, SOURCES.len(), n as u64, records.len() as u64);
        Ok(())
    };
    pool.run_batch(records.len(), &run, PANICKED)?;
    // The caller helped its batches: its buffers and codec go now (the boot
    // goes on to start the title on this thread).
    WORK.with_borrow_mut(|work| *work = Work::default());
    boot_step::at("finishing the store", 0, 0);
    cache.finish()?;
    if cancel.load(Ordering::Relaxed) {
        return Err(CANCELLED);
    }
    let mut kept = Vec::new();
    for (listed, outcome) in records.into_iter().zip(outcomes) {
        let o = outcome.into_inner().unwrap_or(Outcome { refused: Some(PANICKED), ..Outcome::default() });
        tally(&mut report.list, &listed, &o);
        match o.refused {
            Some(refusal) => {
                *report.list.refused.entry(refusal.name()).or_default() += 1;
                if drops(refusal) {
                    report.dropped += 1;
                } else {
                    kept.push(listed);
                }
            }
            // A dry run converts nothing: the record stays.
            None if ctx.device.is_none() && o.converted > 0 => kept.push(listed),
            None => {}
        }
    }
    report.kept = kept.len();
    if ctx.device.is_some() {
        convert_list::rewrite(&list_path, &identity, &kept)?;
    }
    Ok(report)
}

fn merge(into: &mut Section, from: Section) {
    into.records += from.records;
    into.units += from.units;
    into.max_units = into.max_units.max(from.max_units);
    into.source_reads += from.source_reads;
    into.source_bytes += from.source_bytes;
    into.converted += from.converted;
    into.already += from.already;
    into.unkeyed += from.unkeyed;
    into.raw_bytes += from.raw_bytes;
    into.stored_bytes += from.stored_bytes;
    for (name, n) in from.refused {
        *into.refused.entry(name).or_default() += n;
    }
}

#[cfg(test)]
#[path = "tests_prewarm.rs"]
mod tests;
