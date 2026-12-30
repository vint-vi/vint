//! The asset store written by `enginehook prewarm` and read by play: ONE data
//! file holding every converted unit and ONE sorted manifest ([`crate::table`]).
//!
//! Files under the kind's folder ([`crate::kind_dir`]): the data file (payloads, appended in large
//! coalesced writes, no size limit; `store.data`, or `store-<n>.data` where an
//! earlier program's compaction made a new file, [`data_name`]: the manifest
//! names its generation),
//! `store.manifest` (final, written once when the prewarm finishes) and
//! `store.manifest.copy` (the same bytes: the manifest is the only record of
//! where the payloads are, so a damaged one is replaced from it at open,
//! [`load_final`]),
//! `store.checkpoint` (same format, replaced atomically every
//! [`CHECKPOINT_BYTES`] or [`CHECKPOINT_EVERY`] while writing). A data file
//! of another generation than the manifest's is a leftover of such a
//! compaction and is removed at open.
//!
//! Play opens the final manifest in one read and uses it as loaded: every
//! lookup knows offset and size at once, no I/O. A data file shorter than the
//! manifest names is `cache-store-length`; so is a longer one beside a
//! checkpoint (an unfinished conversion). A longer one alone is what an
//! interrupted compaction left, and is cut ([`compact`]).
//! An interrupted prewarm resumes from its last checkpoint: the data file is
//! cut to the checkpoint's length and the converted keys are skipped. While
//! many payloads are superseded the checkpoint takes the final manifest's
//! place, and new payloads go into the dead bytes it does not name
//! ([`reuse`]). A
//! folder of the earlier index-and-packs layout is refused by play
//! (`cache-old-layout`); the prewarm migrates it (`migrate`): every payload
//! is copied verbatim with its checksum verified, the manifest is written,
//! and only then are the old files removed.
//!
//! A writing session leaves `store.writing` beside the data file until it
//! ends; one found at the next open for writing has every payload compared
//! with its checksum before the conversion goes on ([`recheck`]).
//!
//! A payload becomes visible (`get`, `contains`, `read_stored`) once its
//! bytes are written, never before.

use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use enginehook_contract::progress::{DiskWork, Signal, note};
use enginehook_contract::refusal::Refusal;
use enginehook_telemetry::{count, counters};
use std::collections::{HashMap, HashSet};
use parking_lot::{Mutex, RwLock};

use crate::checksum::checksum;
use crate::index::{Entry, Place};
use crate::key::Key;
use crate::manifest::{Identity, prepare_kind};
use crate::pack::{read_some, write_some};
use crate::refusals::{
    CACHE_DISK_FULL, CACHE_ENTRY_CORRUPT, CACHE_IO, CACHE_KEY_RANGE, CACHE_MANIFEST_RESTORED, CACHE_OLD_LAYOUT, CACHE_PLAY_ONLY, CACHE_STORE_CORRUPT,
    CACHE_STORE_LENGTH, CACHE_STORE_UNCHECKED, CACHE_WRITER_STOPPED,
};
use crate::table::{HEADER_LEN, Header, Play, Table, mark_stamped};

pub(crate) mod compact;
mod migrate;
mod recheck;
mod reuse;
mod room;
pub(crate) use room::refusal as refusal_of;
pub use compact::{Compacted, Compaction, Dead};
pub use migrate::Migrate;
pub use recheck::Recheck;
pub(crate) use reuse::Pace;
use reuse::Spot;
pub use room::free_space;

counters! {
    pub STORE_WRITE = "store/write";
    pub STORE_WRITE_BYTES = "store/write-bytes";
    pub STORE_CHECKPOINT = "store/checkpoint";
    pub STORE_DISCARDED = "store/checkpoint-discarded";
}

pub const DATA: &str = "store.data";

/// The data file of `generation`: `store.data` for 0, `store-<n>.data` after
/// the n-th compaction of a program that copied the store into a new file.
pub fn data_name(generation: u64) -> String {
    if generation == 0 { DATA.to_owned() } else { format!("store-{generation}.data") }
}
pub const MANIFEST: &str = "store.manifest";
pub const CHECKPOINT: &str = "store.checkpoint";
pub const MANIFEST_COPY: &str = "store.manifest.copy";
/// What an append gathers for one write ([`Pace`]).
pub const CHUNK: usize = 16 << 20;
pub const CHECKPOINT_BYTES: u64 = 4 << 30;
pub const CHECKPOINT_EVERY: Duration = Duration::from_secs(120);
const PUBLISH_DELAY: Duration = Duration::from_millis(25);
/// VINT, 2026-12-30. A selective CPU marker occupies one payload byte but
/// still needs a whole entry and key. Bound pending metadata as well as
/// payload bytes, even when producers keep the queue busy.
const MAX_STAGED_ENTRIES: usize = 32 * 1024;

