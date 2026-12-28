//! Every pipeline the title creates, kept on disk as the title described
//! it with the containers of its shaders, so that the next start can make
//! the host pipeline of each before the title creates it (`make::listed`).
//!
//! The title creates its whole set while it loads, the same in every run:
//! some 60,000 in its first seconds, before its menu (54,474 vertex and
//! pixel pipelines, its 2,682 compute, 2,829 with a mesh stage), and some
//! 23,500 after the start is pressed, about 23 s before its world's first
//! frame (21,984 of them with a mesh stage: the world's materials); tens
//! more in minutes of play. It never says which of
//! them a place in the world draws with: its own are precompiled, so it
//! creates every permutation and binds what it needs. Compiled anew the
//! second batch takes minutes (3.5 of them on 32 threads) and
//! the title gives it 23 seconds; with this list they are compiled while
//! the menu shows.
//!
//! A record is one creation: its shaders by stage and container hash, then
//! the subobjects of its stream that the graphics state reads
//! (`GraphicsState::read`), as the title passed them, with an input
//! layout's elements and names written out in place of its pointers. A
//! record replayed goes through the same reading as the title's call, so
//! the list outlives a change to how those subobjects are read, and a
//! change to the translator. A subobject type the reading newly takes is
//! not in the records written before: the runs after such a change list
//! those creations again, and the files are then to be deleted for a run
//! to write anew.
//!
//! Three files beside the pipelines' blobs. [`FILE`]: [`TAG`], then each record
//! behind its length. [`SHADERS_FILE`]: the containers the records name.
//! [`QUADS_FILE`]: the keys of the pipelines a draw asked a quad mask
//! variant of, which the title says only at the draw ([`note_used`]). A
//! run appends what the files lack; creations are told apart by the key a
//! title pipeline has across runs (`make::key_of`: the title's bytes can
//! differ in their padding). The creating thread only puts its record
//! aside ([`note`]); the files are read and written by whoever saves
//! ([`save`]: the blobs' writer, and the end). A run's first save reads the files whole
//! and works out every record's key, on the saving thread. A file's
//! reading ends at the first record that does not read (one a kill cut
//! short), and the next append writes over it.

use std::collections::{HashMap, HashSet};
use std::ffi::{CStr, CString};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::sync::{Arc, Mutex};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::core::PCSTR;

use super::Shader;
use super::host::GraphicsState;
use super::learned::History;

#[cfg(all(test, windows))]
pub(super) mod audit;

const FILE: &str = "created-pipelines.bin";
const TAG: &[u8; 8] = b"VICPSOS1";
/// The containers of the listed creations' shaders, each behind its length.
const SHADERS_FILE: &str = "created-shaders.bin";
const SHADERS_TAG: &[u8; 8] = b"VICPSHD1";
/// The keys of the pipelines a draw asked a quad mask variant of, a line each.
const QUADS_FILE: &str = "quad-pipelines.txt";
/// The keys of pipelines actually drawn with (used), for prioritizing next run's compile order.
const USED_FILE: &str = "used-pipelines.txt";
/// Graphics pipelines actually drawn, for next run's resident startup preload.
const DRAWN_FILE: &str = "drawn-pipelines.txt";
/// Graphics pipelines in first-draw order, capped by `VINT_PRELOAD_HOT_MAX`.
const HOT_FILE: &str = "hot-pipelines.txt";

/// The stages a record names, by their number in it.
const STAGES: [&str; 8] = [
    "vertex",
    "pixel",
    "domain",
    "hull",
    "geometry",
    "compute",
    "amplification",
    "mesh",
];

/// The input layout's subobject type: the one whose data is pointers.
const INPUT_LAYOUT: u32 = 12;

/// One creation, taken down while the title's description is read.
pub(crate) struct Record {
    /// Per shader: its stage's number, then its container hash.
    shaders: Vec<u8>,
    count: u8,
    /// The subobjects of a stream, each as its type, its length and its
    /// data; `None` for a description that is no stream.
    state: Option<Vec<u8>>,
}

impl Record {
    pub(crate) fn new(stream: bool) -> Record {
        Record {
            shaders: Vec::new(),
            count: 0,
            state: stream.then(Vec::new),
        }
    }

    pub(crate) fn shader(&mut self, s: &Shader) {
        let (Some(stage), Ok(hash)) = (
            STAGES.iter().position(|&n| n == s.stage),
            u64::from_str_radix(&s.hash, 16),
        ) else {
            return;
        };
        self.shaders.push(stage as u8);
        self.shaders.extend_from_slice(&hash.to_le_bytes());
        self.count += 1;
    }

