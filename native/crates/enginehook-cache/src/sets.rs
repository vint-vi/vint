//! One translation of the title's programs, a *set*: which blob, or which named
//! refusal, each program in each form has. The bytes are in the blob store
//! ([`crate::blobs`]), shared by all sets; a set is a few megabytes of names.
//!
//! A set is one file ([`crate::log_file`]) that belongs to its id, the hash of
//! what its stages depend on. Two kinds of record:
//!
//! ```text
//! row:  [1][key 16][kind u8][blob u128, 0 for none][its length u32][info ...]
//! note: [2][length of the name u8][name][bytes ...]
//! ```
//!
//! The last record of a key or a name is the one that holds. `info` is the
//! owner's: a few bytes that would make equal blobs differ if they were in
//! them. A record of another kind is a newer program's: kept, not read.
//!
//! A row is written after its blob is on the disk. So a row without a blob
//! means damage there; [`open`] leaves it out, and the owner makes that
//! stage again.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};

use enginehook_contract::refusal::Refusal;

use crate::blobs::{self, BlobId};
use crate::log_file::{self, Contents, Found, Header, LogFile, worth_rewriting};
use crate::refusals::{CACHE_IO, CACHE_NO_CURRENT};

const MAGIC: [u8; 8] = *b"EHPSET\0\0";
const VERSION: u32 = 1;
const ROW: u8 = 1;
const NOTE: u8 = 2;
const ROW_HEAD: usize = 1 + 16 + 1 + 16 + 4;
/// The note a finished set has: what it was made from, in the owner's words.
pub(crate) const FINISHED: &str = "finished";
/// The folder of the sets under the store's.
pub const FOLDER: &str = "sets";
const EXTENSION: &str = "index";

/// The name of a program in one form.
pub type RowKey = [u8; 16];

/// What a set says of one name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Row<'s> {
    /// The owner's: a stage, a refusal.
    pub kind: u8,
    pub info: &'s [u8],
    pub blob: Option<(BlobId, u32)>,
}

impl Row<'_> {
    pub(crate) fn encode(&self, key: &RowKey) -> Vec<u8> {
        let (blob, len) = self.blob.map_or((0, 0), |(blob, len)| (blob.0, len));
        let mut out = Vec::with_capacity(ROW_HEAD + self.info.len());
        out.push(ROW);
        out.extend_from_slice(key);
        out.push(self.kind);
        out.extend_from_slice(&blob.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(self.info);
        out
    }
}

pub(crate) fn note(name: &str, bytes: &[u8]) -> Vec<u8> {
    debug_assert!(name.len() < 256);
    [&[NOTE, name.len() as u8], name.as_bytes(), bytes].concat()
}

enum Record<'r> {
    Row(RowKey, Row<'r>),
    Note(&'r str, &'r [u8]),
}

fn decode(payload: &[u8]) -> Option<Record<'_>> {
    let (tag, rest) = payload.split_first()?;
    match *tag {
        ROW => {
            let (head, info) = rest.split_first_chunk::<{ ROW_HEAD - 1 }>()?;
            let (key, head) = head.split_first_chunk::<16>()?;
            let (kind, head) = head.split_first()?;
            let (blob, len) = head.split_first_chunk::<16>()?;
            let len = u32::from_le_bytes(len.try_into().ok()?);
            let blob = (len > 0).then(|| (BlobId(u128::from_le_bytes(*blob)), len));
            Some(Record::Row(*key, Row { kind: *kind, info, blob }))
        }
        NOTE => {
            let (len, rest) = rest.split_first()?;
            let (name, bytes) = rest.split_at_checked(usize::from(*len))?;
            Some(Record::Note(std::str::from_utf8(name).ok()?, bytes))
        }
        _ => None,
    }
}

/// A row as it is held: its info lies in one block with all others'.
#[derive(Clone, Copy)]
struct Held {
    blob: u128,
    len: u32,
    info: u32,
    info_len: u32,
    kind: u8,
}

/// The rows and notes in memory.
#[derive(Default)]
pub(crate) struct Table {
    rows: HashMap<RowKey, Held, foldhash::fast::RandomState>,
    info: Vec<u8>,
    notes: BTreeMap<String, Vec<u8>>,
    /// Records in the file, of whatever kind.
    records: usize,
    unread: Vec<Vec<u8>>,
}

