//! Persistent pack store for converted assets and translated shaders, plus
//! sealed single-file blobs (a driver pipeline library).
//!
//! Pure host code: no engine, no D3D12, no title addresses. The frame path
//! does O(1) lookups ([`Cache::get`]) and positional reads; every write goes
//! through one background writer.

#![deny(clippy::undocumented_unsafe_blocks)]

pub mod blobs;
mod checksum;
mod codec;
mod generation;
#[cfg(windows)]
#[allow(non_snake_case)]
mod gdeflate;
mod index;
mod journal;
mod key;
pub mod log_file;
mod manifest;
mod merge;
mod pack;
pub mod pipeline_logs;
pub mod records;
mod refusals;
mod sealed;
pub mod set_store;
pub mod sets;
mod store;
mod table;
mod writer;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use enginehook_contract::refusal::Refusal;
use enginehook_telemetry::{count, counters};

pub use checksum::checksum;
pub use codec::{Codec, decode};
#[cfg(windows)]
pub use gdeflate::{GDEFLATE_CODEC_ID, GDeflate, Level};
pub use generation::{Evicted, Held, KindLock, current_dir, kind_dir, measure, measure_all, remove_all, remove_old};
pub use index::{Entry, Index, Place};
pub use key::Key;
pub use manifest::{Adopted, Identity, adopt_kind, prepare_kind, prepare_root};
pub use merge::{COUNTERS as MERGE_COUNTERS, MergeConfig};
pub use pack::{DEFAULT_ROLL_SIZE, Packs};
pub use refusals::*;
pub use store::{COUNTERS as STORE_COUNTERS, AssetStore, Compacted, Compaction, Dead, Migrate, Opening, Recheck, free_space};
// VINT, 2026-12-30. Expose read-only inspection for the launcher.
pub use sealed::{COUNTERS as SEALED_COUNTERS, Sealed, inspect_sealed, read_sealed, sealed_tag, write_sealed};
pub use writer::{COUNTERS as WRITER_COUNTERS, WriterConfig};

use writer::{Put, Writer};

counters! {
    pub CACHE_HIT = "cache/hit";
    pub CACHE_MISS = "cache/miss";
    pub CACHE_READ_BYTES = "cache/read-bytes";
    pub CACHE_CORRUPT = "cache/corrupt";
}

#[derive(Clone, Copy, Debug)]
pub struct Config {
    pub roll_size: u64,
    pub writer: WriterConfig,
    /// When small sealed packs are merged at open.
    pub merge: MergeConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self { roll_size: DEFAULT_ROLL_SIZE, writer: WriterConfig::default(), merge: MergeConfig::default() }
    }
}

/// One cache kind (`assets`, `shaders`) under the root the caller supplies.
pub struct Cache {
    dir: PathBuf,
    index: Arc<Index>,
    packs: Arc<Packs>,
    writer: Writer,
    /// `<root>/<kind>.lock`, held exclusively while the cache is open; last,
    /// so it is released after the writer's final flush.
    _lock: std::fs::File,
}

/// Takes `<root>/<kind>.lock` with no sharing: a second process (or a second
/// open in this one) on the same kind is `cache-in-use`, never two writers
/// on one index and pack set.
pub(crate) fn lock_kind(root: &Path, kind: &str) -> Result<std::fs::File, Refusal> {
    std::fs::create_dir_all(root).map_err(|_| CACHE_IO)?;
    let mut options = std::fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(windows)]
    std::os::windows::fs::OpenOptionsExt::share_mode(&mut options, 0);
    match options.open(root.join(format!("{kind}.lock"))) {
        Ok(file) => Ok(file),
        // ERROR_SHARING_VIOLATION: another open holds the lock.
        #[cfg(windows)]
        Err(error) if error.raw_os_error() == Some(32) => Err(CACHE_IN_USE),
        Err(_) => Err(CACHE_IO),
    }
}

/// Registers the bounded `flush` of a store for the end of the process.
pub(crate) fn flush_at_stop(name: &'static str, flush: impl Fn(std::time::Instant) -> Result<(), Refusal> + Send + Sync + 'static) {
    use enginehook_contract::sink::{Flushed, add_store_flush};
    add_store_flush(name, move |deadline| match flush(deadline) {
        Ok(()) => Flushed::Done,
        Err(r) if r == CACHE_FLUSH_ON_WRITER => Flushed::Skipped,
        Err(_) => Flushed::Failed,
    });
}