    /// Takes down a subobject the graphics state read.
    ///
    /// # Safety
    /// `at` points at a whole subobject of type `kind`, `size` bytes long.
    pub(crate) unsafe fn subobject(&mut self, kind: u32, at: *const u8, size: usize) {
        let Some(state) = &mut self.state else { return };
        let mut data = Vec::new();
        if kind == INPUT_LAYOUT {
            // SAFETY: an input layout's description lies at +8; its
            // elements and their names are the title's, alive for the call.
            unsafe {
                let layout = at.add(8).cast::<D3D12_INPUT_LAYOUT_DESC>().read_unaligned();
                if layout.pInputElementDescs.is_null() {
                    return;
                }
                let elements = std::slice::from_raw_parts(
                    layout.pInputElementDescs,
                    layout.NumElements as usize,
                );
                data.extend_from_slice(&layout.NumElements.to_le_bytes());
                for e in elements {
                    let name = CStr::from_ptr(e.SemanticName.0.cast()).to_bytes();
                    data.extend_from_slice(&(name.len() as u32).to_le_bytes());
                    data.extend_from_slice(name);
                    for field in [
                        e.SemanticIndex,
                        e.Format.0 as u32,
                        e.InputSlot,
                        e.AlignedByteOffset,
                        e.InputSlotClass.0 as u32,
                        e.InstanceDataStepRate,
                    ] {
                        data.extend_from_slice(&field.to_le_bytes());
                    }
                }
            }
        } else {
            // SAFETY: the caller's subobject; its data begins at +4.
            data.extend_from_slice(unsafe {
                std::slice::from_raw_parts(at.add(4), size.saturating_sub(4))
            });
        }
        state.extend_from_slice(&kind.to_le_bytes());
        state.extend_from_slice(&(data.len() as u32).to_le_bytes());
        state.extend_from_slice(&data);
    }

    fn body(&self) -> Vec<u8> {
        let mut body = vec![self.count];
        body.extend_from_slice(&self.shaders);
        body.push(u8::from(self.state.is_some()));
        body.extend_from_slice(self.state.as_deref().unwrap_or_default());
        body
    }
}

/// This run's creations: their keys and their shaders' hashes, and what
/// of them is not looked up in the files yet (records by key, containers
/// by hash); and the pipelines a draw asked a quad mask variant of.
#[derive(Default)]
struct Noted {
    keys: HashSet<String>,
    shaders: HashSet<String>,
    used: HashSet<String>,
    fresh: Batch,
}

/// A save takes one snapshot. A successful write drains that part of it.
/// On failure all unwritten records precede anything noted during the save.
#[derive(Default)]
struct Batch {
    keys: Vec<(String, Vec<u8>)>,
    shaders: Vec<(String, Vec<u8>)>,
    quads: Vec<String>,
    used: Vec<String>,
    drawn: Vec<String>,
    hots: Vec<String>,
    learned: History,
    demand: Vec<super::predictive::Demand>,
}

impl Batch {
    fn waiting(&self) -> bool {
        !self.keys.is_empty()
            || !self.shaders.is_empty()
            || !self.quads.is_empty()
            || !self.used.is_empty()
            || !self.demand.is_empty()
            || !self.drawn.is_empty()
            || !self.hots.is_empty()
            || self.learned.counts() != (0, 0)
    }

    fn retry(mut self, later: &mut Batch) {
        self.keys.append(&mut later.keys);
        self.shaders.append(&mut later.shaders);
        self.quads.append(&mut later.quads);
        self.used.append(&mut later.used);
        self.demand.append(&mut later.demand);
        self.drawn.append(&mut later.drawn);
        self.hots.append(&mut later.hots);
        self.learned.extend(&later.learned);
        *later = self;
    }
}

static NOTED: Mutex<Option<Noted>> = Mutex::new(None);

/// The title created the pipeline with `key`, described by `record`, of
/// `shaders`: put aside for the next save, with the containers of its
/// shaders, if this run has not seen the key. Nothing is kept without a
/// cache folder.
pub(crate) fn note(key: &str, record: &Record, shaders: &[Arc<Shader>]) {
    if super::blobs::dir().is_none() {
        return;
    }
    let mut noted = NOTED.lock().unwrap_or_else(|e| e.into_inner());
    let noted = noted.get_or_insert_with(Noted::default);
    if noted.keys.insert(key.to_owned()) {
        noted.fresh.keys.push((key.to_owned(), record.body()));
        for s in shaders {
            if noted.shaders.insert(s.hash.clone()) {
                noted
                    .fresh
                    .shaders
                    .push((s.hash.clone(), s.container.clone()));
            }
        }
    }
}

/// Keep the first request and its related history in one writer snapshot.
/// A quad has one logical key and exactly one parent.
pub(super) fn note_used(
    key: &str,
    graphics: bool,
    parent: Option<&str>,
    demand: Option<super::predictive::Demand>,
) {
    if super::blobs::dir().is_none() {
        return;
    }
    let mut noted = NOTED.lock().unwrap_or_else(|e| e.into_inner());
    let noted = noted.get_or_insert_with(Noted::default);
    if noted.used.insert(key.to_owned()) {
        noted.fresh.used.push(key.to_owned());
        noted.fresh.demand.extend(demand);
        if graphics {
            noted.fresh.drawn.push(key.to_owned());
            noted.fresh.hots.push(key.to_owned());
        }
        if let Some(base) = parent {
            noted.fresh.quads.push(base.to_owned());
        }
    }
}