struct Put {
    key: Key,
    kind: u8,
    raw_len: u32,
    stored: Vec<u8>,
    /// Supersedes an entry of the loaded manifest ([`AssetStore::put_replace_wait`]).
    replace: bool,
}

enum Msg {
    Put(Put),
    /// Leave an entry of the loaded manifest out of the next ones ([`AssetStore::drop_wait`]).
    Drop(Key),
    /// Write the final manifest; the store then holds everything.
    Finish(SyncSender<Result<(), Refusal>>),
    Stop,
}

/// The loaded manifest: whole for a store that is written or listed, only the
/// places for play.
enum Base {
    Whole(Table),
    Play(Play),
}

impl Base {
    fn get(&self, key: Key) -> Option<Place> {
        match self {
            Self::Whole(table) => table.get(key).map(Place::from),
            Self::Play(play) => play.get(key),
        }
    }

    fn checksum(&self, key: Key) -> Result<Option<u64>, Refusal> {
        match self {
            Self::Whole(table) => Ok(table.get(key).map(|e| e.checksum)),
            Self::Play(play) => play.checksum(key),
        }
    }

    fn len(&self) -> usize {
        match self {
            Self::Whole(table) => table.len(),
            Self::Play(play) => play.len(),
        }
    }

    fn whole(&self) -> Result<&Table, Refusal> {
        match self {
            Self::Whole(table) => Ok(table),
            Self::Play(_) => Err(CACHE_PLAY_ONLY),
        }
    }
}

struct Shared {
    base: Base,
    /// Payloads the check after a dead writing session took out of `base`.
    damaged: usize,
    fresh: RwLock<HashMap<Key, Entry>>,
    failed: Mutex<Option<Refusal>>,
    /// Checkpoints the writer's loop tried.
    #[cfg(test)]
    checkpoints_tried: std::sync::atomic::AtomicUsize,
}

impl Shared {
    fn new(base: Base, damaged: usize) -> Self {
        Self {
            base,
            damaged,
            fresh: RwLock::new(HashMap::new()),
            failed: Mutex::new(None),
            #[cfg(test)]
            checkpoints_tried: std::sync::atomic::AtomicUsize::new(0),
        }
    }
}

pub struct AssetStore {
    dir: PathBuf,
    /// The data file the manifest names ([`data_name`]).
    data_path: PathBuf,
    shared: Arc<Shared>,
    data: Option<Arc<File>>,
    tx: Option<SyncSender<Msg>>,
    handle: Option<JoinHandle<()>>,
    /// The kind's lock; none for an inspection ([`AssetStore::open_inspect`]).
    _lock: Option<File>,
}

pub(crate) fn read_exact_at(file: &File, buf: &mut [u8], off: u64) -> Result<(), Refusal> {
    let mut done = 0;
    while done < buf.len() {
        match read_some(file, &mut buf[done..], off + done as u64) {
            Ok(0) => return Err(CACHE_IO),
            Ok(n) => done += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return Err(CACHE_IO),
        }
    }
    Ok(())
}

fn old_layout(dir: &Path) -> bool {
    dir.join("index.bin").exists() || dir.join("packs").exists()
}

fn load(path: &Path) -> Result<Option<Table>, Refusal> {
    load_as(path, |file, len| Table::read(file, len))
}

fn load_as<T>(path: &Path, read: impl FnOnce(File, u64) -> Result<T, Refusal>) -> Result<Option<T>, Refusal> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(CACHE_IO),
    };
    let len = file.metadata().map_err(|_| CACHE_IO)?.len();
    read(file, len).map(Some)
}

/// The final manifest of `dir`. A damaged one is replaced from its copy,
/// which names the same state ([`write_final`]); `cache-store-corrupt` when
/// the copy is missing or damaged too. Call under the kind's lock.
fn load_final(dir: &Path) -> Result<Option<Table>, Refusal> {
    load_final_as(dir, |file, len| Table::read(file, len))
}

fn load_final_as<T>(dir: &Path, read: impl Fn(File, u64) -> Result<T, Refusal>) -> Result<Option<T>, Refusal> {
    let manifest = dir.join(MANIFEST);
    match load_as(&manifest, &read) {
        Err(damaged) if damaged == CACHE_STORE_CORRUPT => {
            let image = fs::read(dir.join(MANIFEST_COPY)).map_err(|e| if e.kind() == std::io::ErrorKind::NotFound { damaged } else { CACHE_IO })?;
            let entries = Table::parse(&image)?.len();
            enginehook_contract::durable::replace(&manifest.with_extension("tmp"), &manifest, &[&image]).map_err(|_| CACHE_IO)?;
            tracing::warn!(refusal = CACHE_MANIFEST_RESTORED.name(), entries, "cache: damaged store manifest replaced from its copy");
            load_as(&manifest, &read)
        }
        other => other,
    }
}

