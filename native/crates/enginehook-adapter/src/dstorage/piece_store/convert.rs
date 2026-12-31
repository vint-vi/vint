//! Seam `content/stored-reencoded-reads`, conversion side: every zlib piece of every RPF9 archive under
//! the title's folder that lands in CPU memory (class A, fiDevice range
//! reads) is inflated once and stored per [`super::pieces::codec_for`] in the
//! `pieces` store. VINT, 2026-12-30. Selective preparation verifies the same
//! CPU zlib streams but records eligibility for source reads instead of
//! re-encoding missing CPU payloads. Existing CPU payloads are kept.
//! The boot runs it before the title starts when the stamp
//! does not match or the store is not whole ([`finished`]); `enginehook
//! prewarm` runs it too.
//!
//! - Enumeration: the title's own table of contents, decrypted with the key
//!   material of the image ([`super::rpf9_keys`]) and walked by
//!   [`enginehook_formats::rpf9::walk`]; a layout the walk does not know stops
//!   the conversion by name.
//! - Class B (seam `create/streamed-chunks-gpu`): every piece of a resource's GPU part (the
//!   TOC's fact) is stored as one GDeflate stream ([`KIND_GDEFLATE`]) that
//!   DirectStorage decompresses on the GPU into the chunk's VRAM buffer. A
//!   stored (not zlib) piece is taken as it is when its source and
//!   destination sizes agree; another shape is counted and left unstored
//!   (play stops on it by name, `stored-piece-missing`).
//! - Class B of a CPU store: a resource whose file type (TOC row byte 16,
//!   the engine's key of the streaming module it registers the entry with)
//!   is one the site table keeps in CPU memory
//!   ([`crate::streamed_chunks::store_file_types`]) lands in RAM, so its
//!   zlib pieces use the class A policy (raw, LZ4 or a verified source
//!   marker). Its uncompressed pieces stay plain reads ([`target`]).
//! - Prebuilt acceleration structures ([`super::facts`]): their class-B
//!   pieces are not stored, and entries an earlier rule wrote leave the store.
//!   The archive's one entry of facts is computed only when the store has none
//!   that names what the walk found ([`facts::kept`]).
//! - Rule changes: an entry whose kind does not fit its piece's target
//!   (written under an earlier rule, or before its store moved between the
//!   CPU and GPU lists) is converted again and supersedes it
//!   (`put_replace_wait`); every other stored piece stays.
//! - Proof per piece: libdeflate must inflate it to exactly its stated
//!   destination size (zlib's Adler-32 included), else the conversion stops.
//! - Incremental: an archive the stamp lists with the same identity is not
//!   walked again; a piece already stored is never rebuilt.
//! - Dead bytes: a superseded entry's old payload stays in the data file
//!   until a checkpoint no longer names it and a new payload takes its place,
//!   or the compaction pass after the stamp ([`compact`]) moves payloads from
//!   the file's end into them; whether one is due is a read of the
//!   manifest's header ([`compaction_wanted`]), so a boot whose stamp
//!   matches still reclaims them.

use std::os::windows::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use enginehook_cache::records::write_atomic;
use enginehook_cache::{AssetStore, Codec as _, Compaction, GDeflate, Key, Level};
pub use enginehook_cache::{CACHE_COMPACT_CANCELLED as COMPACT_CANCELLED, CACHE_DISK_FULL as DISK_FULL, Compacted, Evicted};
use enginehook_contract::boot_step;
use enginehook_contract::progress::{DiskWork, Signal, note};
use enginehook_contract::refusal::Refusal;
use enginehook_formats::rpf9;
use enginehook_formats::rpf9::cipher::KeyMaterial;
use enginehook_formats::rpf9::toc::CODEC_ZLIB;
use enginehook_formats::rpf9::walk::{self, Census, Class, Located};
use libdeflater::Decompressor;

use super::facts::{self, facts_only};
use super::pieces::{CONVERTER_VERSION, KIND_CPU_SOURCE, KIND_GDEFLATE, KIND_LZ4, KIND_RAW, STORE_KIND, codec_for, identity, key};
use crate::dstorage::texture_store::stamp;
use crate::dstorage::title::decode_pool::{INFLATE_FAILED, INFLATE_SIZE, inflate_exact};
use crate::packed_bvh::table::Table;
use crate::streamed_chunks::gpu::{FileTypes, Placement};

/// Stamp file in the store folder, written after the store's final manifest.
pub const STAMP: &str = "complete.stamp";