/// The keys of pipelines actually drawn with, for prioritizing next run's compile order.
pub(crate) fn used() -> HashSet<String> {
    read_keys(USED_FILE)
}

/// Called once per successful first use that compiled or took a long time.
/// Store the parent of a mask, or the exact compute key.
pub(super) fn note_learned(mask: bool, key: &str) {
    if super::blobs::dir().is_none() {
        return;
    }
    let mut noted = NOTED.lock().unwrap_or_else(|e| e.into_inner());
    noted
        .get_or_insert_with(Noted::default)
        .fresh
        .learned
        .add(mask, key);
}

pub(crate) fn drawn() -> HashSet<String> {
    read_keys(DRAWN_FILE)
}

fn read_hots_ordered_with_whole(path: &Path) -> (Vec<String>, u64) {
    let Ok(mut file) = std::fs::File::open(path) else {
        return (Vec::new(), 0);
    };
    let mut text = String::new();
    let Ok(whole) = file.read_to_string(&mut text) else {
        return (Vec::new(), 0);
    };
    let mut seen = HashSet::new();
    (
        text.lines()
            .map(str::trim)
            .filter(|key| !key.is_empty())
            .map(str::to_owned)
            .filter(|key| seen.insert(key.clone()))
            .collect(),
        whole as u64,
    )
}

pub(crate) fn hots_ordered() -> Vec<String> {
    let Some(dir) = super::blobs::dir() else {
        return Vec::new();
    };
    read_hots_ordered_with_whole(&dir.join(HOT_FILE))
        .0
        .into_iter()
        .filter(|key| key.len() == 32 && key.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(|key| key.to_ascii_lowercase())
        .collect()
}

fn read_keys(file: &str) -> HashSet<String> {
    let Some(dir) = super::blobs::dir() else {
        return HashSet::new();
    };
    keys_at(dir, file).unwrap_or_default()
}

fn keys_at(dir: &Path, file: &str) -> std::io::Result<HashSet<String>> {
    let body = match std::fs::read(dir.join(file)) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(HashSet::new()),
        other => other?,
    };
    Ok(body
        .split(|&b| b == b'\n')
        .filter_map(|row| std::str::from_utf8(row).ok())
        .map(str::trim)
        .filter(|key| key.len() == 32 && key.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_ascii_lowercase)
        .collect())
}

/// A shorter in-world save interval applies only to new promotions.
pub(crate) fn waiting(learned_only: bool) -> bool {
    NOTED
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|n| {
            if learned_only {
                n.fresh.learned.counts() != (0, 0)
            } else {
                n.fresh.waiting()
            }
        })
}

/// The files as the saves of this run know them: the keys of the list's
/// records, the hashes of the stored containers, each file's length up to
/// its last whole record, the pipelines with a quad mask variant, and
/// the pipelines actually drawn with.
struct Disk {
    recipes_stamp: Stamp,
    shaders_stamp: Stamp,
    keys: HashSet<String>,
    whole: u64,
    shaders: HashSet<String>,
    shaders_whole: u64,
    quads: HashSet<String>,
    used: HashSet<String>,
    drawn: HashSet<String>,
    hots: HashSet<String>,
}

static DISK: Mutex<Option<Disk>> = Mutex::new(None);

/// File lengths alone miss replacements of equal size. The keys are
/// content hashes, never offsets into the files. A change of either stamp
/// causes the next writer to rebuild both sets of hashes.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
struct Stamp {
    len: u64,
    created: u64,
    written: u64,
}

fn stamp(file: &File) -> std::io::Result<Stamp> {
    let metadata = file.metadata()?;
    Ok(Stamp {
        len: metadata.len(),
        created: metadata.creation_time(),
        written: metadata.last_write_time(),
    })
}

/// Sharing permits readers of the complete prefix. Another writer or a
/// replacement fails immediately, including one from an older build.
/// Closing the handle releases the exclusion even on failure or exit.
fn writer(path: &Path) -> std::io::Result<File> {
    const FILE_SHARE_READ: u32 = 1;
    File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .share_mode(FILE_SHARE_READ)
        .open(path)
}

/// Read through the held writer. Even a short read without an I/O error
/// must abort the save before we try to repair a torn tail.
fn contents(file: &mut File, stamp: Stamp) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    if bytes.len() as u64 != stamp.len {
        return Err(std::io::ErrorKind::UnexpectedEof.into());
    }
    Ok(bytes)
}