/// Replaces the final manifest of `dir` by `image`, then its copy. The old
/// copy goes first: there is never one that names another state.
fn write_final(dir: &Path, image: &[u8]) -> Result<(), Refusal> {
    let (manifest, copy) = (dir.join(MANIFEST), dir.join(MANIFEST_COPY));
    match fs::remove_file(&copy) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(CACHE_IO),
        _ => {}
    }
    enginehook_contract::durable::replace_landed(&manifest.with_extension("tmp"), &manifest, &[image]).map_err(|e| room::refusal(&e))?;
    // The store is whole without its copy: a failure costs the copy only.
    if enginehook_contract::durable::replace(&copy.with_extension("tmp"), &copy, &[image]).is_err() {
        tracing::warn!("cache: the store manifest's copy was not written");
    }
    Ok(())
}

/// The final manifest of `dir` and its data file, checked by length; no final
/// manifest is an empty store.
fn open_final<T>(dir: &Path, manifest: Option<T>, header: impl Fn(&T) -> Option<Header>) -> Result<Opened<T>, Refusal> {
    let Some((t, head)) = manifest.and_then(|t| header(&t).filter(|h| h.final_).map(|h| (t, h))) else { return Ok(None) };
    let file = OpenOptions::new().read(true).open(dir.join(data_name(head.generation))).map_err(|_| CACHE_STORE_LENGTH)?;
    let len = file.metadata().map_err(|_| CACHE_IO)?.len();
    if len < head.data_len || (len > head.data_len && dir.join(CHECKPOINT).exists()) {
        return Err(CACHE_STORE_LENGTH);
    }
    Ok(Some((t, head, Arc::new(file))))
}

/// What opening a store for writing tells its caller before it returns.
#[derive(Clone, Copy, Debug)]
pub enum Opening {
    /// The check after a writing session that did not end ([`recheck`]).
    Recheck(Recheck),
    /// The migration of an earlier-layout folder.
    Migrate(Migrate),
}

/// A final manifest, its header and its data file.
type Opened<T> = Option<(T, Header, Arc<File>)>;

impl AssetStore {
    /// Opens the finished store for play: the final manifest in one read, the
    /// data file by its length. No manifest is an empty store (every
    /// lookup misses); an unfinished prewarm's checkpoint is not used.
    pub fn open_read(root: &Path, kind: &str, identity: &Identity) -> Result<Self, Refusal> {
        Self::open_reader(root, kind, identity, false)
    }

    /// VINT, 2026-12-30. Selective archive reads require the entire key, even
    /// for absent requests sharing a compact index fingerprint. Hold the full
    /// checked table in memory while retaining the normal play lock and recovery.
    pub fn open_read_exact(root: &Path, kind: &str, identity: &Identity) -> Result<Self, Refusal> {
        Self::open_reader(root, kind, identity, true)
    }

    fn open_reader(root: &Path, kind: &str, identity: &Identity, exact: bool) -> Result<Self, Refusal> {
        let lock = crate::lock_kind(root, kind)?;
        let dir = prepare_kind(root, kind, identity)?;
        if old_layout(&dir) {
            return Err(CACHE_OLD_LAYOUT);
        }
        if recheck::marked(&dir) {
            return Err(CACHE_STORE_UNCHECKED);
        }
        let manifest = if exact {
            load_final(&dir)?.map(Base::Whole)
        } else {
            load_final_as(&dir, Play::open)?.map(Base::Play)
        };
        let header = |base: &Base| match base {
            Base::Whole(table) => table.header(),
            Base::Play(play) => Some(play.header()),
        };
        let (base, generation, data) = match open_final(&dir, manifest, header)? {
            Some((base, head, data)) => {
                // A compaction interrupted after its commit left the end uncut.
                if data.metadata().map_err(|_| CACHE_IO)?.len() > head.data_len {
                    compact::cut_leftover(&dir.join(data_name(head.generation)), head.data_len);
                }
                (base, head.generation, Some(data))
            }
            None => (Base::Whole(Table::empty()), 0, None),
        };
        compact::remove_other_generations(&dir, generation);
        let data_path = dir.join(data_name(generation));
        let shared = Arc::new(Shared::new(base, 0));
        Ok(Self { dir, data_path, shared, data, tx: None, handle: None, _lock: Some(lock) })
    }