pub const ARCHIVE_IO: Refusal = Refusal::new("stored-pieces-archive-io");
pub const STAMP_WRITE: Refusal = Refusal::new("stored-pieces-stamp-write");
pub const PANICKED: Refusal = Refusal::new("stored-pieces-convert-panicked");
/// The conversion was cancelled by the caller (the progress window closed).
/// The store keeps what was written; the stamp is not written.
pub const CANCELLED: Refusal = Refusal::new("stored-pieces-cancelled");

/// Where the conversion is: archive name, its position among all archives,
/// the archive count, and pieces done / total of that archive. Must stay
/// cheap: the caller stores atomics.
pub type Progress<'a> = &'a (dyn Fn(&str, usize, usize, u64, u64) + Sync);

/// VINT, 2026-12-30. All levels share the GDeflate wire format. Faster
/// preparation for new GPU pieces never invalidates an existing payload.
pub const GPU_LEVEL: Level = Level::Fastest;

// Separate rule stamp. A Full reader (including older releases) must walk
// this store and replace source markers before declaring it complete.
fn version_line(compact: bool) -> String {
    let policy = if compact { " selective-v1" } else { "" };
    format!("version {CONVERTER_VERSION}{policy}")
}

pub(super) fn selective(stamp: &str) -> bool {
    stamp.lines().next() == Some(version_line(true).as_str())
}

/// One archive to convert: its path and identity.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Archive {
    pub path: PathBuf,
    /// The path under the title's folder, `\` separators (the stamp's name).
    pub relative: String,
    pub identity: u64,
}

/// Every `*.rpf` under `title_dir` (any depth), sorted by relative path,
/// with the identity play computes for it.
pub fn archives(title_dir: &Path) -> Vec<Archive> {
    let root = wide(title_dir);
    let mut out = Vec::new();
    let mut dirs = vec![title_dir.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(t) if t.is_dir() => dirs.push(path),
                Ok(t) if t.is_file() && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("rpf")) => {
                    let identity = crate::dstorage::texture_store::stored::file_identity_under(&root, &wide(&path));
                    let relative = crate::dstorage::texture_store::walk::relative(title_dir, &path).map(|w| String::from_utf16_lossy(&w)).unwrap_or_default();
                    out.push(Archive { path, relative, identity });
                }
                _ => {}
            }
        }
    }
    out.sort_by(|a, b| a.relative.cmp(&b.relative));
    out
}

fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().collect()
}

/// The stamp text of a finished conversion of `archives` for the image
/// `image_hash` under the store `types` (pure). The types are
/// the rule [`target`] applies: a change of the site table's list makes
/// every earlier stamp a mismatch and walks every archive again, so the
/// pieces whose target moved are converted again and supersede their
/// entries ([`fits`]); no version bump has to remember it.
pub fn stamp_text(image_hash: &str, types: &FileTypes, archives: &[Archive]) -> String {
    stamp_text_for(image_hash, types, archives, false)
}

pub(super) fn stamp_text_for(image_hash: &str, types: &FileTypes, archives: &[Archive], compact: bool) -> String {
    let mut s = format!("{}\n{}\nimage {image_hash}\n", version_line(compact), rules_line(types));
    for a in archives {
        s.push_str(&format!("archive {:016x} {}\n", a.identity, a.relative));
    }
    s
}

/// The stamp the conversion of the current archives under `title_dir` for
/// the image `image_hash` writes (the boot's check).
pub fn current_stamp(title_dir: &Path, image_hash: &str) -> Result<String, Refusal> {
    current_stamp_for(title_dir, image_hash, false)
}

/// VINT, 2026-12-30. A mode change must revalidate the target of every key.
pub fn current_stamp_for(title_dir: &Path, image_hash: &str, compact: bool) -> Result<String, Refusal> {
    let types = crate::streamed_chunks::store_file_types()?;
    Ok(stamp_text_for(image_hash, &types, &archives(title_dir), compact))
}

/// The stamp line of the conversion's rule inputs (pure): the file types of
/// each list, sorted, in hex.
// VINT, 2026-12-30. Share the stamp's rule identity with Direct.
pub(super) fn rules_line(types: &FileTypes) -> String {
    let list = |types: &[u8]| {
        let mut types = types.to_vec();
        types.sort_unstable();
        types.dedup();
        types.iter().map(|t| format!("{t:02x}")).collect::<Vec<_>>().join(",")
    };
    format!("cpu-stores {} facts-stores {}", list(&types.cpu), list(&types.facts))
}

fn stamp_path(cache_root: &Path) -> Result<PathBuf, Refusal> {
    Ok(enginehook_cache::kind_dir(cache_root, STORE_KIND, &identity())?.join(STAMP))
}