/// Appends each body behind its length, starting just past the last
/// complete record at `whole` (behind `tag` in a new file).
fn append(
    file: &mut File,
    whole: u64,
    tag: &[u8; 8],
    bodies: &[(String, Vec<u8>)],
) -> std::io::Result<Stamp> {
    let mut out = Vec::new();
    if whole == 0 {
        out.extend_from_slice(tag);
    }
    for (_, body) in bodies {
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(body);
    }
    // The caller holds both writers. Only a fresh parse under these
    // handles can authorize shortening a file to repair a torn tail.
    if file.seek(SeekFrom::End(0))? != whole {
        file.set_len(whole)?;
        file.seek(SeekFrom::Start(whole))?;
    }
    file.write_all(&out)?;
    file.sync_data()?;
    stamp(file)
}

/// Appends what was put aside and the files lack: the containers first,
/// so that the list names no shader the store has not. How many creations
/// it wrote and how many the list holds then; `None` with no cache folder
/// or nothing put aside. What a failed write leaves unwritten is put aside
/// again.
pub(crate) fn save() -> Option<std::io::Result<(usize, usize)>> {
    let dir = super::blobs::dir()?;
    let mut disk = DISK.lock().unwrap_or_else(|e| e.into_inner());
    let mut batch = {
        let mut noted = NOTED.lock().unwrap_or_else(|e| e.into_inner());
        let fresh = &mut noted.as_mut()?.fresh;
        if !fresh.waiting() {
            return None;
        }
        std::mem::take(fresh)
    };
    let result = batch.save(dir, &mut disk);
    if result.is_ok() {
        super::predictive::checkpoint(dir, &batch.demand);
    } else {
        let mut noted = NOTED.lock().unwrap_or_else(|e| e.into_inner());
        batch.retry(&mut noted.get_or_insert_with(Noted::default).fresh);
    }
    Some(result)
}

impl Disk {
    fn read(
        dir: &Path,
        recipes: &mut File,
        recipes_stamp: Stamp,
        containers: &mut File,
        shaders_stamp: Stamp,
    ) -> std::io::Result<Self> {
        let (records, whole) = parse(&contents(recipes, recipes_stamp)?);
        let mut shaders = HashSet::new();
        let shaders_whole = visit_shaders(&contents(containers, shaders_stamp)?, |hash, _| {
            shaders.insert(hash.to_hex()[..16].to_owned());
        });
        Ok(Disk {
            recipes_stamp,
            shaders_stamp,
            keys: records.iter().map(Listed::key).collect(),
            whole,
            shaders,
            shaders_whole,
            quads: keys_at(dir, QUADS_FILE)?,
            used: keys_at(dir, USED_FILE)?,
            drawn: keys_at(dir, DRAWN_FILE)?,
            hots: keys_at(dir, HOT_FILE)?,
        })
    }
}

impl Batch {
    fn save(&mut self, dir: &Path, disk: &mut Option<Disk>) -> std::io::Result<(usize, usize)> {
        // Acquire both before draining anything. On contention save()
        // requeues the whole batch in order for the next normal save.
        let mut recipes = writer(&dir.join(FILE))?;
        let mut shaders = writer(&dir.join(SHADERS_FILE))?;
        let recipes_stamp = stamp(&recipes)?;
        let shaders_stamp = stamp(&shaders)?;
        let disk = match disk {
            Some(disk)
                if disk.recipes_stamp == recipes_stamp
                    && disk.shaders_stamp == shaders_stamp
                    && disk.whole == recipes_stamp.len
                    && disk.shaders_whole == shaders_stamp.len =>
            {
                disk
            }
            _ => disk.insert(Disk::read(
                dir,
                &mut recipes,
                recipes_stamp,
                &mut shaders,
                shaders_stamp,
            )?),
        };
        self.shaders
            .retain(|(hash, _)| !disk.shaders.contains(hash));
        if !self.shaders.is_empty() {
            disk.shaders_stamp =
                append(&mut shaders, disk.shaders_whole, SHADERS_TAG, &self.shaders)?;
            disk.shaders_whole = disk.shaders_stamp.len;
            disk.shaders
                .extend(self.shaders.drain(..).map(|(hash, _)| hash));
        }
        self.keys.retain(|(key, _)| !disk.keys.contains(key));
        let count = self.keys.len();
        if count != 0 {
            disk.recipes_stamp = append(&mut recipes, disk.whole, TAG, &self.keys)?;
            disk.whole = disk.recipes_stamp.len;
            disk.keys.extend(self.keys.drain(..).map(|(key, _)| key));
        }
        for (file, fresh, saved) in [
            (QUADS_FILE, &mut self.quads, &mut disk.quads),
            (USED_FILE, &mut self.used, &mut disk.used),
            (DRAWN_FILE, &mut self.drawn, &mut disk.drawn),
            (HOT_FILE, &mut self.hots, &mut disk.hots),
        ] {
            fresh.retain(|key| !saved.contains(key));
            if !fresh.is_empty() {
                append_lines(&dir.join(file), fresh)?;
                saved.extend(fresh.drain(..));
            }
        }
        self.learned.save(dir)?;
        self.learned = History::default();
        Ok((count, disk.keys.len()))
    }
}

