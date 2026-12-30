//! One background writer per cache. The frame path never blocks on disk: a
//! full queue is the named refusal `cache-writer-backlog`, never a silent drop.

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use enginehook_contract::refusal::Refusal;
use enginehook_telemetry::{count, counters};
use parking_lot::Mutex;

use crate::checksum::checksum;
use crate::index::{self, Entry, Index};
use crate::journal::{self, Journal};
use crate::key::Key;
use crate::pack::{Packs, WRITE_CHUNK};
use crate::refusals::{
    CACHE_FLUSH_ON_WRITER, CACHE_FLUSH_TIMEOUT, CACHE_IO, CACHE_KEY_RANGE, CACHE_WRITER_BACKLOG, CACHE_WRITER_STOPPED,
};

counters! {
    pub CACHE_WRITE = "cache/write";
    pub CACHE_WRITE_BYTES = "cache/write-bytes";
    pub CACHE_BACKLOG = "cache/backlog";
    pub CACHE_INDEX_WRITE = "cache/index-write";
    pub CACHE_INDEX_WRITE_FAILED = "cache/index-write-failed";
    pub CACHE_INDEX_BYTES = "cache/index-bytes";
    pub CACHE_INDEX_COMPACT = "cache/index-compact";
}

/// `index.bin` is rewritten (and the journal emptied) when the journal holds
/// this many records: about 58 MB, so a prewarm of a million entries
/// compacts once instead of a rewrite per batch.
pub(crate) const COMPACT_RECORDS: usize = 1 << 20;
/// A pack chunk that is gathered but not yet in the index becomes visible
/// after this long at the latest.
const PUBLISH_DELAY: Duration = Duration::from_millis(25);

pub(crate) struct Put {
    pub key: Key,
    pub kind: u8,
    pub raw_len: u32,
    pub stored: Vec<u8>,
}

enum Msg {
    Put(Put),
    Flush(SyncSender<Result<(), Refusal>>),
    /// Runs a closure on the writer thread.
    #[cfg(test)]
    Call(Box<dyn FnOnce() + Send>),
    Stop,
}

#[derive(Clone, Copy, Debug)]
pub struct WriterConfig {
    /// Queue capacity in entries.
    pub queue_bound: usize,
    /// Make appended entries durable (pack sync, then one journal append)
    /// after this many of them...
    pub flush_count: usize,
    /// ...or after this long with unwritten entries.
    pub flush_interval: Duration,
}

impl Default for WriterConfig {
    fn default() -> Self {
        Self { queue_bound: 256, flush_count: 4096, flush_interval: Duration::from_secs(5) }
    }
}

pub(crate) struct Writer {
    tx: SyncSender<Msg>,
    handle: Option<JoinHandle<()>>,
    /// The writer thread: a bounded flush asked from it is refused, since
    /// it would wait for itself.
    thread: std::thread::ThreadId,
    failed: Arc<Mutex<Option<Refusal>>>,
    index_writes: Arc<AtomicU64>,
    index_bytes: Arc<AtomicU64>,
}

struct State {
    index: Arc<Index>,
    packs: Arc<Packs>,
    index_path: PathBuf,
    cfg: WriterConfig,
    failed: Arc<Mutex<Option<Refusal>>>,
    index_writes: Arc<AtomicU64>,
    index_bytes: Arc<AtomicU64>,
    /// Opened on the first batch (and again after a failure to open).
    journal: Option<Journal>,
    /// Entries written to a pack and visible, whose journal records are not
    /// durable yet (journal-form records, ready to append).
    records: Vec<u8>,
    /// Entries appended to the pack chunk, not yet written: they join the
    /// index only after the write, so a reader never meets a missing byte.
    staged: Vec<(Key, Entry)>,
    pending: usize,
    since: Instant,
    /// The last `index.bin` write failed: the next one waits for the
    /// interval (or an explicit flush) instead of retrying on every put.
    index_failing: bool,
}

impl State {
    fn append(&mut self, p: Put) {
        let result = self.packs.append(&p.stored).map(|(pack, offset)| {
            let entry = Entry {
                pack,
                offset,
                stored_len: p.stored.len() as u32,
                raw_len: p.raw_len,
                kind: p.kind,
                checksum: checksum(&p.stored),
            };
            self.staged.push((p.key, entry));
        });
        match result {
            Ok(()) => {
                count!(CACHE_WRITE);
                count!(CACHE_WRITE_BYTES, p.stored.len());
                if self.pending == 0 {
                    self.since = Instant::now();
                }
                self.pending += 1;
                if self.packs.buffered() >= WRITE_CHUNK {
                    self.publish();
                }
            }
            Err(r) => *self.failed.lock() = Some(r),
        }
    }