/// The stamp text on disk.
fn stamp_on_disk(cache_root: &Path) -> Option<String> {
    std::fs::read_to_string(stamp_path(cache_root).ok()?).ok()
}

/// Removes the `pieces` stores of older formats once a conversion finished
/// (as [`crate::dstorage::texture_store::stamp::evict_older`]).
pub fn evict_older(cache_root: &Path) -> Result<Evicted, Refusal> {
    AssetStore::evict_older(cache_root, STORE_KIND, &identity(), stamp::OLDER_PERCENT)
}

/// Whether the store holds a finished conversion with exactly `stamp`.
pub fn stamp_matches(cache_root: &Path, stamp: &str) -> bool {
    stamp_on_disk(cache_root).is_some_and(|have| have == stamp)
}

/// Whether nothing is left to convert under `stamp`: it is the one on disk
/// and the store it speaks of is there, whole, last written by a program that
/// takes another rule's stamp away first ([`spared_for`]).
pub fn finished(cache_root: &Path, stamp: &str) -> bool {
    stamp_matches(cache_root, stamp) && AssetStore::finished_stamped(cache_root, STORE_KIND, &identity())
}

/// The archives the open `store` holds whole: those of the stamp on disk, but
/// none when the store starts empty, its open took damaged payloads out
/// ([`AssetStore::damaged`]) or an earlier program wrote it last
/// ([`AssetStore::stamped`]: 2.1 supersedes entries by its own rule and, when
/// stopped before its end, leaves the stamp of ours beside them).
#[cfg(test)]
pub(super) fn spared(cache_root: &Path, store: &AssetStore, types: &FileTypes) -> Vec<u64> {
    spared_for(cache_root, store, types, false)
}

fn spared_for(cache_root: &Path, store: &AssetStore, types: &FileTypes, compact: bool) -> Vec<u64> {
    stamp_on_disk(cache_root).filter(|_| store.stamped() && !store.is_empty() && store.damaged() == 0).map(|t| converted_before_for(&t, types, compact)).unwrap_or_default()
}

/// Opens the finished store for play with the records of the archives `stamp`
/// lists; a damaged one is converted again at the next start
/// ([`stamp::forget_damaged`]).
pub(super) fn open_store(cache_root: &Path, stamp: &str) -> Result<(AssetStore, Table), Refusal> {
    let open = || {
        let store = if selective(stamp) {
            AssetStore::open_read_exact(cache_root, STORE_KIND, &identity())?
        } else {
            AssetStore::open_read(cache_root, STORE_KIND, &identity())?
        };
        let table = facts::read(&store, stamped_archives(stamp))?;
        Ok((store, table))
    };
    open().inspect_err(|&r| stamp::forget_damaged(stamp_path(cache_root), r))
}

/// The archive identities an earlier finished stamp lists (same version and
/// rule inputs, any image: a piece's key and bytes are the archive's).
pub fn converted_before(text: &str, types: &FileTypes) -> Vec<u64> {
    converted_before_for(text, types, false)
}

fn converted_before_for(text: &str, types: &FileTypes, compact: bool) -> Vec<u64> {
    let mut lines = text.lines();
    if lines.next() != Some(&version_line(compact)) || lines.next() != Some(&rules_line(types)) {
        return Vec::new();
    }
    stamped_archives(text)
}

/// The archive identities a stamp lists.
pub(super) fn stamped_archives(text: &str) -> Vec<u64> {
    text.lines().filter_map(|l| l.strip_prefix("archive ")).filter_map(|l| u64::from_str_radix(l.split(' ').next()?, 16).ok()).collect()
}

/// What one conversion did.
#[derive(Clone, Debug, Default)]
pub struct Report {
    pub archives: usize,
    /// Archives an earlier stamp already lists (not walked).
    pub unchanged: usize,
    pub census: Census,
    /// Zlib pieces bound for CPU memory, and those already stored.
    pub cpu_pieces: u64,
    pub already: u64,
    /// Class-B pieces (any codec), those already stored, and the stored
    /// pieces whose sizes disagree (left unstored).
    pub gpu_pieces: u64,
    pub gpu_already: u64,
    pub gpu_unported: u64,
    /// Class-B zlib pieces of a CPU store (stored as class A's, counted in
    /// `cpu_pieces` too), and entries converted again because their kind
    /// no longer fit their target.
    pub cpu_store_b: u64,
    pub superseded: u64,
    /// Resources of prebuilt acceleration structures and the structures in
    /// them, of which only facts are kept; entries of theirs taken out.
    pub facts_resources: u64,
    pub facts_structures: u64,
    pub facts_dropped: u64,
    /// Walked archives whose entry of facts was there and stays.
    pub facts_kept: u64,
    /// Class-B destination bytes converted and GDeflate bytes written.
    pub gpu_raw_bytes: u64,
    pub gpu_stored_bytes: u64,
    /// VINT, 2026-12-30. New CPU source markers and their decoded bytes.
    pub source: u64,
    pub source_bytes: u64,
    pub raw: u64,
    pub lz4: u64,
    /// Destination bytes converted and bytes written.
    pub raw_bytes: u64,
    pub stored_bytes: u64,
}