fn append_lines(path: &Path, keys: &[String]) -> std::io::Result<()> {
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .append(true)
        .open(path)?;
    // Keep a truncated last line from swallowing the first retried key.
    let mut text = String::new();
    if file.metadata()?.len() > 0 {
        file.seek(SeekFrom::End(-1))?;
        let mut last = [0u8];
        file.read_exact(&mut last)?;
        if last[0] != b'\n' {
            text.push('\n');
        }
    }
    for key in keys {
        text.push_str(key);
        text.push('\n');
    }
    file.write_all(text.as_bytes())
}

/// Visit only complete records, hashing each container once from its actual bytes.
fn visit_shaders<'a>(bytes: &'a [u8], mut visit: impl FnMut(blake3::Hash, &'a [u8])) -> u64 {
    if !bytes.starts_with(SHADERS_TAG) {
        return 0;
    }
    let mut at = Reader(&bytes[SHADERS_TAG.len()..]);
    let mut whole = SHADERS_TAG.len();
    while let Some(container) = at.u32().and_then(|len| at.bytes(len as usize)) {
        whole += 4 + container.len();
        visit(blake3::hash(container), container);
    }
    whole as u64
}

pub(crate) fn container_bytes() -> Vec<u8> {
    super::blobs::dir()
        .and_then(|dir| std::fs::read(dir.join(SHADERS_FILE)).ok())
        .unwrap_or_default()
}

/// The listed thread owns this index. Many recipes name the same shader: a
/// repeat should neither hash its bytes again nor contend with live creations.
pub(crate) struct ListedShaders<'a>(HashMap<String, (blake3::Hash, &'a [u8], Option<Arc<Shader>>)>);

impl<'a> ListedShaders<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Self {
        let mut entries = HashMap::new();
        visit_shaders(bytes, |full, container| {
            entries.insert(full.to_hex()[..16].to_owned(), (full, container, None));
        });
        Self(entries)
    }

    pub(crate) fn resolve(&mut self, stage: &'static str, short: &str) -> Option<Arc<Shader>> {
        let (full, bytes, held) = self.0.get_mut(short)?;
        Some(
            held.get_or_insert_with(|| super::shader_hashed(stage, bytes, *full))
                .clone(),
        )
    }
}

/// The keys of the pipelines a draw of some run asked a quad mask variant
/// of.
pub(crate) fn quads() -> HashSet<String> {
    read_keys(QUADS_FILE)
}

/// One creation read back from the file.
pub(crate) struct Listed {
    /// Stage and container hash, as `Shader` has them.
    pub(crate) shaders: Vec<(&'static str, String)>,
    /// A stream's subobjects, type and data; `None` if it was no stream.
    state: Option<Vec<(u32, Vec<u8>)>>,
}

impl Listed {
    /// The graphics state the title's call made of these subobjects.
    pub(crate) fn graphics(&self) -> Option<Box<GraphicsState>> {
        let mut graphics = Box::new(GraphicsState::default());
        for (kind, data) in self.state.as_ref()? {
            if *kind == INPUT_LAYOUT {
                let Some((names, elements)) = input_layout(data) else {
                    continue;
                };
                let layout = D3D12_INPUT_LAYOUT_DESC {
                    pInputElementDescs: elements.as_ptr(),
                    NumElements: elements.len() as u32,
                };
                let mut subobject = [0u64; 3];
                subobject[0] = u64::from(*kind);
                // SAFETY: the layout fits at +8 of the 24 bytes; the state
                // copies the elements and their names (`names` and
                // `elements` live until after the call).
                unsafe {
                    subobject
                        .as_mut_ptr()
                        .cast::<u8>()
                        .add(8)
                        .cast::<D3D12_INPUT_LAYOUT_DESC>()
                        .write_unaligned(layout);
                    graphics.read(*kind, subobject.as_ptr().cast());
                }
                drop(names);
            } else {
                // The type, then the data as the title had it at +4; the
                // room of the largest subobject, so a short record reads
                // zeros.
                let mut subobject = [0u8; 4 + 336];
                subobject[..4].copy_from_slice(&kind.to_le_bytes());
                let len = data.len().min(336);
                subobject[4..4 + len].copy_from_slice(&data[..len]);
                // SAFETY: a whole subobject of any type the state reads.
                unsafe { graphics.read(*kind, subobject.as_ptr()) };
            }
        }
        Some(graphics)
    }

