//! The translated stages of one set, for the process: a set ([`crate::sets`])
//! over the blobs ([`crate::blobs`]) and the thread that writes both.
//!
//! A stage put here is answered at once, from memory; the writer takes what
//! has come in, puts the blobs on the disk, then the rows that name them, and
//! only then lets the memory go. So a kill or a PC that stops leaves rows whose
//! blobs are there, and the stages behind them are made again.
//!
//! When the disk takes nothing (full, gone), what was put stays in memory, the
//! failure is named to whoever flushes or waits, and the next flush or put
//! tries again.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use enginehook_contract::refusal::Refusal;
use enginehook_telemetry::{count, counters};
use parking_lot::{Condvar, Mutex, RwLock};

use crate::blobs::{BlobId, Blobs};
use crate::refusals::{CACHE_FLUSH_ON_WRITER, CACHE_FLUSH_TIMEOUT, CACHE_IN_USE, CACHE_IO, CACHE_WRITER_STOPPED};
use crate::log_file::LogFile;
use crate::sets::{self, Row, RowKey, Table};

counters! {
    // A stage whose blob another stage or set had already.
    pub SET_BLOB_SHARED = "pipeline/stage-blob-shared";
    pub SET_ROWS_WRITTEN = "pipeline/stage-rows-written";
    pub SET_WRITE_FAILED = "pipeline/stage-write-failed";
    // A stored stage whose blob did not hold: made again.
    pub SET_BLOB_LOST = "pipeline/stage-blob-lost";
}

/// What the writer waits for more of before it writes: this long, or this many
/// bytes.
const GATHER: Duration = Duration::from_millis(500);
const BATCH_BYTES: usize = 32 << 20;
/// A background producer waits while this much is in memory.
const MOST_BYTES: usize = 256 << 20;
/// How long the writer leaves a disk alone that refused.
const RETRY: Duration = Duration::from_secs(5);

/// One stage, or refusal, as it was put.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Stored {
    /// The owner's: a stage, a refusal.
    pub kind: u8,
    pub info: Vec<u8>,
    /// Empty for what has no blob.
    pub bytes: Arc<[u8]>,
}

struct Waiting {
    /// Which put it was: a later one of the same key is another.
    ticket: u64,
    stored: Stored,
}

enum Item {
    Row(RowKey, u64),
    Note(String, Vec<u8>),
}

#[derive(Default)]
struct Queue {
    items: VecDeque<Item>,
    waiting: HashMap<RowKey, Waiting, foldhash::fast::RandomState>,
    bytes: usize,
    /// Counts the items put, and those written.
    put: u64,
    written: u64,
    /// Someone waits for all that was put before.
    hurry: bool,
    stop: bool,
    ended: bool,
    /// Why the last write failed, and when.
    failed: Option<(Refusal, Instant)>,
}

struct Shared {
    blobs: Blobs,
    /// Held for a look or a change in memory, never over the disk.
    set: RwLock<Table>,
    queue: Mutex<Queue>,
    /// The number of keys in `waiting`: a probe with none takes no lock.
    count: AtomicUsize,
    /// Something came in, or someone hurries.
    work: Condvar,
    /// Something was written, or failed.
    done: Condvar,
}

/// See the module text.
pub struct SetStore {
    shared: Arc<Shared>,
    writer: Option<JoinHandle<()>>,
}

fn io(error: &std::io::Error) -> Refusal {
    match error.kind() {
        std::io::ErrorKind::ResourceBusy => CACHE_IN_USE,
        std::io::ErrorKind::StorageFull => crate::refusals::CACHE_DISK_FULL,
        _ => CACHE_IO,
    }
}

