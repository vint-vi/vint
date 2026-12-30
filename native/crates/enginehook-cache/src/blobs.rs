//! Bytes by what they are: each blob is stored once under the hash of its
//! bytes, whoever asks for it. The sets ([`crate::sets`]) name them.
//!
//! The files are those of every [`Cache`]: packs that are only appended to, an
//! index with its journal, one writer thread, a checksum read back with each
//! blob. The kind never changes its identity, so no translator has a folder of
//! its own.
//!
//! In its pack each blob follows its name and length, so the packs alone say
//! what they hold. A damaged index or manifest is made again from them
//! ([`rebuild`]), and what they hold is not translated a second time.
//!
//! What no set names any more goes by [`collect`], which only the player's
//! button calls.

use std::collections::HashSet;
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;
use std::time::Instant;

use enginehook_contract::refusal::Refusal;

use crate::generation::KindLock;
use crate::index::{Entry, Index};
use crate::manifest::{self, Identity};
use crate::merge;
use crate::pack::{MAX_PACKS, pack_path};
use crate::refusals::{CACHE_ENTRY_CORRUPT, CACHE_INDEX_CORRUPT, CACHE_IO, CACHE_KEY_RANGE};
use crate::{Cache, Config, Key, WriterConfig, current_dir};

/// The folder of the blobs under the store's.
pub const FOLDER: &str = "blobs";
const KIND: u8 = 1;

/// Two different blobs under one name.
pub const BLOB_COLLISION: Refusal = Refusal::new("pipeline-blob-collision");

/// The name of a blob: 128 bits of its bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct BlobId(pub u128);

impl BlobId {
    pub fn of(bytes: &[u8]) -> Self {
        Self(xxhash_rust::xxh3::xxh3_128(bytes))
    }

    fn key(self) -> Key {
        Key::from_content(self.0.to_le_bytes())
    }

    fn from_key(key: Key) -> Self {
        let (a, b) = key.words();
        Self(u128::from(a) | u128::from(b) << 64)
    }
}

fn identity() -> Identity {
    Identity { image_hash: "content-keyed".into(), producer: "enginehook-cache/blobs".into(), producer_version: "1".into() }
}

/// What stands before each blob in its pack: a tag, its length, its name.
const FRAME: usize = 24;
const TAG: [u8; 4] = *b"EHBL";

fn framed(id: BlobId, len: u32, bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(FRAME + bytes.len());
    out.extend_from_slice(&TAG);
    out.extend_from_slice(&len.to_le_bytes());
    out.extend_from_slice(&id.0.to_le_bytes());
    out.extend_from_slice(bytes);
    out
}

/// The blob whose frame `bytes` starts with, and its length.
fn frame_of(bytes: &[u8]) -> Option<(BlobId, u32)> {
    let (tag, rest) = bytes.split_first_chunk::<4>()?;
    let (len, rest) = rest.split_first_chunk::<4>()?;
    let id = rest.first_chunk::<16>()?;
    (*tag == TAG).then(|| (BlobId(u128::from_le_bytes(*id)), u32::from_le_bytes(*len)))
}

/// Calls `found` with the place of every whole blob of a pack that is `end`
/// bytes long. What is damaged, or was never written, is passed over.
fn walk(pack: &mut (impl Read + Seek), end: u64, mut found: impl FnMut(u64, BlobId, &[u8])) -> io::Result<()> {
    const WINDOW: u64 = 1 << 20;
    let mut buf = Vec::new();
    let mut read = |at: u64, len: u64, buf: &mut Vec<u8>| {
        pack.seek(SeekFrom::Start(at))?;
        buf.resize(len as usize, 0);
        pack.read_exact(buf)
    };
    let mut at = 0;
    while end - at > FRAME as u64 {
        read(at, FRAME as u64, &mut buf)?;
        if let Some((id, len)) = frame_of(&buf)
            && u64::from(len) <= end - at - FRAME as u64
        {
            let stored = FRAME as u64 + u64::from(len);
            read(at, stored, &mut buf)?;
            if BlobId::of(&buf[FRAME..]) == id {
                found(at, id, &buf);
                at += stored;
                continue;
            }
        }
        // The next tag, from the byte after this one.
        at += 1;
        while end - at > FRAME as u64 {
            let len = WINDOW.min(end - at);
            read(at, len, &mut buf)?;
            match buf.windows(TAG.len()).position(|four| four == TAG) {
                Some(ahead) => {
                    at += ahead as u64;
                    break;
                }
                // The last three bytes may begin one.
                None => at += len - (TAG.len() as u64 - 1),
            }
        }
    }
    Ok(())
}