/// What the conversion does with a located piece.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// CPU zlib piece. Full stores raw or LZ4 ([`codec_for`]). Selective
    /// may store a verified source marker for a missing piece.
    Cpu,
    /// A class-B piece of a GPU store: one GDeflate stream.
    Gpu,
    /// A class-B piece of a GPU store whose bytes the conversion cannot
    /// produce (stored, sizes disagree): counted, left unstored.
    GpuUnported,
    /// A class-B piece of prebuilt acceleration structures: no entry
    /// ([`super::facts`]).
    Facts,
    /// Nothing: a stored piece bound for CPU memory (the title's plain
    /// read).
    None,
}

/// The target of a located piece (pure). `types`: the file types of the
/// stores whose class B is no GPU chunk (site table). Class A and file pieces
/// are CPU-bound; a class-B piece goes by its resource's file type. One of a
/// small acceleration-structure chunk is CPU-bound: the engine's slab holds it.
pub fn target(l: &Located, types: &FileTypes) -> Target {
    let zlib = l.piece.codec == CODEC_ZLIB;
    let cpu_store = l.resource.is_some_and(|r| types.placement(r.file_type) != Placement::Gpu);
    match l.class {
        Class::Objects | Class::File if zlib => Target::Cpu,
        Class::Gpu if facts_only(l, types) => Target::Facts,
        Class::Gpu if cpu_store && zlib => Target::Cpu,
        Class::Gpu if cpu_store => Target::None,
        Class::Gpu if zlib || l.piece.source == l.piece.destination => Target::Gpu,
        Class::Gpu => Target::GpuUnported,
        Class::Objects | Class::File => Target::None,
    }
}

/// Whether a stored entry of `kind` is what `target` writes (pure): a
/// mismatch is converted again and supersedes the entry.
pub fn fits(target: Target, kind: u8) -> bool {
    match target {
        Target::Cpu => matches!(kind, KIND_RAW | KIND_LZ4),
        Target::Gpu => kind == KIND_GDEFLATE,
        Target::Facts => false,
        Target::GpuUnported | Target::None => true,
    }
}

/// What a conversion has to do, found by [`look`] before anything is written.
pub struct Work {
    cache_root: PathBuf,
    store: AssetStore,
    types: FileTypes,
    archives: Vec<Archive>,
    stamp: String,
    /// No stamp of this rule is on disk.
    new_rule: bool,
    jobs: Vec<Job>,
    report: Report,
    /// About the payload bytes to write, and those stored now that go.
    new: u64,
    freed: u64,
}

/// The work of one archive; one without any has no job.
struct Job {
    index: usize,
    /// Pieces to convert, by offset.
    todo: Vec<Located>,
    /// The resources of its entry of facts; `None`: the stored one stays.
    packed: Option<Vec<Vec<Located>>>,
    gone: Vec<Key>,
}

/// Reads the index of every archive of `title_dir` not in the stamp.
/// `image` is the title image file, `image_hash` its BLAKE3. A set `cancel`
/// is [`CANCELLED`].
pub fn look(cache_root: &Path, title_dir: &Path, image: &[u8], image_hash: &str, cancel: &AtomicBool, progress: Progress) -> Result<Work, Refusal> {
    look_for(cache_root, title_dir, image, image_hash, false, cancel, progress)
}