    /// The key the title pipeline has across runs (`make::key_of`).
    pub(crate) fn key(&self) -> String {
        super::make::key_of(
            self.shaders
                .iter()
                .map(|(stage, hash)| (*stage, hash.as_str())),
            self.graphics().as_deref(),
        )
    }
}

/// An input layout's names and elements from a record's data.
fn input_layout(data: &[u8]) -> Option<(Vec<CString>, Vec<D3D12_INPUT_ELEMENT_DESC>)> {
    let mut at = Reader(data);
    let count = at.u32()?;
    let mut names = Vec::new();
    let mut fields = Vec::new();
    for _ in 0..count {
        let len = at.u32()? as usize;
        names.push(CString::new(at.bytes(len)?).ok()?);
        fields.push([
            at.u32()?,
            at.u32()?,
            at.u32()?,
            at.u32()?,
            at.u32()?,
            at.u32()?,
        ]);
    }
    let elements = names
        .iter()
        .zip(fields)
        .map(|(name, f)| D3D12_INPUT_ELEMENT_DESC {
            SemanticName: PCSTR(name.as_ptr().cast()),
            SemanticIndex: f[0],
            Format: DXGI_FORMAT(f[1] as i32),
            InputSlot: f[2],
            AlignedByteOffset: f[3],
            InputSlotClass: D3D12_INPUT_CLASSIFICATION(f[4] as i32),
            InstanceDataStepRate: f[5],
        })
        .collect();
    Some((names, elements))
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn bytes(&mut self, len: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        Some(taken)
    }

    fn u8(&mut self) -> Option<u8> {
        self.bytes(1).map(|b| b[0])
    }

    fn u32(&mut self) -> Option<u32> {
        self.bytes(4)
            .and_then(|b| b.try_into().ok())
            .map(u32::from_le_bytes)
    }

    fn u64(&mut self) -> Option<u64> {
        self.bytes(8)
            .and_then(|b| b.try_into().ok())
            .map(u64::from_le_bytes)
    }
}

/// One record's body.
fn listed(body: &[u8]) -> Option<Listed> {
    let mut at = Reader(body);
    let mut shaders = Vec::new();
    for _ in 0..at.u8()? {
        let stage = *STAGES.get(usize::from(at.u8()?))?;
        shaders.push((stage, format!("{:016x}", at.u64()?)));
    }
    let state = match at.u8()? {
        0 => None,
        _ => {
            let mut state = Vec::new();
            while !at.0.is_empty() {
                let kind = at.u32()?;
                let len = at.u32()? as usize;
                state.push((kind, at.bytes(len)?.to_vec()));
            }
            Some(state)
        }
    };
    Some(Listed { shaders, state })
}

/// The records of a file's bytes, and the length up to the last whole one
/// (0 for a file of another tag, or none).
fn parse(bytes: &[u8]) -> (Vec<Listed>, u64) {
    let mut records = Vec::new();
    if !bytes.starts_with(TAG) {
        return (records, 0);
    }
    let mut at = Reader(&bytes[TAG.len()..]);
    let mut whole = TAG.len();
    while let Some(record) = at
        .u32()
        .and_then(|len| Some((len, at.bytes(len as usize)?)))
        .and_then(|(len, body)| listed(body).map(|l| (len, l)))
    {
        whole += 4 + record.0 as usize;
        records.push(record.1);
    }
    (records, whole as u64)
}

/// Every creation the file holds; empty with no cache
/// folder or no file.
pub(crate) fn list() -> Vec<Listed> {
    let Some(dir) = super::blobs::dir() else {
        return Vec::new();
    };
    parse(&std::fs::read(dir.join(FILE)).unwrap_or_default()).0
}

/// Three existing live-use examples in an otherwise empty test process.
/// Keep the source read-only and copy only the selected recipes to the run.
#[cfg(test)]
pub(super) fn private_examples(
    dir: &Path,
    offset: usize,
) -> Vec<(Record, Listed, Vec<Arc<Shader>>)> {
    let list = parse(&std::fs::read(dir.join(FILE)).unwrap()).0;
    let bytes = std::fs::read(dir.join(SHADERS_FILE)).unwrap();
    let mut stored = ListedShaders::new(&bytes);
    let used = keys_at(dir, USED_FILE).unwrap();
    let masks = keys_at(dir, QUADS_FILE).unwrap();
    let mut found = HashSet::new();
    let mut skipped = HashMap::new();
    let mut examples = Vec::new();
    for listed in list {
        let Some(stage) = ["compute", "mesh", "vertex"]
            .into_iter()
            .find(|stage| listed.shaders.iter().any(|(s, _)| s == stage))
        else {
            continue;
        };
        if found.contains(stage) {
            continue;
        }
        let key = listed.key();
        if !used.contains(&key) || (stage == "mesh" && !masks.contains(&key)) {
            continue;
        }
        let skipped = skipped.entry(stage).or_insert(0);
        if *skipped < offset {
            *skipped += 1;
            continue;
        }
        let shaders: Vec<_> = listed
            .shaders
            .iter()
            .map(|(stage, short)| stored.resolve(stage, short).unwrap())
            .collect();
        let mut record = Record::new(listed.state.is_some());
        for shader in &shaders {
            record.shader(shader);
        }
        if let (Some(state), Some(items)) = (&mut record.state, &listed.state) {
            for (kind, data) in items {
                state.extend_from_slice(&kind.to_le_bytes());
                state.extend_from_slice(&(data.len() as u32).to_le_bytes());
                state.extend_from_slice(data);
            }
        }
        examples.push((record, listed, shaders));
        found.insert(stage);
        if found.len() == 3 {
            break;
        }
    }
    assert_eq!(
        found.len(),
        3,
        "need used compute, vertex and masked mesh examples"
    );
    examples
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn overlapping_saves_retry_without_truncating_another_writers_records() -> std::io::Result<()> {
        use std::fs;

        fn recipe(data: &[u8]) -> Batch {
            let hash = blake3::hash(data).to_hex()[..16].to_owned();
            let mut body = vec![1, 5]; // one compute shader
            body.extend_from_slice(&u64::from_str_radix(&hash, 16).unwrap().to_le_bytes());
            body.push(0);
            Batch {
                keys: vec![(listed(&body).unwrap().key(), body)],
                shaders: vec![(hash, data.to_vec())],
                ..Batch::default()
            }
        }

        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap();
        let dir = std::env::temp_dir().join(format!(
            "vint-created-{}-{}",
            std::process::id(),
            now.as_nanos()
        ));
        fs::create_dir(&dir)?;
        let (mut a, mut b) = (None, None);
        assert_eq!(recipe(b"one").save(&dir, &mut a)?, (1, 1));
        assert_eq!(recipe(b"two").save(&dir, &mut b)?, (1, 2));

        // Simulate the other process holding a writer open. Readers can
        // still observe the complete prefix. No part of a blocked batch
        // should be drained before both binary files are available.
        let held = writer(&dir.join(FILE))?;
        let prefix = fs::read(dir.join(SHADERS_FILE))?;
        let mut retry = recipe(b"three");
        std::thread::scope(|scope| {
            scope
                .spawn(|| {
                    assert!(retry.save(&dir, &mut a).is_err());
                })
                .join()
                .unwrap();
        });
        assert_eq!(retry.shaders.len(), 1);
        assert_eq!(retry.keys.len(), 1);
        assert_eq!(fs::read(dir.join(SHADERS_FILE))?, prefix);
        let recipes = fs::read(dir.join(FILE))?;
        assert_eq!(parse(&recipes).0.len(), 2);
        drop(held);

        // The first writer still remembers only "one". Retrying must
        // preserve "two" in both files, including its original key.
        assert_eq!(retry.save(&dir, &mut a)?, (1, 3));
        assert_eq!(recipe(b"three").save(&dir, &mut b)?, (0, 3));
        let all = fs::read(dir.join(FILE))?;
        assert!(all.starts_with(&recipes));
        assert_eq!(parse(&all).0.len(), 3);
        let shaders = fs::read(dir.join(SHADERS_FILE))?;
        assert!(shaders.starts_with(&prefix));
        let mut bodies = Vec::new();
        let whole = visit_shaders(&shaders, |_, data| bodies.push(data));
        assert_eq!(whole, shaders.len() as u64);
        assert_eq!(bodies, [b"one".as_slice(), b"two", b"three"]);
        assert_eq!(
            a.as_ref().unwrap().recipes_stamp,
            stamp(&File::open(dir.join(FILE))?)?
        );
        assert_eq!(
            a.as_ref().unwrap().shaders_stamp,
            stamp(&File::open(dir.join(SHADERS_FILE))?)?
        );

        // The last record is replaced with another of equal size. Make
        // its timestamp unambiguous even on a coarse filesystem clock.
        let other = recipe(b"other");
        for (file, bytes, tail) in [
            (FILE, &all, &other.keys[0].1),
            (SHADERS_FILE, &shaders, &other.shaders[0].1),
        ] {
            let mut file = writer(&dir.join(file))?;
            file.seek(SeekFrom::Start((bytes.len() - tail.len()) as u64))?;
            file.write_all(tail)?;
            file.set_modified(
                std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000),
            )?;
        }
        assert_eq!(recipe(b"three").save(&dir, &mut a)?, (1, 4));

        // A partial length word left by a killed writer can be repaired,
        // preserving the intact prefix across both appends.
        for file in [FILE, SHADERS_FILE] {
            File::options()
                .append(true)
                .open(dir.join(file))?
                .write_all(&[1, 0])?;
        }
        assert_eq!(recipe(b"five").save(&dir, &mut a)?, (1, 5));
        let all = fs::read(dir.join(FILE))?;
        assert_eq!(parse(&all).1, all.len() as u64);
        let shaders = fs::read(dir.join(SHADERS_FILE))?;
        let mut bodies = Vec::new();
        let whole = visit_shaders(&shaders, |_, data| bodies.push(data));
        assert_eq!(whole, shaders.len() as u64);
        assert_eq!(
            bodies,
            [b"one".as_slice(), b"two", b"other", b"three", b"five"]
        );
        fs::remove_file(dir.join(FILE))?;
        fs::remove_file(dir.join(SHADERS_FILE))?;
        fs::remove_dir(dir)
    }