/// Makes the index of the blobs in `dir` again from its packs, each blob
/// proven by its name. Reads the packs whole.
fn rebuild(dir: &Path) -> Result<(), Refusal> {
    let begun = Instant::now();
    let mut entries = Vec::new();
    for pack in (0..MAX_PACKS).map(|pack| pack as u16) {
        let mut file = match File::open(pack_path(&dir.join("packs"), pack)) {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::NotFound => break,
            Err(_) => return Err(CACHE_IO),
        };
        let end = file.metadata().map_err(|_| CACHE_IO)?.len();
        walk(&mut file, end, |offset, id, stored| {
            let raw_len = (stored.len() - FRAME) as u32;
            let entry = Entry { pack, offset, stored_len: stored.len() as u32, raw_len, kind: KIND, checksum: crate::checksum(stored) };
            entries.push((id.key(), entry));
        })
        .map_err(|_| CACHE_IO)?;
    }
    let blobs = entries.len();
    Index::from_entries(entries.into_iter()).write(&dir.join("index.bin"))?;
    tracing::warn!(reason = "pipeline-store-rebuilt", blobs, ms = begun.elapsed().as_millis() as u64, "the index of the stored shaders was made again from their files");
    Ok(())
}

/// Puts right what would make the open start from nothing: a manifest nobody
/// can read (the identity is always the same), a damaged index.
fn repair(root: &Path) -> Result<(), Refusal> {
    let dir = root.join(FOLDER);
    if !dir.is_dir() {
        return Ok(());
    }
    let _lock = lock(root)?;
    merge::recover(&dir)?;
    if !dir.join("packs").is_dir() {
        return Ok(());
    }
    if !matches!(manifest::read_identity(&dir), Ok(Some(_))) {
        manifest::write_identity(&dir, &identity())?;
    }
    match Index::load(&dir.join("index.bin")) {
        Err(refusal) if refusal == CACHE_INDEX_CORRUPT => rebuild(&dir),
        index => index.map(|_| ()),
    }
}

/// The blob store of one folder.
pub struct Blobs(Cache);

impl Blobs {
    /// Opens the blobs under `root`; `cache-in-use` while another process has
    /// them.
    pub fn open(root: &Path) -> Result<Self, Refusal> {
        repair(root)?;
        // The set's writer flushes when a batch is worth it.
        let writer = WriterConfig { queue_bound: 1024, flush_count: usize::MAX, ..WriterConfig::default() };
        Ok(Self(Cache::open(root, FOLDER, &identity(), Config { writer, ..Config::default() })?))
    }

    /// Closes the blobs and opens them with an index made from the packs: for
    /// an owner that misses blobs the index does not name (its journal was lost).
    pub(crate) fn rebuilt(self, root: &Path) -> Result<Self, Refusal> {
        let dir = self.0.dir().to_owned();
        drop(self);
        {
            let _lock = lock(root)?;
            rebuild(&dir)?;
        }
        Self::open(root)
    }

    /// Whether `id` is stored with `len` bytes, by the index alone.
    pub fn has(&self, id: BlobId, len: u32) -> bool {
        self.0.peek(id.key()).is_some_and(|entry| entry.raw_len == len)
    }

    /// Queues `bytes`, waiting for room, unless they are stored. For a
    /// background thread.
    pub fn put(&self, id: BlobId, bytes: &[u8]) -> Result<(), Refusal> {
        let len = u32::try_from(bytes.len()).map_err(|_| CACHE_KEY_RANGE)?;
        match self.0.peek(id.key()) {
            Some(entry) if entry.raw_len == len => Ok(()),
            Some(_) => Err(BLOB_COLLISION),
            None => self.0.put_wait(id.key(), KIND, len, framed(id, len, bytes)),
        }
    }