    /// Whether [`Self::open_read`] finds a finished store: a final manifest
    /// and the data it names, no unfinished conversion beside it and no mark
    /// of a writing session that did not end ([`recheck`]). One header
    /// and one length, no lock, nothing changed (the boot's check: a stamp
    /// beside the store does not say it is still there).
    pub fn finished(root: &Path, kind: &str, identity: &Identity) -> bool {
        Self::finished_header(root, kind, identity).is_some()
    }

    /// [`Self::finished`] by a program that keeps stamps true
    /// ([`mark_stamped`]): for a store whose entries a rule change supersedes.
    pub fn finished_stamped(root: &Path, kind: &str, identity: &Identity) -> bool {
        Self::finished_header(root, kind, identity).is_some_and(|h| h.stamped)
    }

    fn finished_header(root: &Path, kind: &str, identity: &Identity) -> Option<Header> {
        use std::io::Read;
        let dir = crate::kind_dir(root, kind, identity).ok()?;
        let mut head = [0u8; HEADER_LEN];
        File::open(dir.join(MANIFEST)).and_then(|mut f| f.read_exact(&mut head)).ok()?;
        if recheck::marked(&dir) {
            return None;
        }
        open_final(&dir, Header::parse(&head), |h| Some(*h)).ok()?.map(|(_, header, _)| header)
    }

    /// Opens a store folder (`<root>/<kind>`) for offline inspection: reads
    /// the final manifest and the data file, and nothing
    /// else. No lock, no identity check, nothing created, cleared or
    /// migrated, so it is safe on a store of any identity, but a prewarm
    /// writing at the same time is the caller's to avoid. No final manifest
    /// is an empty store; the earlier index-and-packs layout is refused
    /// (`cache-old-layout`).
    pub fn open_inspect(dir: &Path) -> Result<Self, Refusal> {
        if old_layout(dir) {
            return Err(CACHE_OLD_LAYOUT);
        }
        let (table, generation, data) = match open_final(dir, load(&dir.join(MANIFEST))?, Table::header)? {
            Some((table, head, data)) => (table, head.generation, Some(data)),
            None => (Table::empty(), 0, None),
        };
        let data_path = dir.join(data_name(generation));
        let shared = Arc::new(Shared::new(Base::Whole(table), 0));
        Ok(Self { dir: dir.to_path_buf(), data_path, shared, data, tx: None, handle: None, _lock: None })
    }