impl SetStore {
    /// Opens the set `id` under `root` with the blobs beside it.
    ///
    /// When the set names a blob that the index of the blobs does not, that
    /// index lost something: it is made again from the packs before the row is
    /// given up.
    ///
    /// Refusals: `cache-in-use` while another process has them, `cache-io`.
    pub fn open(root: &Path, id: u128) -> Result<Self, Refusal> {
        let mut blobs = Blobs::open(root)?;
        let named = sets::read(root, id).map_err(|error| io(&error))?.unwrap_or_default().blobs;
        if named.values().any(|&(blob, len)| !blobs.has(blob, len)) {
            blobs = blobs.rebuilt(root)?;
        }
        drop(named);
        let (file, set) = sets::open(root, id, |blob, len| blobs.has(blob, len)).map_err(|error| io(&error))?;
        let shared = Arc::new(Shared {
            blobs,
            set: RwLock::new(set),
            queue: Mutex::default(),
            count: AtomicUsize::new(0),
            work: Condvar::new(),
            done: Condvar::new(),
        });
        let of = shared.clone();
        let writer = std::thread::Builder::new().name("enginehook-shader-set".into()).spawn(move || of.run(file)).map_err(|_| CACHE_IO)?;
        Ok(Self { shared, writer: Some(writer) })
    }

    /// What is stored under `key`. One whose blob does not hold is not stored.
    pub fn get(&self, key: &RowKey) -> Result<Option<Stored>, Refusal> {
        if let Some(stored) = self.shared.waiting(key, Stored::clone) {
            return Ok(Some(stored));
        }
        // The writer lets a stage go only once the set has it.
        let (kind, info, blob) = match self.shared.set.read().get(key) {
            Some(row) => (row.kind, row.info.to_vec(), row.blob),
            None => return Ok(None),
        };
        let mut bytes = Vec::new();
        if let Some((blob, _)) = blob
            && self.shared.blobs.read(blob, &mut bytes)?.is_none()
        {
            count!(SET_BLOB_LOST);
            self.shared.set.write().forget(key);
            return Ok(None);
        }
        Ok(Some(Stored { kind, info, bytes: bytes.into() }))
    }

    /// Whether anything, a stage or a refusal, is stored under `key`.
    pub fn contains(&self, key: &RowKey) -> bool {
        self.kind(key).is_some()
    }

    /// The kind of what is stored under `key`, without its bytes.
    pub fn kind(&self, key: &RowKey) -> Option<u8> {
        self.shared.waiting(key, |stored| stored.kind).or_else(|| self.shared.set.read().get(key).map(|row| row.kind))
    }

    /// The blob of `key` and its length: known without reading it. `None` also
    /// for a refusal.
    pub fn blob(&self, key: &RowKey) -> Option<(BlobId, u32)> {
        match self.shared.waiting(key, |stored| named(stored)) {
            Some(blob) => blob,
            None => self.shared.set.read().get(key)?.blob,
        }
    }

    /// Stores `stored` under `key`. Never waits for the disk.
    pub fn put(&self, key: RowKey, stored: Stored) {
        self.shared.put(key, stored);
    }

    /// [`Self::put`], after waiting until there is room in memory; for a
    /// background thread. Refused by the name of the failure while the disk
    /// takes nothing.
    pub fn put_wait(&self, key: RowKey, stored: Stored) -> Result<(), Refusal> {
        let mut queue = self.shared.queue.lock();
        while queue.bytes >= MOST_BYTES {
            if let Some((refusal, _)) = queue.failed {
                return Err(refusal);
            }
            if queue.ended {
                return Err(CACHE_WRITER_STOPPED);
            }
            self.shared.done.wait(&mut queue);
        }
        drop(queue);
        self.shared.put(key, stored);
        Ok(())
    }

    /// What was put under `name` beside the rows.
    pub fn note(&self, name: &str) -> Option<Vec<u8>> {
        let put = self.shared.queue.lock().items.iter().rev().find_map(|item| match item {
            Item::Note(of, bytes) if of == name => Some(bytes.clone()),
            _ => None,
        });
        if put.is_some() {
            return put;
        }
        self.shared.set.read().note(name).map(<[u8]>::to_vec)
    }

    /// Writes `bytes` under `name`, behind everything put before.
    pub fn set_note(&self, name: &str, bytes: &[u8]) {
        self.shared.queue(Item::Note(name.to_owned(), bytes.to_vec()));
    }

    /// Whether the whole set was written for `stamp` and nothing of it is lost.
    pub fn finished(&self, stamp: &str) -> bool {
        self.shared.set.read().finished(stamp)
    }