/// VINT, 2026-12-30. Full and selective share a store. The selected rule
/// controls both the walk and the stamp written after all work is durable.
pub fn look_for(cache_root: &Path, title_dir: &Path, image: &[u8], image_hash: &str, compact: bool, cancel: &AtomicBool, progress: Progress) -> Result<Work, Refusal> {
    let keys = super::rpf9_keys::material(image, image_hash)?;
    let types = crate::streamed_chunks::store_file_types()?;
    let archives = archives(title_dir);
    let store = AssetStore::open_write_with(cache_root, STORE_KIND, &identity(), &|e| {
        if let enginehook_cache::Opening::Recheck(r) = e {
            stamp::rechecked("pieces", r, progress);
        }
    })?;
    let before = spared_for(cache_root, &store, &types, compact);
    let mut work = Work {
        cache_root: cache_root.to_path_buf(),
        store,
        stamp: stamp_text_for(image_hash, &types, &archives, compact),
        new_rule: before.is_empty(),
        jobs: Vec::new(),
        report: Report { archives: archives.len(), ..Report::default() },
        new: 0,
        freed: 0,
        types,
        archives: Vec::new(),
    };
    for (index, archive) in archives.iter().enumerate() {
        if cancel.load(Ordering::Relaxed) {
            return Err(CANCELLED);
        }
        if before.contains(&archive.identity) {
            work.report.unchanged += 1;
            continue;
        }
        // The stall report names the archive from here on.
        progress(&archive.relative, index, archives.len(), 0, 0);
        look_at(&mut work, &keys, archive, index)?;
    }
    work.archives = archives;
    Ok(work)
}

impl Work {
    /// Whether every walked archive is converted already: [`convert`] then only
    /// closes the store and writes the stamp.
    pub fn is_done(&self) -> bool {
        self.jobs.is_empty()
    }

    /// Free bytes the conversion needs and those there are, when they are
    /// too few. An estimate: the writer stops by name ([`DISK_FULL`]) should
    /// the disk fill up all the same.
    pub fn short_of_room(&self) -> Option<(u64, u64)> {
        let pieces: usize = self.jobs.iter().map(|j| j.todo.len()).sum();
        if pieces == 0 {
            return None;
        }
        let needed = AssetStore::room_for(self.new, self.freed, (self.store.len() + pieces) as u64);
        let free = enginehook_cache::free_space(&self.cache_root).ok()?;
        (free < needed).then_some((needed, free))
    }
}

/// Does `work`, then writes the stamp. `dll_dir` holds `dstorage.dll` (the
/// GDeflate codec of class B). `cancel` is checked once per grab of pieces:
/// when set the conversion returns [`CANCELLED`] without finishing or
/// stamping; the store is closed with a checkpoint, so the next call keeps
/// every piece already written.
pub fn convert(work: Work, dll_dir: &Path, threads: usize, cancel: &AtomicBool, progress: Progress) -> Result<Report, Refusal> {
    let Work { cache_root, store, types, archives, stamp: text, new_rule, jobs, mut report, .. } = work;
    if new_rule {
        // Under another rule its payloads are superseded and their bytes used
        // again: a program of that rule must not take the store as finished.
        stamp::remove(&stamp_path(&cache_root)?).map_err(|_| STAMP_WRITE)?;
    }
    let threads = threads.max(1);
    let compact = selective(&text);
    for job in jobs {
        if cancel.load(Ordering::Relaxed) {
            return Err(CANCELLED);
        }
        let archive = &archives[job.index];
        let position = (job.index, archives.len());
        let file = std::fs::File::open(&archive.path).map_err(|_| ARCHIVE_IO)?;
        for k in &job.gone {
            store.drop_wait(*k)?;
        }
        let told = |r: &Refusal| {
            if let Some(text) = damaged(*r, &archive.relative) {
                tracing::error!("{text}");
            }
        };
        if let Some(packed) = &job.packed {
            report.facts_structures += facts::convert(&store, &file, archive.identity, packed, threads, cancel, &|done, total| progress(&archive.relative, position.0, position.1, done, total)).inspect_err(told)?;
        }
        if !job.todo.is_empty() {
            convert_pieces(&store, &file, archive, dll_dir, &types, compact, position, &job.todo, threads, cancel, &mut report, progress).inspect_err(told)?;
        }
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(CANCELLED);
    }
    boot_step::at("finishing the store", 0, 0);
    store.finish()?;
    // VINT, 2026-12-30. Keep the writer lock until the mode stamp has
    // landed. A second preparer may use this cache with a different policy.
    write_atomic(&stamp_path(&cache_root)?, text.as_bytes()).map_err(|_| STAMP_WRITE)?;
    drop(store);
    Ok(report)
}

/// Whether the `pieces` store's manifest records dead bytes past the
/// default threshold, or records none yet (one header read).
pub fn compaction_wanted(cache_root: &Path) -> bool {
    AssetStore::dead(cache_root, STORE_KIND, &identity()).wants_pass(&Compaction::default())
}

/// The compaction pass of the `pieces` store
/// ([`enginehook_cache::AssetStore::compact`]): after [`convert`] closed the
/// store. `progress(done, total)` counts bytes moved; a set `cancel` is
/// [`COMPACT_CANCELLED`], the store valid.
pub fn compact(cache_root: &Path, cancel: &AtomicBool, progress: &(dyn Fn(u64, u64) + Sync)) -> Result<Compacted, Refusal> {
    AssetStore::compact(cache_root, STORE_KIND, &identity(), &Compaction::default(), cancel, progress)
}