    /// Every entry of the final manifest of a store opened with
    /// [`Self::open_inspect`] or [`Self::open_read_exact`]. The compact
    /// play index from [`Self::open_read`] cannot enumerate the keys.
    pub fn entries(&self) -> Result<impl Iterator<Item = (Key, Entry)> + '_, Refusal> {
        self.shared.base.whole().map(Table::iter)
    }

    /// Opens for the prewarm: resumes from the newest valid manifest (final
    /// or checkpoint), cutting the data file to the length it names; with no
    /// usable manifest, or a data file shorter than it names, starts empty. An
    /// earlier-layout folder of the same identity is migrated into the store
    /// (its payloads copied verbatim, then its files removed); one of another
    /// identity is left as it is.
    pub fn open_write(root: &Path, kind: &str, identity: &Identity) -> Result<Self, Refusal> {
        Self::open_write_with(root, kind, identity, &|_| {})
    }

    /// [`open_write`](Self::open_write), reporting the migration of an
    /// earlier-layout folder and the check after a writing session that did
    /// not end (see [`Opening`]) to `on`.
    pub fn open_write_with(root: &Path, kind: &str, identity: &Identity, on: &dyn Fn(Opening)) -> Result<Self, Refusal> {
        Self::open_write_at(root, kind, identity, on, Pace::default())
    }

    pub(crate) fn open_write_at(root: &Path, kind: &str, identity: &Identity, on: &dyn Fn(Opening), pace: Pace) -> Result<Self, Refusal> {
        let lock = crate::lock_kind(root, kind)?;
        let dir = prepare_kind(root, kind, identity)?;
        let mut table: Option<Table> = None;
        let mut final_len = None;
        for found in [load_final(&dir), load(&dir.join(CHECKPOINT))] {
            // A manifest damaged with its copy is not resumable; the
            // checkpoint may be. A checkpoint of another data file than the
            // final manifest's (an earlier program's compaction) is not.
            let found = match found {
                Ok(found) => found,
                Err(damaged) if damaged == CACHE_STORE_CORRUPT => {
                    tracing::warn!(refusal = damaged.name(), kind, "cache: a store manifest is damaged and has no usable copy");
                    None
                }
                // A file held by another program for a moment is no damage:
                // starting empty would cut the payloads.
                Err(io) => return Err(io),
            };
            if let Some(t) = &found
                && t.is_final()
            {
                final_len = Some(t.data_len());
            }
            if let Some(t) = found
                && table.as_ref().is_none_or(|have| t.generation() == have.generation() && t.data_len() > have.data_len())
            {
                table = Some(t);
            }
        }
        let mut table = table.unwrap_or_else(Table::empty);
        let open = |path: &Path| OpenOptions::new().read(true).write(true).create(true).truncate(false).open(path).map_err(|_| CACHE_IO);
        let mut data_path = dir.join(data_name(table.generation()));
        let mut file = open(&data_path)?;
        let have = file.metadata().map_err(|_| CACHE_IO)?.len();
        if have < table.data_len() {
            count!(STORE_DISCARDED);
            table = Table::empty();
            final_len = None;
            // Neither names bytes the folder holds; the next ones replace them.
            for name in [MANIFEST, MANIFEST_COPY, CHECKPOINT] {
                let _ = fs::remove_file(dir.join(name));
            }
            if data_path != dir.join(DATA) {
                drop(file);
                data_path = dir.join(data_name(table.generation()));
                file = open(&data_path)?;
            }
        }
        let generation = table.generation();
        // An earlier program's interrupted compaction left the other data file.
        compact::remove_other_generations(&dir, generation);
        let start = table.data_len();
        if file.metadata().map_err(|_| CACHE_IO)?.len() != start {
            file.set_len(start).map_err(|_| CACHE_IO)?;
        }
        // The last writing session did not end: what it left is read before
        // anything is built on it.
        let mut marked = recheck::marked(&dir);
        let mut damaged = 0;
        if marked {
            (table, damaged) = recheck::settle(&file, table, &|e| on(Opening::Recheck(e)))?;
            if damaged == 0 {
                recheck::unmark(&dir)?;
                marked = false;
            }
        }
        let shared = Arc::new(Shared::new(Base::Whole(table), damaged));
        let file = Arc::new(file);
        let (tx, rx) = mpsc::sync_channel(256);
        let state = Writer {
            shared: shared.clone(),
            file: file.clone(),
            dir: dir.clone(),
            generation,
            pace,
            final_len,
            spot: Spot::new(start),
            buf: Vec::with_capacity(CHUNK + (CHUNK >> 3)),
            staged: Vec::new(),
            staged_keys: HashSet::new(),
            gone: HashSet::new(),
            since_checkpoint: 0,
            last_checkpoint: Instant::now(),
            dirty: false,
            checkpointed: false,
            marked,
            owing: damaged != 0,
            checkpoint_failing: false,
        };
        let handle = std::thread::spawn(move || state.run(rx, CHECKPOINT_EVERY));
        let store = Self { dir, data_path, shared, data: Some(file), tx: Some(tx), handle: Some(handle), _lock: Some(lock) };
        if old_layout(&store.dir) {
            store.migrate(&|e| on(Opening::Migrate(e)))?;
        }
        Ok(store)
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Removes old generations of the kind, after a finished conversion of
    /// `identity`'s closed its store: never this one nor the one used just
    /// before; of the others, the last used stay while all those beside this
    /// one hold at most `percent` of its bytes.
    pub fn evict_older(root: &Path, kind: &str, identity: &Identity, percent: u64) -> Result<crate::Evicted, Refusal> {
        let _lock = crate::lock_kind(root, kind)?;
        crate::generation::evict(root, kind, identity, percent)
    }

    /// The single data file DirectStorage opens (play, after `open_read`).
    pub fn data_path(&self) -> PathBuf {
        self.data_path.clone()
    }

    /// The entry of `key`. While writing, an entry written in this run
    /// (which may supersede the loaded manifest's, [`Self::put_replace_wait`])
    /// answers first.
    #[inline]
    pub fn get(&self, key: Key) -> Option<Place> {
        self.fresh(key).map(Place::from).or_else(|| self.shared.base.get(key))
    }

    #[inline]
    fn fresh(&self, key: Key) -> Option<Entry> {
        if self.tx.is_some() { self.shared.fresh.read().get(&key).copied() } else { None }
    }

    #[inline]
    pub fn contains(&self, key: Key) -> bool {
        self.get(key).is_some()
    }

    pub fn len(&self) -> usize {
        let base = &self.shared.base;
        base.len() + self.shared.fresh.read().keys().filter(|&&k| base.get(k).is_none()).count()
    }

    /// How many payloads this open took out of the store because they
    /// differed from their checksum after a writing session that did not end
    /// ([`recheck`]): whoever keeps a record of what the store holds (a
    /// stamp) must not trust it then.
    pub fn damaged(&self) -> usize {
        self.shared.damaged
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Whether the manifest the store was opened for writing with is of a
    /// program that keeps stamps true ([`mark_stamped`]).
    pub fn stamped(&self) -> bool {
        self.shared.base.whole().is_ok_and(Table::is_stamped)
    }

    /// Reads and verifies the stored bytes of `key` into `out`. A miss is
    /// `Ok(None)`; a failed read or checksum is `cache-entry-corrupt`. A store
    /// opened for play reads the checksum from the manifest file first.
    pub fn read_stored(&self, key: Key, out: &mut Vec<u8>) -> Result<Option<Place>, Refusal> {
        let fresh = self.fresh(key);
        let Some(e) = fresh.map(Place::from).or_else(|| self.shared.base.get(key)) else { return Ok(None) };
        let sum = match fresh {
            Some(fresh) => Some(fresh.checksum),
            None => self.shared.base.checksum(key)?,
        };
        let file = self.data.as_ref().ok_or(CACHE_IO)?;
        out.clear();
        enginehook_telemetry::zeroed!(STORE_READ, e.stored_len, out.resize(e.stored_len as usize, 0));
        if read_exact_at(file, out, e.offset).is_err() || sum != Some(checksum(out)) {
            out.clear();
            return Err(CACHE_ENTRY_CORRUPT);
        }
        Ok(Some(e))
    }

    /// Queues a payload, waiting for room. Only for the prewarm's workers.
    pub fn put_wait(&self, key: Key, kind: u8, raw_len: u32, stored: Vec<u8>) -> Result<(), Refusal> {
        self.put(Put { key, kind, raw_len, stored, replace: false })
    }

    /// Queues a payload that supersedes the entry of `key` in the manifest
    /// the store was opened with (a converter whose rule for that key
    /// changed): the new entry answers `get` from now on and is the only one
    /// the next manifest lists. The old payload's bytes stay in the data file,
    /// unreferenced (counted as dead bytes in the manifest) until a later
    /// payload takes them ([`reuse`]) or the compaction after the conversion
    /// reclaims them ([`compact`]). A key already written in this run is not
    /// written again.
    /// Only for the prewarm's workers.
    pub fn put_replace_wait(&self, key: Key, kind: u8, raw_len: u32, stored: Vec<u8>) -> Result<(), Refusal> {
        self.put(Put { key, kind, raw_len, stored, replace: true })
    }

    /// Queues the removal of `key`'s entry in the manifest the store was
    /// opened with (a converter that no longer stores that key): the next
    /// manifest does not list it, and its payload is dead bytes as a
    /// superseded one's is ([`Self::put_replace_wait`]). [`Self::get`] answers
    /// the loaded entry until the store is opened again, though its bytes may
    /// be another payload's by then. Without an entry nothing happens.
    /// Only for the prewarm's workers.
    pub fn drop_wait(&self, key: Key) -> Result<(), Refusal> {
        if let Some(r) = *self.shared.failed.lock() {
            return Err(r);
        }
        self.tx.as_ref().ok_or(CACHE_WRITER_STOPPED)?.send(Msg::Drop(key)).map_err(|_| CACHE_WRITER_STOPPED)
    }

    /// The refusal the writer stopped at, if it did: nothing more is stored.
    pub fn failed(&self) -> Option<Refusal> {
        *self.shared.failed.lock()
    }

    fn put(&self, put: Put) -> Result<(), Refusal> {
        if let Some(r) = *self.shared.failed.lock() {
            return Err(r);
        }
        if put.stored.len() > u32::MAX as usize {
            return Err(CACHE_KEY_RANGE);
        }
        let tx = self.tx.as_ref().ok_or(CACHE_WRITER_STOPPED)?;
        tx.send(Msg::Put(put)).map_err(|_| CACHE_WRITER_STOPPED)
    }

    /// Writes everything queued, syncs the data file and writes the final
    /// manifest (removing the checkpoint).
    pub fn finish(&self) -> Result<(), Refusal> {
        let tx = self.tx.as_ref().ok_or(CACHE_WRITER_STOPPED)?;
        let (ack, wait) = mpsc::sync_channel(1);
        tx.send(Msg::Finish(ack)).map_err(|_| CACHE_WRITER_STOPPED)?;
        wait.recv().map_err(|_| CACHE_WRITER_STOPPED)??;
        match *self.shared.failed.lock() {
            Some(r) => Err(r),
            None => Ok(()),
        }
    }
}

impl Drop for AssetStore {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Msg::Stop);
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

struct Writer {
    shared: Arc<Shared>,
    file: Arc<File>,
    dir: PathBuf,
    /// The data file's generation, recorded in every manifest written.
    generation: u64,
    pace: Pace,
    /// The data length the final manifest in the folder names, if one is there.
    final_len: Option<u64>,
    /// Where the next chunk lands, and the length of the data file.
    spot: Spot,
    buf: Vec<u8>,
    /// Entries in `buf`, visible once it is written.
    staged: Vec<(Key, Entry)>,
    staged_keys: HashSet<Key>,
    /// Keys of the loaded manifest that the next one leaves out.
    gone: HashSet<Key>,
    since_checkpoint: u64,
    last_checkpoint: Instant,
    /// Entries written since the last manifest of any kind.
    dirty: bool,
    /// A checkpoint was written in this run.
    checkpointed: bool,
    /// The mark of a writing session is on the disk ([`recheck`]).
    marked: bool,
    /// The check took payloads out that the manifests on the disk still
    /// name: the mark stays until a final manifest replaces them.
    owing: bool,
    /// The last checkpoint of the loop failed: it is logged once.
    checkpoint_failing: bool,
}

/// One sync of written data. It can take minutes on a slow disk and gives no
/// sign meanwhile: the watchdog counts it as disk work in flight.
fn synced(sync: impl FnOnce() -> std::io::Result<()>) -> Result<(), Refusal> {
    let _disk = DiskWork::enter();
    sync().map_err(|e| room::refusal(&e))
}

impl Writer {
    fn latch(&self, r: Refusal) {
        *self.shared.failed.lock() = Some(r);
    }

    /// A step a crash may come before; a test ends the writer at one.
    fn step(&mut self) -> Result<(), Refusal> {
        #[cfg(test)]
        if let Some(left) = &mut self.pace.steps {
            *left = left.checked_sub(1).ok_or(CACHE_IO)?;
        }
        Ok(())
    }

    fn add(&mut self, p: Put) {
        let in_base = !p.replace && !self.gone.contains(&p.key) && self.shared.base.get(p.key).is_some();
        let known = in_base || self.staged_keys.contains(&p.key) || self.shared.fresh.read().contains_key(&p.key);
        if known {
            return;
        }
        if self.shared.failed.lock().is_some() {
            return;
        }
        let len = p.stored.len() as u64;
        if self.spot.moves_on(self.buf.len() as u64, len) {
            self.write_out();
            if !self.buf.is_empty() {
                // The write failed; its refusal is latched.
                return;
            }
            self.spot.move_on(len);
        }
        if self.buf.is_empty()
            && self.spot.grows()
            && let Err(r) = self.find_room(len)
        {
            return self.latch(r);
        }
        let entry = Entry {
            pack: 0,
            offset: self.spot.at + self.buf.len() as u64,
            stored_len: p.stored.len() as u32,
            raw_len: p.raw_len,
            kind: p.kind,
            checksum: checksum(&p.stored),
        };
        self.buf.extend_from_slice(&p.stored);
        self.staged.push((p.key, entry));
        self.staged_keys.insert(p.key);
        count!(STORE_WRITE);
        count!(STORE_WRITE_BYTES, p.stored.len());
        if self.buf.len() >= self.pace.chunk || self.staged.len() >= MAX_STAGED_ENTRIES {
            self.write_out();
        }
    }

    /// One write of the chunk; then its entries become visible.
    fn write_out(&mut self) {
        if self.buf.is_empty() {
            return;
        }
        if !self.marked {
            if let Err(e) = recheck::mark(&self.dir) {
                return self.latch(room::refusal(&e));
            }
            self.marked = true;
        }
        if let Err(r) = self.step() {
            #[cfg(test)]
            let _ = write_some(&self.file, &vec![0xEE; self.buf.len()], self.spot.at);
            return self.latch(r);
        }
        let mut done = 0;
        while done < self.buf.len() {
            let disk = DiskWork::enter();
            let wrote = write_some(&self.file, &self.buf[done..], self.spot.at + done as u64);
            drop(disk);
            match wrote {
                Ok(0) => return self.latch(CACHE_IO),
                Ok(n) => done += n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return self.latch(room::refusal(&e)),
            }
        }
        self.spot.wrote(self.buf.len() as u64);
        self.since_checkpoint += self.buf.len() as u64;
        self.buf.clear();
        let mut fresh = self.shared.fresh.write();
        fresh.extend(self.staged.drain(..));
        drop(fresh);
        self.staged_keys.clear();
        self.dirty = true;
    }

    /// Writes the chunk, syncs the data, then replaces the final manifest or
    /// the checkpoint atomically by a manifest of everything written. After a
    /// checkpoint the dead bytes it does not name may be written again.
    fn manifest(&mut self, final_: bool) -> Result<(), Refusal> {
        self.write_out();
        if let Some(r) = *self.shared.failed.lock() {
            return Err(r);
        }
        synced(|| self.file.sync_data())?;
        let mut all: Vec<(Key, Entry)> = self.shared.fresh.read().iter().map(|(k, e)| (*k, *e)).collect();
        let mut image = Table::encode_without(self.shared.base.whole()?, &self.gone, &mut all, self.spot.end, final_, self.generation);
        mark_stamped(&mut image);
        self.step()?;
        if final_ {
            write_final(&self.dir, &image)?;
        } else {
            let path = self.dir.join(CHECKPOINT);
            enginehook_contract::durable::replace_landed(&path.with_extension("tmp"), &path, &[&image]).map_err(|e| room::refusal(&e))?;
        }
        self.step()?;
        note(Signal::Convert);
        self.dirty = false;
        self.since_checkpoint = 0;
        self.last_checkpoint = Instant::now();
        if final_ {
            self.final_len = Some(self.spot.end);
            self.spot.append_only();
            let _ = fs::remove_file(self.dir.join(CHECKPOINT));
            // Everything written is synced and named: the session is whole.
            recheck::unmark(&self.dir)?;
            (self.marked, self.owing) = (false, false);
        } else {
            count!(STORE_CHECKPOINT);
            self.checkpointed = true;
            self.free_dead(&image);
        }
        Ok(())
    }

    /// Gives the writer the dead ranges of the checkpoint `image`, just made
    /// durable, once it is the only manifest of the folder. The final one goes
    /// only while the checkpoint names a longer file: should its removal be
    /// lost with the power, the next open still takes the checkpoint.
    fn free_dead(&mut self, image: &[u8]) {
        let dead = Header::parse(image).and_then(|h| h.dead).unwrap_or(0);
        let worth = if self.final_len.is_some() { self.pace.worth } else { self.pace.range };
        if dead < worth {
            return;
        }
        if let Some(len) = self.final_len {
            if self.spot.end <= len {
                return;
            }
            let mut gone = |name: &str| {
                self.step().is_ok()
                    && match fs::remove_file(self.dir.join(name)) {
                        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
                        Ok(()) => true,
                    }
            };
            if !gone(MANIFEST_COPY) || !gone(MANIFEST) {
                return;
            }
            self.final_len = None;
        }
        self.spot.set_ranges(crate::table::places(image).collect(), self.pace.range);
    }

    fn run(mut self, rx: Receiver<Msg>, checkpoint_every: Duration) {
        loop {
            let wait = if self.staged.is_empty() { Duration::from_secs(1) } else { PUBLISH_DELAY };
            match rx.recv_timeout(wait) {
                Ok(Msg::Put(p)) => self.add(p),
                Ok(Msg::Drop(key)) => {
                    self.gone.insert(key);
                }
                Ok(Msg::Finish(ack)) => {
                    let _ = ack.send(self.manifest(true));
                }
                Err(RecvTimeoutError::Timeout) => self.write_out(),
                Ok(Msg::Stop) | Err(RecvTimeoutError::Disconnected) => {
                    let kept = if self.dirty || !self.buf.is_empty() { self.manifest(false) } else { Ok(()) };
                    let failed = *self.shared.failed.lock();
                    let in_order = match failed {
                        // Closed in order: what was written is synced and named.
                        None => kept.is_ok(),
                        // A full disk tore nothing. What was written is synced
                        // here; the manifests name none of what came after
                        // them, and the next open cuts or takes it again.
                        Some(r) => r == CACHE_DISK_FULL && synced(|| self.file.sync_data()).is_ok(),
                    };
                    if in_order && !self.owing {
                        let _ = recheck::unmark(&self.dir);
                    }
                    return;
                }
            }
            // A continuous stream of tiny entries may never idle or reach a
            // full chunk before the deadline. The manifest drains them first.
            let pending = self.dirty || !self.buf.is_empty();
            if pending && (self.since_checkpoint >= self.pace.checkpoint || self.last_checkpoint.elapsed() >= checkpoint_every) {
                #[cfg(test)]
                self.shared.checkpoints_tried.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                match self.manifest(false) {
                    Ok(()) => self.checkpoint_failing = false,
                    // A full disk ends the conversion.
                    Err(full) if full == CACHE_DISK_FULL => self.latch(CACHE_DISK_FULL),
                    // Another failure may pass. The next try comes after the
                    // next interval, not at every payload: each one syncs the
                    // data file and builds the manifest of the whole store.
                    Err(refusal) => {
                        self.since_checkpoint = 0;
                        self.last_checkpoint = Instant::now();
                        if !self.checkpoint_failing {
                            self.checkpoint_failing = true;
                            tracing::warn!(refusal = refusal.name(), dir = %self.dir.display(), "cache: a store checkpoint was not written; it is tried again at the next interval");
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
#[path = "store/tests.rs"]
mod tests;