    /// Writes down that everything `stamp` stands for is in the set; back once
    /// that is on the disk.
    pub fn finish(&self, stamp: &str) -> Result<(), Refusal> {
        self.flush()?;
        self.shared.queue(Item::Note(sets::FINISHED.to_owned(), stamp.as_bytes().to_vec()));
        self.flush()
    }

    /// Back once everything put so far is on the disk.
    pub fn flush(&self) -> Result<(), Refusal> {
        self.shared.flush(None)
    }

    /// [`Self::flush`] that is back by `deadline` (`cache-flush-timeout`) and
    /// never waits for its own thread (`cache-flush-on-writer`).
    pub fn flush_until(&self, deadline: Instant) -> Result<(), Refusal> {
        if self.writer.as_ref().is_some_and(|writer| writer.thread().id() == std::thread::current().id()) {
            return Err(CACHE_FLUSH_ON_WRITER);
        }
        self.shared.flush(Some(deadline))
    }

    /// Registers the bounded flush for a `STRICT STOP` and the end of the
    /// title: a store in a static is never dropped. Once, when it opens.
    pub fn flush_at_stop(&'static self, name: &'static str) {
        crate::flush_at_stop(name, |deadline| self.flush_until(deadline));
    }

    /// The names the set holds on the disk.
    pub fn len(&self) -> usize {
        self.shared.set.read().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl Drop for SetStore {
    fn drop(&mut self) {
        self.shared.queue.lock().stop = true;
        self.shared.work.notify_all();
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
    }
}

fn named(stored: &Stored) -> Option<(BlobId, u32)> {
    (!stored.bytes.is_empty()).then(|| (BlobId::of(&stored.bytes), stored.bytes.len() as u32))
}

/// What the writer takes at once.
struct Batch {
    rows: Vec<(RowKey, u64, Stored)>,
    /// The records, rows and notes in the order they came.
    order: Vec<Part>,
}

enum Part {
    Row(usize),
    Note(Vec<u8>),
}

impl Shared {
    fn waiting<T>(&self, key: &RowKey, f: impl FnOnce(&Stored) -> T) -> Option<T> {
        if self.count.load(Ordering::Acquire) == 0 {
            return None;
        }
        self.queue.lock().waiting.get(key).map(|waiting| f(&waiting.stored))
    }

    fn put(&self, key: RowKey, stored: Stored) {
        let mut queue = self.queue.lock();
        queue.put += 1;
        let ticket = queue.put;
        queue.bytes += stored.bytes.len();
        if let Some(before) = queue.waiting.insert(key, Waiting { ticket, stored }) {
            queue.bytes -= before.stored.bytes.len();
        }
        queue.items.push_back(Item::Row(key, ticket));
        self.count.store(queue.waiting.len(), Ordering::Release);
        drop(queue);
        self.work.notify_one();
    }

    fn queue(&self, item: Item) {
        let mut queue = self.queue.lock();
        queue.put += 1;
        queue.items.push_back(item);
        drop(queue);
        self.work.notify_one();
    }

    fn flush(&self, deadline: Option<Instant>) -> Result<(), Refusal> {
        let mut queue = self.queue.lock();
        let upto = queue.put;
        // What failed before is tried again now.
        queue.failed = None;
        while queue.written < upto {
            if let Some((refusal, _)) = queue.failed {
                return Err(refusal);
            }
            if queue.ended {
                return Err(CACHE_WRITER_STOPPED);
            }
            queue.hurry = true;
            self.work.notify_one();
            match deadline {
                None => self.done.wait(&mut queue),
                Some(at) => {
                    if self.done.wait_until(&mut queue, at).timed_out() && queue.written < upto {
                        return Err(CACHE_FLUSH_TIMEOUT);
                    }
                }
            }
        }
        Ok(())
    }

    /// The writer thread.
    fn run(&self, mut file: LogFile) {
        while let Some(batch) = self.next() {
            let result = self.write(&mut file, &batch);
            let mut written = 0;
            let mut gone = Vec::new();
            let mut queue = self.queue.lock();
            match result {
                Ok(()) => {
                    queue.failed = None;
                    written = batch.order.len();
                    queue.items.drain(..written);
                    for (key, ticket, _) in &batch.rows {
                        if queue.waiting.get(key).is_some_and(|waiting| waiting.ticket == *ticket)
                            && let Some(waiting) = queue.waiting.remove(key)
                        {
                            queue.bytes -= waiting.stored.bytes.len();
                            gone.push(waiting.stored);
                        }
                    }
                    self.count.store(queue.waiting.len(), Ordering::Release);
                }
                Err(refusal) => {
                    count!(SET_WRITE_FAILED);
                    if queue.failed.is_none() {
                        tracing::warn!(refusal = refusal.name(), "translated shaders could not be written: they stay in memory, and it is tried again");
                    }
                    queue.failed = Some((refusal, Instant::now()));
                    queue.hurry = false;
                    if queue.stop {
                        break;
                    }
                }
            }
            if queue.items.is_empty() {
                queue.hurry = false;
            }
            drop(queue);
            // The bytes go before the rows are told as written, and outside the lock.
            drop((batch, gone));
            self.queue.lock().written += written as u64;
            self.done.notify_all();
        }
        self.queue.lock().ended = true;
        self.done.notify_all();
    }

    /// Waits for work worth writing; `None` at the end. The items stay in the
    /// queue until they are written.
    fn next(&self) -> Option<Batch> {
        let mut queue = self.queue.lock();
        while queue.items.is_empty() {
            if queue.stop {
                return None;
            }
            self.work.wait(&mut queue);
        }
        let since = Instant::now();
        while !queue.hurry && !queue.stop {
            let until = match queue.failed {
                Some((_, at)) => at + RETRY,
                None if queue.bytes >= BATCH_BYTES => break,
                None => since + GATHER,
            };
            if Instant::now() >= until || self.work.wait_until(&mut queue, until).timed_out() {
                break;
            }
        }
        let mut batch = Batch { rows: Vec::new(), order: Vec::new() };
        let mut bytes = 0;
        for item in &queue.items {
            if bytes >= BATCH_BYTES {
                break;
            }
            batch.order.push(match item {
                Item::Note(name, bytes) => Part::Note(sets::note(name, bytes)),
                Item::Row(key, ticket) => match queue.waiting.get(key) {
                    Some(waiting) if waiting.ticket == *ticket => {
                        bytes += waiting.stored.bytes.len();
                        batch.rows.push((*key, *ticket, waiting.stored.clone()));
                        Part::Row(batch.rows.len() - 1)
                    }
                    // A later put of the same key has its own item.
                    _ => Part::Note(Vec::new()),
                },
            });
        }
        Some(batch)
    }

    /// Blobs, then rows: the order that a cut may not turn round.
    fn write(&self, file: &mut LogFile, batch: &Batch) -> Result<(), Refusal> {
        let mut sent = HashSet::new();
        let mut names = Vec::with_capacity(batch.rows.len());
        for (_, _, stored) in &batch.rows {
            let blob = named(stored);
            if let Some((id, len)) = blob {
                if self.blobs.has(id, len) || !sent.insert(id) {
                    count!(SET_BLOB_SHARED);
                } else {
                    self.blobs.put(id, &stored.bytes)?;
                }
            }
            names.push(blob);
        }
        if !sent.is_empty() {
            self.blobs.flush()?;
        }
        let mut payloads = Vec::with_capacity(batch.order.len());
        for part in &batch.order {
            match part {
                Part::Row(at) => {
                    let (key, _, stored) = &batch.rows[*at];
                    let row = Row { kind: stored.kind, info: &stored.info, blob: names[*at] };
                    // The same answer again says nothing new.
                    if self.set.read().get(key) != Some(row) {
                        payloads.push(row.encode(key));
                    }
                }
                Part::Note(payload) if payload.is_empty() => {}
                Part::Note(payload) => payloads.push(payload.clone()),
            }
        }
        count!(SET_ROWS_WRITTEN, payloads.len());
        file.append(payloads.iter().map(Vec::as_slice)).and_then(|()| file.sync()).map_err(|error| io(&error))?;
        let mut set = self.set.write();
        payloads.iter().for_each(|payload| set.take(payload));
        Ok(())
    }
}

#[cfg(test)]
#[path = "set_store/tests.rs"]
mod tests;
