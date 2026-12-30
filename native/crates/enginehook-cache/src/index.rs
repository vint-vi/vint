//! The in-RAM index: `Key -> Entry`, O(1), plus `index.bin`.
//!
//! The set loaded from `index.bin` is an immutable SwissTable read without
//! locks. Entries added on first use (and removals of bad entries) live in a
//! second small table behind a read-mostly lock; it is consulted only when the
//! immutable table misses or when an overriding change exists.

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::refusal::Refusal;
use hashbrown::HashMap;
use parking_lot::RwLock;

use crate::key::Key;
use crate::refusals::{CACHE_INDEX_CORRUPT, CACHE_IO};

type Hasher = foldhash::fast::FixedState;
type Map<V> = HashMap<Key, V, Hasher>;

pub const MAGIC: [u8; 8] = *b"EHCINDEX";
pub const LAYOUT_VERSION: u32 = 1;
pub const HEADER_LEN: usize = 24;
pub const RECORD_LEN: usize = 48;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Entry {
    pub pack: u16,
    pub offset: u64,
    pub stored_len: u32,
    pub raw_len: u32,
    pub kind: u8,
    pub checksum: u64,
}

/// Where a payload lies in a store's one data file.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Place {
    pub offset: u64,
    pub stored_len: u32,
    pub raw_len: u32,
    pub kind: u8,
}

impl From<Entry> for Place {
    fn from(e: Entry) -> Self {
        Self { offset: e.offset, stored_len: e.stored_len, raw_len: e.raw_len, kind: e.kind }
    }
}

pub struct Index {
    warm: Map<Entry>,
    fresh: RwLock<Map<Option<Entry>>>,
    /// Number of `fresh` keys that also exist in `warm`; zero lets a warm hit
    /// return without touching the lock.
    overrides: AtomicUsize,
}

impl Index {
    pub fn empty() -> Self {
        Self::from_warm(Map::with_hasher(Hasher::default()))
    }

    fn from_warm(warm: Map<Entry>) -> Self {
        Self {
            warm,
            fresh: RwLock::new(Map::with_hasher(Hasher::default())),
            overrides: AtomicUsize::new(0),
        }
    }

    /// An index holding exactly `entries` (the merge at open builds the
    /// renumbered one from the loaded one).
    pub(crate) fn from_entries(entries: impl Iterator<Item = (Key, Entry)>) -> Self {
        let mut warm = Map::with_hasher(Hasher::default());
        warm.extend(entries);
        Self::from_warm(warm)
    }