fn piece_key(archive: u64, l: &Located) -> enginehook_cache::Key {
    key(archive, l.offset, l.piece.source, l.piece.destination)
}

/// VINT, 2026-12-30. Measured CPU 44%, GPU 49% before Fastest. Allow
/// headroom for the new codec level. The writer also checks actual free space.
fn stored_about(target: Target, destination: u32, compact: bool) -> u64 {
    if compact && target == Target::Cpu {
        return 1;
    }
    u64::from(destination) * if target == Target::Gpu { 56 } else { 48 } / 100
}

/// Walks `archive` and adds its work to `work`.
fn look_at(work: &mut Work, keys: &KeyMaterial, archive: &Archive, index: usize) -> Result<(), Refusal> {
    let file = std::fs::File::open(&archive.path).map_err(|_| ARCHIVE_IO)?;
    let size = file.metadata().map_err(|_| ARCHIVE_IO)?.len();
    let mut read = counted(|at, buf| read_exact_at(&file, at, buf).map_err(|_| walk::READ), || note(Signal::Convert));
    let Work { types, report, .. } = &mut *work;
    let types = &*types;
    let mut todo = Vec::new();
    let (mut cpu, mut gpu, mut unported, mut cpu_store_b) = (0u64, 0u64, 0u64, 0u64);
    let (mut packed, mut gone) = (Vec::new(), Vec::new());
    walk::walk(&mut read, keys, size, 0, 0, &mut report.census, &mut |l| {
        if facts_only(&l, types) {
            facts::group(&mut packed, l);
        }
        match target(&l, types) {
            Target::Cpu => {
                cpu += 1;
                cpu_store_b += u64::from(l.class == Class::Gpu);
                todo.push(l);
            }
            Target::Gpu => {
                gpu += 1;
                todo.push(l);
            }
            Target::GpuUnported => {
                gpu += 1;
                unported += 1;
            }
            Target::Facts => gone.push(piece_key(archive.identity, &l)),
            Target::None => {}
        }
    })
    .map_err(|e| Refusal::new(e.0))?;
    report.cpu_pieces += cpu;
    report.gpu_pieces += gpu;
    report.gpu_unported += unported;
    report.cpu_store_b += cpu_store_b;
    plan(work, archive, index, todo, packed, gone);
    Ok(())
}

/// Adds to `work` what the store lacks of `archive`: of its pieces `todo`, of
/// the facts of its resources `packed`, and of the entries `gone` those that
/// are still there.
fn plan(work: &mut Work, archive: &Archive, index: usize, mut todo: Vec<Located>, packed: Vec<Vec<Located>>, mut gone: Vec<Key>) {
    let compact = selective(&work.stamp);
    let Work { store, types, jobs, report, new, freed, .. } = work;
    let types = &*types;
    gone.retain(|k| {
        let stored = store.get(*k);
        *freed += stored.map_or(0, |e| u64::from(e.stored_len));
        stored.is_some()
    });
    report.facts_dropped += gone.len() as u64;
    report.facts_resources += packed.len() as u64;
    let kept = facts::kept(store, archive.identity, &packed);
    report.facts_kept += u64::from(kept.is_some());
    report.facts_structures += kept.unwrap_or(0);
    let packed = kept.is_none().then_some(packed);
    let (mut cpu_done, mut gpu_done, mut superseded) = (0u64, 0u64, 0u64);
    todo.retain(|l| {
        let t = target(l, types);
        if let Some(entry) = store.get(piece_key(archive.identity, l)) {
            let marker = compact && t == Target::Cpu && entry.kind == KIND_CPU_SOURCE && entry.stored_len == 1;
            if (fits(t, entry.kind) || marker) && entry.raw_len == l.piece.destination && entry.stored_len != 0
                && (entry.kind != KIND_RAW || entry.stored_len == entry.raw_len)
            {
                if t == Target::Gpu { gpu_done += 1 } else { cpu_done += 1 }
                return false;
            }
            superseded += 1;
            *freed += u64::from(entry.stored_len);
        }
        *new += stored_about(t, l.piece.destination, compact);
        true
    });
    report.already += cpu_done;
    report.gpu_already += gpu_done;
    report.superseded += superseded;
    todo.sort_by_key(|l| l.offset);
    if !todo.is_empty() || packed.is_some() || !gone.is_empty() {
        jobs.push(Job { index, todo, packed, gone });
    }
}