    /// Writes the pack chunk with one call, then adds the staged entries to
    /// the in-RAM index and queues their journal records. A failed write
    /// latches the writer (the staged entries never become visible).
    fn publish(&mut self) {
        if self.staged.is_empty() {
            return;
        }
        if let Err(r) = self.packs.write_out() {
            *self.failed.lock() = Some(r);
            return;
        }
        let mut rec = Vec::with_capacity(index::RECORD_LEN);
        for (key, entry) in self.staged.drain(..) {
            rec.clear();
            index::encode_record(key, &entry, &mut rec);
            journal::push_record(&rec, &mut self.records);
            self.index.insert(key, entry);
        }
    }

    /// Makes everything appended durable: chunk written, pack synced, then
    /// the journal records naming it appended and synced (in that order).
    fn write_index(&mut self) -> Result<(), Refusal> {
        if self.pending == 0 {
            return Ok(());
        }
        self.publish();
        if let Some(r) = *self.failed.lock() {
            return Err(r);
        }
        self.packs.sync()?;
        self.open_journal()?;
        let Some(journal) = self.journal.as_mut() else { return Err(CACHE_IO) };
        journal.append(&self.records).map_err(|_| CACHE_IO)?;
        self.index_bytes.fetch_add(self.records.len() as u64, Ordering::Relaxed);
        count!(CACHE_INDEX_BYTES, self.records.len());
        self.records.clear();
        self.pending = 0;
        self.index_writes.fetch_add(1, Ordering::Relaxed);
        count!(CACHE_INDEX_WRITE);
        if self.journal.as_ref().is_some_and(|j| j.records() >= COMPACT_RECORDS) {
            // Every record is durable: a failed compaction loses nothing and
            // is tried again at the next batch.
            let _ = self.compact();
        }
        Ok(())
    }

    /// Opens the journal extending the current `index.bin` (a stale or
    /// absent one starts empty); compacts at once when it is already large.
    fn open_journal(&mut self) -> Result<(), Refusal> {
        if self.journal.is_some() {
            return Ok(());
        }
        let base = Index::base_sum(&self.index_path)?;
        let journal = Journal::open(&journal::path_for(&self.index_path), base).map_err(|_| CACHE_IO)?;
        let large = journal.records() >= COMPACT_RECORDS;
        self.journal = Some(journal);
        if large {
            let _ = self.compact();
        }
        Ok(())
    }

    /// Rewrites `index.bin` from the in-RAM index and empties the journal.
    /// Only ever called when every published entry is durable.
    fn compact(&mut self) -> Result<(), Refusal> {
        let (sum, bytes) = self.index.write(&self.index_path)?;
        self.index_bytes.fetch_add(bytes as u64, Ordering::Relaxed);
        count!(CACHE_INDEX_BYTES, bytes);
        count!(CACHE_INDEX_COMPACT);
        match self.journal.as_mut() {
            Some(j) => j.reset(sum).map_err(|_| CACHE_IO),
            None => Ok(()),
        }
    }

    /// The final write: pending entries, then `index.bin` is made whole so
    /// the next open reads one file.
    fn close(&mut self) {
        let _ = self.write_index_or_retry();
        if self.pending == 0 && self.records.is_empty() && self.journal.as_ref().is_some_and(|j| j.records() > 0) {
            let _ = self.compact();
        }
    }

    /// Writes the index. A failure is not final: the appended entries stay
    /// pending and the write is retried after the next interval. Only a
    /// failed append latches the writer.
    fn write_index_or_retry(&mut self) -> Result<(), Refusal> {
        let r = self.write_index();
        self.index_failing = r.is_err();
        if r.is_err() {
            count!(CACHE_INDEX_WRITE_FAILED);
            self.since = Instant::now();
        }
        r
    }

    fn run(mut self, rx: Receiver<Msg>) {
        loop {
            let mut wait = if self.pending > 0 {
                self.cfg.flush_interval.saturating_sub(self.since.elapsed())
            } else {
                Duration::from_secs(3600)
            };
            if !self.staged.is_empty() {
                wait = wait.min(PUBLISH_DELAY);
            }
            match rx.recv_timeout(wait) {
                Ok(Msg::Put(p)) => {
                    self.append(p);
                    if self.pending >= self.cfg.flush_count && !self.index_failing {
                        let _ = self.write_index_or_retry();
                    }
                }
                Ok(Msg::Flush(ack)) => {
                    let _ = ack.send(self.write_index_or_retry());
                }
                #[cfg(test)]
                Ok(Msg::Call(call)) => call(),
                Err(RecvTimeoutError::Timeout) => {
                    self.publish();
                    if self.pending > 0 && self.since.elapsed() >= self.cfg.flush_interval {
                        let _ = self.write_index_or_retry();
                    }
                }
                Ok(Msg::Stop) | Err(RecvTimeoutError::Disconnected) => {
                    self.close();
                    return;
                }
            }
        }
    }
}