impl Table {
    fn of(contents: &Contents) -> Self {
        let mut table = Self::default();
        contents.payloads().for_each(|payload| table.take(payload));
        table
    }

    /// Takes in one record, as the file has it.
    pub(crate) fn take(&mut self, payload: &[u8]) {
        self.records += 1;
        match decode(payload) {
            Some(Record::Row(key, row)) => {
                let (blob, len) = row.blob.map_or((0, 0), |(blob, len)| (blob.0, len));
                let held = Held { blob, len, info: self.info.len() as u32, info_len: row.info.len() as u32, kind: row.kind };
                self.info.extend_from_slice(row.info);
                self.rows.insert(key, held);
            }
            Some(Record::Note(name, bytes)) => {
                self.notes.insert(name.to_owned(), bytes.to_vec());
            }
            None => self.unread.push(payload.to_vec()),
        }
    }

    fn row(&self, held: &Held) -> Row<'_> {
        let at = held.info as usize;
        Row { kind: held.kind, info: &self.info[at..at + held.info_len as usize], blob: (held.len > 0).then_some((BlobId(held.blob), held.len)) }
    }

    pub(crate) fn get(&self, key: &RowKey) -> Option<Row<'_>> {
        self.rows.get(key).map(|held| self.row(held))
    }

    pub(crate) fn len(&self) -> usize {
        self.rows.len()
    }

    pub(crate) fn note(&self, name: &str) -> Option<&[u8]> {
        self.notes.get(name).map(Vec::as_slice)
    }

    /// Whether every stage of `stamp` was written, and is there.
    pub(crate) fn finished(&self, stamp: &str) -> bool {
        self.note(FINISHED) == Some(stamp.as_bytes())
    }

    /// Leaves `key` out until it is written again.
    pub(crate) fn forget(&mut self, key: &RowKey) {
        self.rows.remove(key);
    }

    fn live(&self) -> usize {
        self.rows.len() + self.notes.len() + self.unread.len()
    }

    /// Every record that says something, in an order that does not depend on
    /// the one they were written in.
    fn payloads(&self) -> Vec<Vec<u8>> {
        let mut rows: Vec<_> = self.rows.iter().collect();
        rows.sort_unstable_by_key(|(key, _)| **key);
        let notes = self.notes.iter().map(|(name, bytes)| note(name, bytes));
        // The notes last: `finished` speaks of all before it.
        self.unread.iter().cloned().chain(rows.into_iter().map(|(key, held)| self.row(held).encode(key))).chain(notes).collect()
    }
}

/// The file of the set `id` under the store at `root`.
pub fn path_of(root: &Path, id: u128) -> PathBuf {
    root.join(FOLDER).join(format!("{id:032x}.{EXTENSION}"))
}

fn header(id: u128) -> Header {
    Header { magic: MAGIC, version: VERSION, belongs: id }
}

/// Opens the set `id` under `root`, made when there is none: its writing end
/// and what it says. A row whose blob `has` does not know is left out. A set
/// with something left out or damaged is not finished any more, and its file is
/// written anew without that.
pub(crate) fn open(root: &Path, id: u128, has: impl Fn(BlobId, u32) -> bool) -> io::Result<(LogFile, Table)> {
    let path = path_of(root, id);
    let (file, contents) = LogFile::open(&path, &header(id))?;
    let mut table = Table::of(&contents);
    let before = table.rows.len();
    table.rows.retain(|_, held| held.len == 0 || has(BlobId(held.blob), held.len));
    let lost = before - table.rows.len();
    if lost == 0 && contents.whole() && !worth_rewriting(table.records, table.live()) {
        return Ok((file, table));
    }
    if lost > 0 || !contents.whole() {
        table.notes.remove(FINISHED);
        tracing::warn!(reason = "pipeline-store-blob-missing", rows = lost, damaged = contents.damaged, "a shader set lost stages: they are translated again");
    }
    let payloads = table.payloads();
    drop(file);
    log_file::rewrite(&path, &header(id), payloads.iter().map(Vec::as_slice))?;
    let (file, contents) = LogFile::open(&path, &header(id))?;
    Ok((file, Table::of(&contents)))
}