/// Converts `todo` (sorted pieces of `archive`, each [`Target::Cpu`] or
/// [`Target::Gpu`] by `types`) on `threads` workers.
#[allow(clippy::too_many_arguments)]
pub(super) fn convert_pieces(store: &AssetStore, file: &std::fs::File, archive: &Archive, dll_dir: &Path, types: &FileTypes, compact: bool, position: (usize, usize), todo: &[Located], threads: usize, cancel: &AtomicBool, report: &mut Report, progress: Progress) -> Result<(), Refusal> {
    let total = todo.len() as u64;
    progress(&archive.relative, position.0, position.1, 0, total);
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let failed: Mutex<Option<Refusal>> = Mutex::new(None);
    let sums = Mutex::new(Report::default());
    const GRAB: usize = 64;
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                enginehook_d3d12::workers::below_normal();
                let mut inflater = Decompressor::new();
                let mut gdeflate = None;
                let mut source = Vec::new();
                let mut own = Report::default();
                loop {
                    let start = next.fetch_add(GRAB, Ordering::Relaxed);
                    if start >= todo.len() || cancel.load(Ordering::Relaxed) || failed.lock().is_ok_and(|f| f.is_some()) {
                        break;
                    }
                    for l in &todo[start..(start + GRAB).min(todo.len())] {
                        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| one(store, file, archive.identity, l, target(l, types), compact, dll_dir, &mut inflater, &mut gdeflate, &mut source)))
                            .unwrap_or(Err(PANICKED));
                        match result {
                            Ok((KIND_GDEFLATE, stored)) => {
                                note(Signal::Convert);
                                own.gpu_raw_bytes += u64::from(l.piece.destination);
                                own.gpu_stored_bytes += stored;
                            }
                            Ok((KIND_CPU_SOURCE, _)) => {
                                note(Signal::Convert);
                                own.source += 1;
                                own.source_bytes += u64::from(l.piece.destination);
                            }
                            Ok((kind, stored)) => {
                                note(Signal::Convert);
                                if kind == KIND_LZ4 { own.lz4 += 1 } else { own.raw += 1 }
                                own.raw_bytes += u64::from(l.piece.destination);
                                own.stored_bytes += stored;
                            }
                            Err(r) => {
                                if let Ok(mut f) = failed.lock() {
                                    f.get_or_insert(r);
                                }
                                break;
                            }
                        }
                    }
                    let now = done.fetch_add(GRAB, Ordering::Relaxed) + GRAB;
                    progress(&archive.relative, position.0, position.1, (now as u64).min(total), total);
                }
                if let Ok(mut s) = sums.lock() {
                    s.add_written(&own);
                }
            });
        }
    });
    if let Some(r) = failed.into_inner().ok().flatten() {
        return Err(r);
    }
    if cancel.load(Ordering::Relaxed) {
        return Err(CANCELLED);
    }
    report.add_written(&sums.into_inner().unwrap_or_default());
    progress(&archive.relative, position.0, position.1, total, total);
    Ok(())
}

impl Report {
    fn add_written(&mut self, other: &Self) {
        self.raw += other.raw;
        self.lz4 += other.lz4;
        self.raw_bytes += other.raw_bytes;
        self.stored_bytes += other.stored_bytes;
        self.gpu_raw_bytes += other.gpu_raw_bytes;
        self.gpu_stored_bytes += other.gpu_stored_bytes;
        self.source += other.source;
        self.source_bytes += other.source_bytes;
    }
}

/// Starts the line of an archive with a piece that does not unpack; the
/// launcher shows it.
pub const DAMAGED: &str = "A file of the game is damaged:";

/// What to tell the player when the conversion of `archive` ended with
/// `refusal`, if a piece of it does not unpack (pure). Every piece of a whole
/// copy passes its checksum; play reads only those it needs, so a game with
/// a damaged one can run for hours.
fn damaged(refusal: Refusal, archive: &str) -> Option<String> {
    [INFLATE_FAILED, INFLATE_SIZE].contains(&refusal).then(|| {
        format!("{DAMAGED} {archive}. Copy this file again from where you have the game from, then prepare again: what is converted is kept. If a new copy ends the same way, check this PC's memory and its disk.")
    })
}

/// Inflates `source`, the bytes of the piece `l` of `file`, into `out`. One that
/// does not unpack is named in the log, with what a second read of it gives.
pub(super) fn unpack(file: &std::fs::File, l: &Located, inflater: &mut Decompressor, source: &[u8], out: &mut [u8]) -> Result<(), Refusal> {
    inflate_exact(inflater, source, out).inspect_err(|r| {
        let mut again = vec![0; source.len()];
        let second = match read_exact_at(file, l.offset, &mut again) {
            Ok(()) if again == source => "the same bytes",
            Ok(()) => "other bytes",
            Err(_) => "failed",
        };
        tracing::error!(refusal = r.name(), offset = l.offset, packed = l.piece.source, size = l.piece.destination, second_read = second, "pieces: a piece of an archive does not unpack");
    })
}

