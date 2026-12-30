//! The check of a store whose last writing session did not end.
//!
//! In play a payload the GPU decodes goes from the data file to the card:
//! nobody compares it with the checksum its manifest holds, and a damaged
//! GDeflate stream on the GPU is a hung driver, not a refusal. The manifests
//! name only bytes that were synced before them, so a store is whole as long
//! as the disk kept that promise; the session a dead PC ended is the one
//! where it may not have (a write cache that answers a flush early, a write
//! torn into a neighbour's sector).
//!
//! So a writer leaves a mark, [`WRITING`], on the disk before its first write
//! and takes it away once everything it wrote is synced and named by a final
//! manifest, or when it is closed in order; a session a full disk stopped is
//! closed in order too, once what it wrote is synced. A mark found at the next open for
//! writing is a session that ended some other way: every payload the resumed
//! manifest names is then read and compared with its checksum ([`settle`]),
//! and those that differ leave the table, so the conversion makes them again.
//! The mark stays until a final manifest without them is on the disk. Play
//! does not open a store that carries the mark ([`CACHE_STORE_UNCHECKED`]),
//! and the boot does not take it as finished ([`super::AssetStore::finished`]).
//!
//! The check reads the whole store, not only what the dead session wrote:
//! the writer takes dead ranges between old payloads again ([`super::reuse`]),
//! so no offset bounds a session. Measured on an NVMe disk: 64 GiB and
//! 1.5 million payloads in 140 s with six threads. It runs only after a
//! session that died, never at a start that follows a clean one.

use std::collections::HashSet;
use std::fs::{self, File};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::time::Instant;

use enginehook_contract::progress::{Signal, note};
use enginehook_contract::refusal::Refusal;

use super::read_exact_at;
use crate::checksum::checksum;
use crate::index::Entry;
use crate::key::Key;
use crate::refusals::CACHE_IO;
use crate::table::Table;

/// The mark of a writing session, beside the data file.
pub(super) const WRITING: &str = "store.writing";

/// Entries a thread takes at once, in the order of the file.
const RUN: usize = 256;
/// The most threads that read: past these the disk is the limit.
const THREADS: usize = 8;
/// Progress is reported every this many bytes read.
const REPORT_EVERY: u64 = 1 << 30;

/// What the check tells its caller (the conversion shows it).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Recheck {
    /// The last writing session did not end: `entries` payloads of `bytes`
    /// stored bytes are about to be read.
    Begin { entries: usize, bytes: u64 },
    /// So much of the `of` bytes is read so far.
    Read { entries: usize, bytes: u64, of: u64 },
    /// Everything is read; `damaged` payloads differ from their checksum and
    /// are no longer in the store.
    Done { entries: usize, bytes: u64, damaged: usize, secs: f64 },
}

/// Whether `dir` carries the mark. A mark that cannot be asked for counts as
/// there: the check is the safe side.
pub(super) fn marked(dir: &Path) -> bool {
    !matches!(fs::metadata(dir.join(WRITING)), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

/// Puts the mark in `dir`, on the disk before the caller's first write.
pub(super) fn mark(dir: &Path) -> std::io::Result<()> {
    let path = dir.join(WRITING);
    enginehook_contract::durable::replace_landed(&path.with_extension("writing-tmp"), &path, &[b"a writing session of this store has not ended\n"])
}

/// Takes the mark away; none there is no failure.
pub(super) fn unmark(dir: &Path) -> Result<(), Refusal> {
    match fs::remove_file(dir.join(WRITING)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(CACHE_IO),
        _ => Ok(()),
    }
}

/// Reads every payload `table` names in `file` and returns the table without
/// those that differ from their checksum or cannot be read, and their count.
pub(super) fn settle(file: &File, table: Table, on: &dyn Fn(Recheck)) -> Result<(Table, usize), Refusal> {
    let began = Instant::now();
    let mut entries: Vec<(Key, Entry)> = table.iter().collect();
    entries.sort_unstable_by_key(|(_, e)| e.offset);
    let total: u64 = entries.iter().map(|(_, e)| u64::from(e.stored_len)).sum();
    on(Recheck::Begin { entries: entries.len(), bytes: total });
    let next = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(1, usize::from).min(THREADS);
    let mut damaged = HashSet::new();
    let (mut read, mut bytes, mut reported) = (0, 0, 0);
    std::thread::scope(|scope| {
        let (tx, rx) = mpsc::channel::<(usize, u64, Vec<Key>)>();
        for _ in 0..threads {
            let (tx, entries, next) = (tx.clone(), &entries, &next);
            scope.spawn(move || {
                let mut payload = Vec::new();
                while let Some(run) = entries.chunks(RUN).nth(next.fetch_add(1, Ordering::Relaxed)) {
                    let mut wrong = Vec::new();
                    for (key, e) in run {
                        payload.resize(e.stored_len as usize, 0);
                        if read_exact_at(file, &mut payload, e.offset).is_err() || checksum(&payload) != e.checksum {
                            wrong.push(*key);
                        }
                    }
                    let run_bytes = run.iter().map(|(_, e)| u64::from(e.stored_len)).sum();
                    if tx.send((run.len(), run_bytes, wrong)).is_err() {
                        return;
                    }
                }
            });
        }
        drop(tx);
        for (run, run_bytes, wrong) in rx {
            note(Signal::Convert);
            read += run;
            bytes += run_bytes;
            damaged.extend(wrong);
            if bytes - reported >= REPORT_EVERY {
                reported = bytes;
                on(Recheck::Read { entries: read, bytes, of: total });
            }
        }
    });
    on(Recheck::Done { entries: read, bytes, damaged: damaged.len(), secs: began.elapsed().as_secs_f64() });
    if damaged.is_empty() {
        return Ok((table, 0));
    }
    for (key, e) in entries.iter().filter(|(key, _)| damaged.contains(key)) {
        tracing::warn!(?key, kind = e.kind, offset = e.offset, stored_len = e.stored_len, "cache: a stored payload differs from its checksum; it is converted again");
    }
    let image = Table::encode_without(&table, &damaged, &mut Vec::new(), table.data_len(), false, table.generation());
    Ok((Table::parse(&image)?, damaged.len()))
}

#[cfg(test)]
#[path = "recheck/tests.rs"]
mod tests;