impl Cache {
    /// Opens the folder of `kind` for `identity` ([`kind_dir`]; those of other
    /// identities are neither read nor changed): takes the kind's lock (held:
    /// `cache-in-use`), creates the folder on first use, finishes
    /// or undoes an interrupted pack merge, loads `index.bin` in one read and replays its journal,
    /// merges small sealed packs when that pays off ([`MergeConfig`]), opens
    /// the packs and starts the writer. A damaged index rebuilds this
    /// identity's folder from empty.
    pub fn open(root: &Path, kind: &str, identity: &Identity, cfg: Config) -> Result<Self, Refusal> {
        let lock = lock_kind(root, kind)?;
        let mut dir = prepare_kind(root, kind, identity)?;
        merge::recover(&dir)?;
        let index = match Index::load(&dir.join("index.bin")) {
            Ok(i) => i,
            Err(r) if r == CACHE_INDEX_CORRUPT => {
                dir = manifest::reset_kind(root, kind, identity)?;
                Index::empty()
            }
            Err(r) => return Err(r),
        };
        // Before any pack is opened: the merge renames the pack folder.
        let index = match merge::run(&dir, &index, &cfg.merge, None)? {
            Some(merged) => merged,
            None => index,
        };
        let index = Arc::new(index);
        let packs = Arc::new(Packs::open(&dir.join("packs"), cfg.roll_size)?);
        #[cfg(not(test))]
        let writer = Writer::spawn(index.clone(), packs.clone(), dir.join("index.bin"), cfg.writer);
        #[cfg(test)]
        let writer = Writer::spawn(index.clone(), packs.clone(), dir.join("index.bin"), cfg.writer, None);
        Ok(Self { dir, index, packs, writer, _lock: lock })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// O(1) lookup, no I/O.
    #[inline]
    pub fn get(&self, key: Key) -> Option<Entry> {
        let e = self.index.get(key);
        if e.is_some() {
            count!(CACHE_HIT);
        } else {
            count!(CACHE_MISS);
        }
        e
    }

    /// What the index says of `key`, without counting a hit or a miss.
    pub fn peek(&self, key: Key) -> Option<Entry> {
        self.index.get(key)
    }

    /// Whether `key` is stored, without reading it or counting a hit/miss.
    /// For background fills that skip what is already there.
    #[inline]
    pub fn contains(&self, key: Key) -> bool {
        self.index.get(key).is_some()
    }

    /// Reads the stored bytes of `key` into `out` (replacing its contents) and
    /// verifies the checksum. A miss is `Ok(None)` (the fill path converts). A
    /// failed read or checksum removes the entry and refuses with
    /// `cache-entry-corrupt`; the bytes are never served.
    pub fn read_stored(&self, key: Key, out: &mut Vec<u8>) -> Result<Option<Entry>, Refusal> {
        let Some(e) = self.get(key) else { return Ok(None) };
        let read = self.packs.read_into(e.pack, e.offset, e.stored_len as usize, out);
        let ok = read.is_ok() && checksum::checksum(out) == e.checksum;
        if !ok {
            out.clear();
            // Only the entry read: one the writer stored since stays.
            self.index.remove_if(key, &e);
            count!(CACHE_CORRUPT);
            return Err(CACHE_ENTRY_CORRUPT);
        }
        count!(CACHE_READ_BYTES, e.stored_len);
        Ok(Some(e))
    }

    /// Queues an entry for the background writer. Never blocks; a full queue
    /// is `cache-writer-backlog` and the caller still owns its data.
    pub fn put(&self, key: Key, kind: u8, raw_len: u32, stored: Vec<u8>) -> Result<(), Refusal> {
        self.writer.put(Put { key, kind, raw_len, stored })
    }

    /// Queues an entry, waiting for room when the queue is full. Only for a
    /// background producer (a precompile worker); the frame path uses [`put`](Self::put).
    pub fn put_wait(&self, key: Key, kind: u8, raw_len: u32, stored: Vec<u8>) -> Result<(), Refusal> {
        self.writer.put_wait(Put { key, kind, raw_len, stored })
    }

    /// Waits until everything queued is in a pack and durable in the index (`index.bin` + journal).
    pub fn flush(&self) -> Result<(), Refusal> {
        self.writer.flush()
    }

    /// [`flush`](Self::flush) that returns by `deadline` and never waits on
    /// the writer thread itself (`cache-flush-on-writer`); past the deadline
    /// it is `cache-flush-timeout`.
    pub fn flush_until(&self, deadline: std::time::Instant) -> Result<(), Refusal> {
        self.writer.flush_until(deadline)
    }

    /// Registers this cache's bounded flush for a `STRICT STOP` and the end
    /// of the title (`enginehook_contract::sink::flush_stores`): a cache kept
    /// in a static is never dropped, so nothing else writes the entries
    /// appended since the last index write. Call once, when the cache opens.
    pub fn flush_at_stop(&'static self, name: &'static str) {
        flush_at_stop(name, |deadline| self.flush_until(deadline));
    }

    /// How many times the writer made a batch of entries durable in the
    /// index journal (or rewrote `index.bin` when a flush had to compact).
    pub fn index_writes(&self) -> u64 {
        self.writer.index_writes()
    }

    /// Bytes the writer has written to the index files (journal appends and
    /// `index.bin` compactions) since this cache opened.
    pub fn index_bytes_written(&self) -> u64 {
        self.writer.index_bytes()
    }

    pub fn pack_count(&self) -> usize {
        self.packs.pack_count()
    }

    /// Whether `pack` is sealed (written by an earlier process only, held
    /// read-only): a pack DirectStorage may open and read.
    pub fn sealed(&self, pack: u16) -> bool {
        self.packs.sealed(pack)
    }

    /// The file of `pack`.
    pub fn pack_path(&self, pack: u16) -> PathBuf {
        self.packs.path(pack)
    }

    pub fn len(&self) -> usize {
        self.index.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

#[cfg(test)]
mod tests;
/// The build scripts' source strip, compiled here for its tests only.
#[cfg(test)]
#[path = "../build_strip.rs"]
mod build_strip;
#[cfg(test)]
mod build_strip_tests;