/// Reads, inflates (exact size) and stores one piece: its kind and stored
/// bytes. A [`Target::Gpu`] piece is GDeflate (`gdeflate`: this thread's
/// codec, loaded at its first class-B piece). An entry already under the
/// key (one whose kind did not fit, see [`fits`]) is superseded.
#[allow(clippy::too_many_arguments)]
fn one(store: &AssetStore, file: &std::fs::File, archive: u64, l: &Located, target: Target, compact: bool, dll_dir: &Path, inflater: &mut Decompressor, gdeflate: &mut Option<GDeflate>, source: &mut Vec<u8>) -> Result<(u8, u64), Refusal> {
    // Only what the buffer grows by is zeroed.
    enginehook_telemetry::zeroed!(ARCHIVE_READ, (l.piece.source as usize).saturating_sub(source.len()), source.resize(l.piece.source as usize, 0));
    read_exact_at(file, l.offset, source).map_err(|_| ARCHIVE_IO)?;
    let k = piece_key(archive, l);
    let put = |kind: u8, raw_len: u32, stored: Vec<u8>| {
        if store.contains(k) { store.put_replace_wait(k, kind, raw_len, stored) } else { store.put_wait(k, kind, raw_len, stored) }
    };
    if target == Target::Gpu {
        let mut inflated = Vec::new();
        let raw: &[u8] = if l.piece.codec == CODEC_ZLIB {
            enginehook_telemetry::zeroed!(INFLATE_PIECE, l.piece.destination, inflated.resize(l.piece.destination as usize, 0));
            unpack(file, l, inflater, source, &mut inflated)?;
            &inflated
        } else {
            source
        };
        let codec = match gdeflate {
            Some(codec) => codec,
            None => gdeflate.insert(GDeflate::load(dll_dir, 1, GPU_LEVEL)?),
        };
        let mut stored = Vec::new();
        codec.compress(raw, &mut stored)?;
        let len = stored.len() as u64;
        put(KIND_GDEFLATE, l.piece.destination, stored)?;
        return Ok((KIND_GDEFLATE, len));
    }
    let mut raw = enginehook_telemetry::zeroed!(INFLATE_PIECE, l.piece.destination, vec![0u8; l.piece.destination as usize]);
    unpack(file, l, inflater, source, &mut raw)?;
    // VINT, 2026-12-30. Never authorize an unchecked read. Only the TOC's
    // CPU zlib class, after the same exact inflate as Full, earns a marker.
    if compact && target == Target::Cpu && l.piece.codec == CODEC_ZLIB {
        put(KIND_CPU_SOURCE, l.piece.destination, vec![1])?;
        return Ok((KIND_CPU_SOURCE, 1));
    }
    let block = super::lz4::encode(&raw)?;
    let kind = codec_for(raw.len() as u64, block.len() as u64);
    let stored = if kind == KIND_LZ4 { block } else { raw };
    let len = stored.len() as u64;
    put(kind, l.piece.destination, stored)?;
    Ok((kind, len))
}

/// `read` with `ended` called after each read that ended: the watchdog sees a
/// slow index read advance, and a blocked one not.
fn counted(mut read: impl FnMut(u64, &mut [u8]) -> Result<(), rpf9::Error>, mut ended: impl FnMut()) -> impl FnMut(u64, &mut [u8]) -> Result<(), rpf9::Error> {
    move |at, buf| {
        read(at, buf)?;
        ended();
        Ok(())
    }
}

pub(in crate::dstorage) fn read_exact_at(file: &std::fs::File, at: u64, out: &mut [u8]) -> std::io::Result<()> {
    let _disk = DiskWork::enter();
    read_range(file, at, out)
}

// VINT, 2026-12-31. A play read must not count as conversion progress.
pub(in crate::dstorage) fn read_range(file: &std::fs::File, mut at: u64, mut out: &mut [u8]) -> std::io::Result<()> {
    while !out.is_empty() {
        let n = file.seek_read(out, at)?;
        if n == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        at += n as u64;
        out = &mut out[n..];
    }
    Ok(())
}

#[cfg(test)]
#[path = "tests_progress.rs"]
mod tests;
#[cfg(test)]
#[path = "tests_walked.rs"]
mod tests_walked;