impl Writer {
    pub fn spawn(
        index: Arc<Index>,
        packs: Arc<Packs>,
        index_path: PathBuf,
        cfg: WriterConfig,
        #[cfg(test)] gate: Option<Receiver<()>>,
    ) -> Self {
        let (tx, rx) = mpsc::sync_channel(cfg.queue_bound.max(1));
        let failed = Arc::new(Mutex::new(None));
        let index_writes = Arc::new(AtomicU64::new(0));
        let index_bytes = Arc::new(AtomicU64::new(0));
        let state = State {
            index,
            packs,
            index_path,
            cfg,
            failed: failed.clone(),
            index_writes: index_writes.clone(),
            index_bytes: index_bytes.clone(),
            journal: None,
            records: Vec::new(),
            staged: Vec::new(),
            pending: 0,
            since: Instant::now(),
            index_failing: false,
        };
        let handle = std::thread::spawn(move || {
            #[cfg(test)]
            if let Some(g) = gate {
                let _ = g.recv();
            }
            state.run(rx);
        });
        let thread = handle.thread().id();
        Self { tx, handle: Some(handle), thread, failed, index_writes, index_bytes }
    }

    /// Queues an entry without blocking. A full queue refuses by name.
    pub fn put(&self, p: Put) -> Result<(), Refusal> {
        if let Some(r) = *self.failed.lock() {
            return Err(r);
        }
        if p.stored.len() > u32::MAX as usize {
            return Err(CACHE_KEY_RANGE);
        }
        match self.tx.try_send(Msg::Put(p)) {
            Ok(()) => Ok(()),
            Err(TrySendError::Full(_)) => {
                count!(CACHE_BACKLOG);
                Err(CACHE_WRITER_BACKLOG)
            }
            Err(TrySendError::Disconnected(_)) => Err(CACHE_WRITER_STOPPED),
        }
    }

    /// Queues an entry, blocking while the queue is full. Never called from
    /// the frame path: only a background producer waits on the writer.
    pub fn put_wait(&self, p: Put) -> Result<(), Refusal> {
        if let Some(r) = *self.failed.lock() {
            return Err(r);
        }
        if p.stored.len() > u32::MAX as usize {
            return Err(CACHE_KEY_RANGE);
        }
        self.tx.send(Msg::Put(p)).map_err(|_| CACHE_WRITER_STOPPED)
    }

    /// Waits until everything queued so far is in a pack and durable in the index journal.
    /// Never called from the frame path.
    pub fn flush(&self) -> Result<(), Refusal> {
        let (ack, wait) = mpsc::sync_channel(1);
        self.tx.send(Msg::Flush(ack)).map_err(|_| CACHE_WRITER_STOPPED)?;
        wait.recv().map_err(|_| CACHE_WRITER_STOPPED)??;
        match *self.failed.lock() {
            Some(r) => Err(r),
            None => Ok(()),
        }
    }

    /// [`flush`](Self::flush) that returns by `deadline`: for the stop path,
    /// which must never wait without a bound. From the writer thread itself
    /// it is `cache-flush-on-writer` at once (the writer would wait for its
    /// own answer); a writer that does not answer in time is
    /// `cache-flush-timeout`. The disk work stays on the writer thread, so a
    /// stalled disk cannot hold the caller either.
    pub fn flush_until(&self, deadline: Instant) -> Result<(), Refusal> {
        if std::thread::current().id() == self.thread {
            return Err(CACHE_FLUSH_ON_WRITER);
        }
        let (ack, wait) = mpsc::sync_channel(1);
        let mut msg = Msg::Flush(ack);
        loop {
            match self.tx.try_send(msg) {
                Ok(()) => break,
                Err(TrySendError::Disconnected(_)) => return Err(CACHE_WRITER_STOPPED),
                Err(TrySendError::Full(back)) => {
                    if Instant::now() >= deadline {
                        return Err(CACHE_FLUSH_TIMEOUT);
                    }
                    msg = back;
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
        match wait.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(written) => written?,
            Err(RecvTimeoutError::Timeout) => return Err(CACHE_FLUSH_TIMEOUT),
            Err(RecvTimeoutError::Disconnected) => return Err(CACHE_WRITER_STOPPED),
        }
        match *self.failed.lock() {
            Some(r) => Err(r),
            None => Ok(()),
        }
    }

    /// Runs `call` on the writer thread.
    #[cfg(test)]
    pub fn call_on_writer(&self, call: impl FnOnce() + Send + 'static) {
        self.tx.send(Msg::Call(Box::new(call))).unwrap();
    }

    pub fn index_writes(&self) -> u64 {
        self.index_writes.load(Ordering::Relaxed)
    }

    pub fn index_bytes(&self) -> u64 {
        self.index_bytes.load(Ordering::Relaxed)
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        let _ = self.tx.send(Msg::Stop);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

#[cfg(test)]
#[path = "writer/tests.rs"]
mod tests;
