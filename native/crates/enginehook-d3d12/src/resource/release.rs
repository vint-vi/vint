//! The release thread: where a retired host object is finally dropped.
//!
//! The retirement decision stays with the book ([`ResourceBook::collect`]
//! under its lock: copy and queue clocks passed, sole owner, slot and
//! generation freed). What is left is the drop itself: the COM `Release` of
//! a committed resource (a kernel VRAM free), the return of a placed range
//! to its pool and, when that empties a surplus block, the `ID3D12Heap`
//! release. A PC title does that off the frame thread; so does this one:
//! [`Releaser::queue`] hands the objects over a channel to one release
//! thread and returns: one message per batch (everything one collect
//! retired), not one per object.
//!
//! Order. One thread, FIFO: objects are dropped in hand-off order (a batch
//! in its own order, batches in the order handed over), and each
//! object's own drop keeps its order (a placed resource is released before
//! its range goes back to the pool, and a block's heap is released only
//! when its last range came back). A range is therefore never offered to a
//! new placed resource while the old one on it is still alive.
//!
//! Accounting moves at the actual free: the allocator's bytes (and so the
//! memory gauge) and the pools change inside the drop, on the release
//! thread. Between hand-off and drop the memory is still held, and the
//! gauge says so (a released object counts as used a little longer, never
//! the other way round).
//!
//! The queue is unbounded: a hand-off never waits. The engine retires whole
//! streamed areas at once (55,000 objects in one collect in a city run, at
//! about 20 us per drop), and the hand-off runs inside the book's collect, so
//! a bound turned the burst back into a frame stall (290 ms). The backlog is
//! memory that is still held and counted as used, and the thread works it off
//! at its own pace (`d3d12/release-backlog` samples it at each hand-off). A dead
//! release thread is the named stop
//! `release-thread-gone`: there is no second way to free. Dropping the
//! [`Releaser`] drains the queue and joins the thread.
//!
//! [`ResourceBook::collect`]: enginehook_core::resources::ResourceBook::collect

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, SyncSender, channel, sync_channel};
use std::thread::JoinHandle;

use enginehook_contract::refusal::{Refusal, stop};
use enginehook_telemetry::{count, counters, timed};

// `release-queued`: batches handed to the release thread (units: objects);
// `release-backlog`: objects handed off and not yet dropped, sampled at each
// hand-off of a batch (units / events = the mean backlog seen by a hand-off);
// `release-drain`: one drop on the release thread, timed (the work moved off
// the frame).
counters! {
    pub RELEASE_QUEUED = "d3d12/release-queued";
    pub RELEASE_BACKLOG = "d3d12/release-backlog";
    pub RELEASE_DRAIN = "d3d12/release-drain";
}

/// Seam name of the release thread's stops.
pub const SEAM_RELEASE: &str = "resource/release";
/// The release thread ended (panicked): nothing can free a host object.
pub const RELEASE_THREAD_GONE: Refusal = Refusal::new("release-thread-gone");

enum Job<T> {
    Release(Vec<T>),
    /// Answered once every earlier job is done ([`Releaser::drain`]).
    Barrier(SyncSender<()>),
}

/// One release thread and the unbounded queue in front of it.
pub struct Releaser<T: Send + 'static> {
    tx: Option<Sender<Job<T>>>,
    /// Handed off and not yet dropped.
    backlog: Arc<AtomicUsize>,
    worker: Option<JoinHandle<()>>,
}

impl<T: Send + 'static> Releaser<T> {
    /// Starts the thread `name`; `release` runs on it once per queued object.
    pub fn spawn(name: &str, release: impl Fn(T) + Send + 'static) -> std::io::Result<Self> {
        let (tx, rx) = channel::<Job<T>>();
        let backlog = Arc::new(AtomicUsize::new(0));
        let left = Arc::clone(&backlog);
        let worker = std::thread::Builder::new().name(name.to_owned()).spawn(move || run(&rx, &release, &left))?;
        Ok(Self { tx: Some(tx), backlog, worker: Some(worker) })
    }

    /// Hands `items` to the release thread in one message and returns at
    /// once. Never drops them here and never waits. An empty batch sends
    /// nothing.
    pub fn queue(&self, items: Vec<T>) {
        if items.is_empty() {
            return;
        }
        count!(RELEASE_QUEUED, items.len());
        self.backlog.fetch_add(items.len(), Ordering::Relaxed);
        count!(RELEASE_BACKLOG, self.backlog() as u64);
        let tx = self.tx.as_ref().expect("the sender lives until drop");
        if tx.send(Job::Release(items)).is_err() {
            stop(SEAM_RELEASE, RELEASE_THREAD_GONE);
        }
    }

    /// Objects handed off and not yet dropped.
    pub fn backlog(&self) -> usize {
        self.backlog.load(Ordering::Relaxed)
    }

    /// Waits until every object queued before this call was dropped. For
    /// shutdown and tests; never on the frame path.
    pub fn drain(&self) {
        let (ack, done) = sync_channel(1);
        let tx = self.tx.as_ref().expect("the sender lives until drop");
        if tx.send(Job::Barrier(ack)).is_err() || done.recv().is_err() {
            stop(SEAM_RELEASE, RELEASE_THREAD_GONE);
        }
    }
}

impl<T: Send + 'static> Drop for Releaser<T> {
    /// Closes the queue; the thread drops what is left, then ends.
    fn drop(&mut self) {
        drop(self.tx.take());
        if let Some(worker) = self.worker.take() {
            if worker.join().is_err() {
                tracing::error!(why = RELEASE_THREAD_GONE.name(), "the release thread panicked");
            }
        }
    }
}

fn run<T>(rx: &Receiver<Job<T>>, release: &impl Fn(T), backlog: &AtomicUsize) {
    while let Ok(job) = rx.recv() {
        match job {
            Job::Release(items) => {
                for item in items {
                    {
                        timed!(RELEASE_DRAIN);
                        release(item);
                    }
                    backlog.fetch_sub(1, Ordering::Relaxed);
                }
            }
            Job::Barrier(ack) => {
                let _ = ack.send(());
            }
        }
    }
}