    #[test]
    fn pipeline_learning_retry_keeps_all_unwritten_keys_and_preserves_order() {
        let dir = std::env::temp_dir().join(format!("vint-learning-retry-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let mut disk = None;
        Batch::default().save(&dir, &mut disk).unwrap();
        let key = "a".repeat(32);
        let next = "b".repeat(32);
        let mut batch = Batch::default();
        batch.used.push(key.clone());
        batch.drawn.push(key.clone());
        batch.quads.push(key.clone());
        batch.hots.push(key.clone());
        batch.learned.add(true, &key);
        // The mask file succeeds, opening the usage file fails.
        std::fs::create_dir(dir.join(USED_FILE)).unwrap();
        assert!(batch.save(&dir, &mut disk).is_err());
        assert!(batch.quads.is_empty());
        assert!(batch.waiting());
        std::fs::remove_dir(dir.join(USED_FILE)).unwrap();
        std::fs::write(dir.join(USED_FILE), b"bad\xff\ntorn").unwrap();
        let mut later = Batch::default();
        later.hots.push(next.clone());
        later.learned.add(false, &next);
        batch.retry(&mut later);
        assert_eq!(later.save(&dir, &mut disk).unwrap(), (0, 0));
        assert!(!later.waiting());
        let mut loaded = None;
        Batch::default().save(&dir, &mut loaded).unwrap();
        let loaded = loaded.unwrap();
        assert!(loaded.used.contains(&key));
        assert!(loaded.drawn.contains(&key));
        assert_eq!(
            read_hots_ordered_with_whole(&dir.join(HOT_FILE)).0,
            [key.clone(), next.clone()]
        );
        let history = History::load(&dir).unwrap();
        assert!(history.mask(&key) && history.compute(&next));
        assert_eq!(
            std::fs::read_to_string(dir.join(QUADS_FILE)).unwrap(),
            format!("{key}\n")
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn listed_shaders_share_live_creations_and_ignore_a_torn_last_record() {
        let data = b"synthetic listed shader";
        let mut file = SHADERS_TAG.to_vec();
        file.extend_from_slice(&(data.len() as u32).to_le_bytes());
        file.extend_from_slice(data);
        let whole = file.len();
        file.extend_from_slice(&12u32.to_le_bytes());
        file.push(9);
        let mut count = 0;
        assert_eq!(visit_shaders(&file, |_, _| count += 1), whole as u64);
        assert_eq!(count, 1);
        let live = super::super::shader("pixel", data);
        let mut stored = ListedShaders::new(&file);
        assert!(stored.resolve("pixel", "not in the file").is_none());
        for _ in 0..2 {
            assert!(Arc::ptr_eq(
                &live,
                &stored.resolve("pixel", &live.hash).unwrap()
            ));
        }
    }

    #[test]
    fn usage_key_files_append_in_first_use_order() {
        let dir = std::env::temp_dir().join(format!("vint-usage-files-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let drawn = dir.join(DRAWN_FILE);
        let hot = dir.join(HOT_FILE);
        append_lines(&drawn, &["first-drawn".into(), "second-drawn".into()]).unwrap();
        append_lines(&drawn, &["third-drawn".into()]).unwrap();
        append_lines(&hot, &["first-hot".into()]).unwrap();
        append_lines(&hot, &["second-hot".into()]).unwrap();
        assert_eq!(
            read_hots_ordered_with_whole(&drawn).0,
            ["first-drawn", "second-drawn", "third-drawn"]
        );
        assert_eq!(
            read_hots_ordered_with_whole(&hot).0,
            ["first-hot", "second-hot"]
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    #[ignore = "offline timing: VINT_LIST_BENCH_DIR is a private, populated pipeline cache"]
    fn compare_listed_shader_resolution() {
        use std::time::Instant;
        let Some(dir) = std::env::var_os("VINT_LIST_BENCH_DIR").map(std::path::PathBuf::from)
        else {
            return;
        };
        let recipes = parse(&std::fs::read(dir.join(FILE)).unwrap()).0;
        let bytes = std::fs::read(dir.join(SHADERS_FILE)).unwrap();
        let mut expected = None;
        for fast in [false, true, true, false] {
            let began = Instant::now();
            let mut stored = ListedShaders::new(&bytes);
            let mut used = 0;
            let mut fingerprint = blake3::Hasher::new();
            for r in &recipes {
                for (stage, short) in &r.shaders {
                    let s = if fast {
                        stored.resolve(stage, short).unwrap()
                    } else {
                        super::super::shader(stage, stored.0.get(short).unwrap().1)
                    };
                    fingerprint.update(s.stage.as_bytes());
                    fingerprint.update(s.hash.as_bytes());
                    used += 1;
                }
            }
            let digest = fingerprint.finalize();
            assert_eq!(expected.get_or_insert(digest), &digest);
            println!(
                "listed resolver cached={fast} records={} references={used} containers={} ms={:.2}",
                recipes.len(),
                stored.0.len(),
                began.elapsed().as_secs_f64() * 1000.0
            );
        }
    }
}