/// What a set on the disk says, read without opening it for writing.
#[derive(Debug, Default)]
pub struct Read {
    /// Each name with a blob, the blob and its length.
    pub blobs: HashMap<RowKey, (BlobId, u32)>,
    notes: BTreeMap<String, Vec<u8>>,
}

impl Read {
    /// Whether it was finished for `stamp`.
    pub fn finished(&self, stamp: &str) -> bool {
        self.note(FINISHED) == Some(stamp.as_bytes())
    }

    /// What was written under `name` beside the rows.
    pub fn note(&self, name: &str) -> Option<&[u8]> {
        self.notes.get(name).map(Vec::as_slice)
    }
}

/// Reads the set `id` under `root`; `None` when there is none.
pub fn read(root: &Path, id: u128) -> io::Result<Option<Read>> {
    let Found::Held(contents) = log_file::read(&path_of(root, id), &header(id))? else { return Ok(None) };
    let table = Table::of(&contents);
    let blobs = table.rows.iter().filter(|(_, held)| held.len > 0).map(|(key, held)| (*key, (BlobId(held.blob), held.len))).collect();
    let mut notes = table.notes;
    if !contents.whole() {
        notes.remove(FINISHED);
    }
    Ok(Some(Read { blobs, notes }))
}

/// The sets under `root` with the bytes of their files. A file that does not
/// have a set's name is not one.
pub fn list(root: &Path) -> io::Result<Vec<(u128, u64)>> {
    let entries = match std::fs::read_dir(root.join(FOLDER)) {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    };
    let mut sets = Vec::new();
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        let id = path.file_stem().and_then(|stem| stem.to_str()).filter(|stem| stem.len() == 32).and_then(|stem| u128::from_str_radix(stem, 16).ok());
        if let Some(id) = id
            && path.extension().is_some_and(|x| x == EXTENSION)
        {
            sets.push((id, entry.metadata()?.len()));
        }
    }
    sets.sort_unstable();
    Ok(sets)
}

/// What the sets under a store's folder take.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Weight {
    /// Bytes of the set asked for, with its blobs.
    pub current: u64,
    /// The other sets.
    pub old: usize,
    /// Bytes that go with them: theirs alone, not what the asked one shares.
    pub old_bytes: u64,
}

fn live(root: &Path, current: u128) -> Result<HashSet<BlobId>, Refusal> {
    // Without the current set nothing says which ones are old.
    let set = read(root, current).map_err(|_| CACHE_IO)?.ok_or(CACHE_NO_CURRENT)?;
    Ok(set.blobs.into_values().map(|(blob, _)| blob).collect())
}

/// Weighs the sets under `root` against the set `current`, which must be there
/// (`cache-no-current-generation`). Changes nothing.
pub fn weigh(root: &Path, current: u128) -> Result<Weight, Refusal> {
    let blobs = blobs::weigh(root, &live(root, current)?)?;
    let mut weight = Weight { current: blobs.live, old: 0, old_bytes: blobs.dead };
    for (id, bytes) in list(root).map_err(|_| CACHE_IO)? {
        if id == current {
            weight.current += bytes;
        } else {
            weight.old += 1;
            weight.old_bytes += bytes;
        }
    }
    Ok(weight)
}

/// Deletes every set under `root` but `current`, then the blobs only they
/// named, and answers the bytes freed. For the player's button alone. A cut
/// between the two leaves blobs without a name, which the next call takes.
///
/// Refusals, with nothing deleted: `cache-no-current-generation`,
/// `cache-in-use` while a process has the store open.
pub fn delete_others(root: &Path, current: u128) -> Result<u64, Refusal> {
    let live = live(root, current)?;
    let lock = blobs::lock(root)?;
    let mut freed = 0;
    for (id, bytes) in list(root).map_err(|_| CACHE_IO)? {
        if id != current {
            std::fs::remove_file(path_of(root, id)).map_err(|_| CACHE_IO)?;
            freed += bytes;
        }
    }
    Ok(freed + blobs::collect_locked(&lock, root, &live)?)
}

#[cfg(test)]
#[path = "sets/tests.rs"]
mod tests;