    /// Every loaded entry. Only meaningful before the first insert or
    /// removal (at open): later changes are not included.
    pub fn loaded(&self) -> impl Iterator<Item = (Key, Entry)> + '_ {
        self.warm.iter().map(|(k, e)| (*k, *e))
    }

    /// Loads `index.bin` with one read, then replays the valid records of its
    /// journal (`index.journal` beside it, see [`crate::journal`]). A missing
    /// file is an empty index; an old `index.bin` without a journal loads as
    /// it always did.
    pub fn load(path: &Path) -> Result<Self, Refusal> {
        let (mut warm, base) = match fs::read(path) {
            Ok(bytes) => (Self::parse(&bytes)?, u64_at(&bytes, 16)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Map::with_hasher(Hasher::default()), 0),
            Err(_) => return Err(CACHE_IO),
        };
        let journal = crate::journal::path_for(path);
        if let Ok(bytes) = fs::read(&journal) {
            crate::journal::scan(&bytes, base, |rec| {
                let (key, entry) = decode_record(rec);
                warm.insert(key, entry);
            });
        }
        Ok(Self::from_warm(warm))
    }

    /// The body checksum `index.bin` carries (0 when there is none): the id a
    /// journal names as its base.
    pub(crate) fn base_sum(path: &Path) -> Result<u64, Refusal> {
        use std::io::Read;
        let mut head = [0u8; HEADER_LEN];
        match fs::File::open(path) {
            Ok(mut f) => f.read_exact(&mut head).map_err(|_| CACHE_INDEX_CORRUPT)?,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(0),
            Err(_) => return Err(CACHE_IO),
        }
        Ok(u64_at(&head, 16))
    }

    fn parse(bytes: &[u8]) -> Result<Map<Entry>, Refusal> {
        if bytes.len() < HEADER_LEN || bytes[..8] != MAGIC {
            return Err(CACHE_INDEX_CORRUPT);
        }
        let version = u32_at(bytes, 8);
        let count = u32_at(bytes, 12) as usize;
        let sum = u64_at(bytes, 16);
        let body = &bytes[HEADER_LEN..];
        if version != LAYOUT_VERSION || body.len() != count * RECORD_LEN || crate::checksum::checksum(body) != sum {
            return Err(CACHE_INDEX_CORRUPT);
        }
        let mut warm = Map::with_capacity_and_hasher(count, Hasher::default());
        for rec in body.chunks_exact(RECORD_LEN) {
            let (key, entry) = decode_record(rec);
            warm.insert(key, entry);
        }
        Ok(warm)
    }

    /// The lookup the frame path uses: immutable table first, then the small one.
    #[inline]
    pub fn get(&self, key: Key) -> Option<Entry> {
        if let Some(e) = self.warm.get(&key)
            && self.overrides.load(Ordering::Acquire) == 0
        {
            return Some(*e);
        }
        match self.fresh.read().get(&key) {
            Some(slot) => *slot,
            None => self.warm.get(&key).copied(),
        }
    }

    /// Adds or replaces an entry (first use, or the rewrite after corruption).
    pub fn insert(&self, key: Key, entry: Entry) {
        let mut fresh = self.fresh.write();
        if fresh.insert(key, Some(entry)).is_none() && self.warm.contains_key(&key) {
            self.overrides.fetch_add(1, Ordering::Release);
        }
    }

    /// Removes an entry so lookups miss until the fill path rewrites it.
    pub fn remove(&self, key: Key) {
        let mut fresh = self.fresh.write();
        self.remove_locked(&mut fresh, key);
    }

    /// Removes `key` only while it still names `seen`: a reader that found a
    /// bad entry never drops the good one the writer stored after its read.
    /// Returns whether it removed.
    pub fn remove_if(&self, key: Key, seen: &Entry) -> bool {
        let mut fresh = self.fresh.write();
        let current = match fresh.get(&key) {
            Some(slot) => *slot,
            None => self.warm.get(&key).copied(),
        };
        if current.as_ref() != Some(seen) {
            return false;
        }
        self.remove_locked(&mut fresh, key);
        true
    }

    fn remove_locked(&self, fresh: &mut Map<Option<Entry>>, key: Key) {
        if self.warm.contains_key(&key) {
            if fresh.insert(key, None).is_none() {
                self.overrides.fetch_add(1, Ordering::Release);
            }
        } else {
            fresh.remove(&key);
        }
    }

    /// Live entries, counted without copying them: a `fresh` key adds one
    /// when it is a new entry and removes one when it hides a warm one.
    pub fn len(&self) -> usize {
        let fresh = self.fresh.read();
        let mut len = self.warm.len();
        for (key, slot) in fresh.iter() {
            match (self.warm.contains_key(key), slot.is_some()) {
                (false, true) => len += 1,
                (true, false) => len -= 1,
                _ => {}
            }
        }
        len
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// The whole `index.bin` image, encoded under the read lock straight
    /// into one buffer: header space first, records after, then the header.
    fn encode(&self) -> Vec<u8> {
        let fresh = self.fresh.read();
        let mut out = Vec::with_capacity(HEADER_LEN + (self.warm.len() + fresh.len()) * RECORD_LEN);
        out.resize(HEADER_LEN, 0);
        for (k, e) in self.warm.iter().filter(|(k, _)| !fresh.contains_key(*k)) {
            encode_record(*k, e, &mut out);
        }
        for (k, e) in fresh.iter().filter_map(|(k, e)| e.as_ref().map(|e| (k, e))) {
            encode_record(*k, e, &mut out);
        }
        drop(fresh);
        let count = ((out.len() - HEADER_LEN) / RECORD_LEN) as u32;
        let sum = crate::checksum::checksum(&out[HEADER_LEN..]);
        out[..8].copy_from_slice(&MAGIC);
        out[8..12].copy_from_slice(&LAYOUT_VERSION.to_le_bytes());
        out[12..16].copy_from_slice(&count.to_le_bytes());
        out[16..24].copy_from_slice(&sum.to_le_bytes());
        out
    }

    /// Writes every entry to `path` atomically and durably (temp file,
    /// synced, then renamed). Returns the body checksum written (the id a
    /// journal names as its base) and the bytes written.
    pub fn write(&self, path: &Path) -> Result<(u64, usize), Refusal> {
        let out = self.encode();
        let tmp = path.with_extension("bin.tmp");
        enginehook_contract::durable::replace(&tmp, path, &[&out]).map_err(|_| CACHE_IO)?;
        Ok((u64_at(&out, 16), out.len()))
    }
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap_or([0; 4]))
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap_or([0; 8]))
}

pub(crate) fn encode_record(key: Key, e: &Entry, out: &mut Vec<u8>) {
    let (a, b) = key.words();
    out.extend_from_slice(&a.to_le_bytes());
    out.extend_from_slice(&b.to_le_bytes());
    out.extend_from_slice(&e.offset.to_le_bytes());
    out.extend_from_slice(&e.checksum.to_le_bytes());
    out.extend_from_slice(&e.stored_len.to_le_bytes());
    out.extend_from_slice(&e.raw_len.to_le_bytes());
    out.extend_from_slice(&e.pack.to_le_bytes());
    out.push(e.kind);
    out.extend_from_slice(&[0; 5]);
}

pub(crate) fn decode_record(r: &[u8]) -> (Key, Entry) {
    let key = Key::from_words(u64_at(r, 0), u64_at(r, 8));
    let entry = Entry {
        offset: u64_at(r, 16),
        checksum: u64_at(r, 24),
        stored_len: u32_at(r, 32),
        raw_len: u32_at(r, 36),
        pack: u16::from_le_bytes([r[40], r[41]]),
        kind: r[42],
    };
    (key, entry)
}

#[cfg(test)]
#[path = "index/tests.rs"]
mod tests;