    /// Reads `id` into `out`: `None` when it is not stored, or its bytes are
    /// not what was stored (`cache/corrupt`; it is not stored any more then).
    pub fn read(&self, id: BlobId, out: &mut Vec<u8>) -> Result<Option<()>, Refusal> {
        match self.0.read_stored(id.key(), out) {
            Ok(Some(_)) if out.len() >= FRAME => {
                out.drain(..FRAME);
                Ok(Some(()))
            }
            Ok(_) => Ok(None),
            Err(refusal) if refusal == CACHE_ENTRY_CORRUPT => Ok(None),
            Err(refusal) => Err(refusal),
        }
    }

    /// Back once everything queued is on the disk.
    pub fn flush(&self) -> Result<(), Refusal> {
        self.0.flush()
    }

    pub fn flush_until(&self, deadline: Instant) -> Result<(), Refusal> {
        self.0.flush_until(deadline)
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// What the blobs take on the disk.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Weight {
    /// Bytes of the blobs in the asked set.
    pub live: u64,
    /// Bytes of the others.
    pub dead: u64,
}

/// VINT, 2026-12-30. Confirm every referenced shader has an index row and
/// the corresponding bytes still fit in its pack. No writer or recovery.
pub fn covers(root: &Path, rows: impl Iterator<Item = (BlobId, u32)>) -> Result<bool, Refusal> {
    let Some(dir) = current_dir(root, FOLDER, &identity())? else { return Ok(false) };
    let index = Index::load(&dir.join("index.bin"))?;
    let packs = dir.join("packs");
    let mut lengths = std::collections::HashMap::new();
    for (id, len) in rows {
        let Some(entry) = index.get(id.key()) else { return Ok(false) };
        let limit = lengths.entry(entry.pack).or_insert_with(|| {
            std::fs::metadata(pack_path(&packs, entry.pack)).ok().filter(|m| m.is_file()).map_or(0, |m| m.len())
        });
        if entry.raw_len != len || entry.offset.saturating_add(u64::from(entry.stored_len)) > *limit {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Weighs the blobs under `root` against `live`. Changes nothing.
pub fn weigh(root: &Path, live: &HashSet<BlobId>) -> Result<Weight, Refusal> {
    let mut weight = Weight::default();
    let Some(dir) = current_dir(root, FOLDER, &identity())? else { return Ok(weight) };
    for (key, entry) in Index::load(&dir.join("index.bin"))?.loaded() {
        let side = if live.contains(&BlobId::from_key(key)) { &mut weight.live } else { &mut weight.dead };
        *side += u64::from(entry.stored_len);
    }
    Ok(weight)
}

/// Gives back the room of the blobs not in `live`, and answers how many bytes
/// the packs lost. A pack is written anew without them when they are more than
/// a third of it; a cut leaves the old packs or the new ones ([`merge`]).
/// `cache-in-use` while a process has the blobs open.
pub fn collect(root: &Path, live: &HashSet<BlobId>) -> Result<u64, Refusal> {
    collect_locked(&lock(root)?, root, live)
}

/// Keeps every process from the blobs under `root`, and the sets with them,
/// while it lives (`cache-in-use`).
pub(crate) fn lock(root: &Path) -> Result<KindLock<'_>, Refusal> {
    KindLock::take(root, FOLDER)
}

pub(crate) fn collect_locked(_lock: &KindLock<'_>, root: &Path, live: &HashSet<BlobId>) -> Result<u64, Refusal> {
    let Some(dir) = current_dir(root, FOLDER, &identity())? else { return Ok(0) };
    merge::recover(&dir)?;
    let index = Index::load(&dir.join("index.bin"))?;
    let before = packs(&dir)?;
    merge::drop_dead(&dir, &index, &|key| live.contains(&BlobId::from_key(key)))?;
    Ok(before.saturating_sub(packs(&dir)?))
}

fn packs(dir: &Path) -> Result<u64, Refusal> {
    let mut bytes = 0;
    for entry in std::fs::read_dir(dir.join("packs")).map_err(|_| CACHE_IO)? {
        bytes += entry.and_then(|entry| entry.metadata()).map_err(|_| CACHE_IO)?.len();
    }
    Ok(bytes)
}

#[cfg(test)]
#[path = "blobs/tests.rs"]
mod tests;
