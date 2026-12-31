//! One persistent worker per queue: runs the queue's submitted batches in
//! `Submit` order ([`super::wave`]), so a status completes after every
//! earlier read of its queue exactly as on the submitting thread.
//!
//! Why the title allows it. Nothing reads a destination between `Submit` and
//! that poll.
//!
//! `Submit` never waits. A synchronous scope (kind 1) then waits for its own
//! batch itself, still under the lock, by spinning on the completed sequence;
//! an asynchronous scope leaves and learns completion at a later poll. Waiting
//! in `Submit` made every asynchronous scope hold the lock for its whole
//! batch, stalling every title thread that enters a scope.
use std::collections::VecDeque;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::JoinHandle;

use enginehook_telemetry::{count, since, stamp, timed};

use super::com::{Command, Queue};

/// One submitted batch: its commands and the title entries they hold.
pub(super) struct Batch {
    pub(super) commands: Vec<Command>,
    pub(super) entries: usize,
    /// When `Submit` handed it over (telemetry; 0 without).
    pub(super) submitted: u64,
}

#[derive(Default)]
pub(super) struct State {
    /// Submitted batches not started, oldest first.
    pub(super) batches: VecDeque<Batch>,
    /// Batches handed over / finished (sequence numbers, from 1).
    submitted: u64,
    finished: u64,
    stop: bool,
    /// The worker died on a stop (only observable in unit tests: the
    /// product's panic hook aborts first).
    dead: bool,
}

/// The queue's worker thread and its FIFO.
pub(super) struct Worker {
    pub(super) state: Mutex<State>,
    /// The worker waits here for a batch.
    work: Condvar,
    /// [`Worker::wait`] (tests only) waits here for a batch to end.
    done: Condvar,
    thread: Mutex<Option<JoinHandle<()>>>,
}

impl Worker {
    /// Starts the worker of `queue`. The queue must not move or drop while
    /// the worker lives: queues are boxed at create, and [`Worker::shut`]
    /// joins the thread from the queue's drop.
    pub(super) fn start(queue: &Queue) -> Arc<Worker> {
        let worker = Arc::new(Worker { state: Mutex::new(State::default()), work: Condvar::new(), done: Condvar::new(), thread: Mutex::new(None) });
        let (own, at) = (Arc::clone(&worker), std::ptr::from_ref(queue) as usize);
        let handle = std::thread::Builder::new()
            .name("dstorage-queue".to_owned())
            .spawn(move || {
                // The title spins on this worker under its DirectStorage lock:
                // it keeps normal priority, but prefers the processors the
                // title's frame threads leave free.
                enginehook_d3d12::workers::place_current(enginehook_d3d12::workers::Work::Waited);
                // SAFETY: the queue outlives its worker (`start`).
                let queue = unsafe { &*(at as *const Queue) };
                queue.worker_loop(&own);
            })
            .unwrap_or_else(|_| crate::dstorage::refuse_with(crate::dstorage::SEAM_READ, SPAWN_FAILED, &[]));
        *worker.thread.lock().unwrap_or_else(|e| e.into_inner()) = Some(handle);
        worker
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Hands `batch` over; answers its sequence number.
    pub(super) fn push(&self, batch: Batch) -> u64 {
        let mut state = self.lock();
        state.batches.push_back(batch);
        state.submitted += 1;
        let seq = state.submitted;
        drop(state);
        self.work.notify_one();
        seq
    }

    /// Batches handed over so far (the sequence of the newest).
    #[cfg(test)]
    pub(super) fn submitted(&self) -> u64 {
        self.lock().submitted
    }

    /// Blocks until batch `seq` (and every earlier one) ran (tests).
    #[cfg(test)]
    pub(super) fn wait(&self, seq: u64) {
        let mut state = self.lock();
        while state.finished < seq {
            if state.dead {
                drop(state);
                panic!("dstorage queue worker stopped");
            }
            state = self.done.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// The next batch, or `None` once stopped and drained.
    pub(super) fn next(&self) -> Option<Batch> {
        let mut state = self.lock();
        loop {
            if let Some(batch) = state.batches.pop_front() {
                return Some(batch);
            }
            if state.stop {
                return None;
            }
            state = self.work.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }

    /// One batch ran.
    pub(super) fn finished(&self) {
        self.lock().finished += 1;
        self.done.notify_all();
    }

    /// The worker unwound on a stop: wake every waiter.
    pub(super) fn died(&self) {
        self.lock().dead = true;
        self.done.notify_all();
    }

    /// Drains and joins the worker (the queue's drop).
    pub(super) fn shut(&self) {
        self.lock().stop = true;
        self.work.notify_all();
        if let Some(handle) = self.thread.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = handle.join();
        }
    }
}

/// The worker thread could not be created.
const SPAWN_FAILED: enginehook_contract::refusal::Refusal = enginehook_contract::refusal::Refusal::new("dstorage-worker-spawn-failed");

impl Queue {
    /// `Submit`: takes everything enqueued and hands it to the worker; never
    /// waits (module doc). Its statuses complete on the worker when the work
    /// really landed; the title learns it from `IsComplete`.
    pub(super) fn submit_batch(&self) {
        let (commands, entries) = {
            let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
            if pending.commands.is_empty() {
                return;
            }
            let next = pending.spares.pop().unwrap_or_else(|| Vec::with_capacity(usize::from(self.desc.capacity)));
            let entries = std::mem::take(&mut pending.entries);
            // Every submitted-but-unfinished batch holds its room.
            pending.in_flight += entries;
            (std::mem::replace(&mut pending.commands, next), entries)
        };
        count!(super::BATCHES);
        let worker = self.worker.get_or_init(|| Worker::start(self));
        worker.push(Batch { commands, entries, submitted: stamp() });
    }

    fn worker_loop(&self, worker: &Worker) {
        let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            while let Some(batch) = worker.next() {
                self.run_batch(batch);
                worker.finished();
            }
        }));
        if let Err(stop) = ran {
            worker.died();
            std::panic::resume_unwind(stop);
        }
    }

    /// Runs one batch, gives its references back and frees its room.
    fn run_batch(&self, batch: Batch) {
        let Batch { mut commands, entries, submitted: _submitted } = batch;
        since!(super::trace::BATCH_QUEUED, _submitted);
        // VINT, 2026-12-30. Associate each CPU read with the following
        // status without changing the batch's ownership or ordering.
        #[cfg(feature = "telemetry")]
        {
            let mut start = 0;
            for (at, command) in commands.iter().enumerate() {
                if let Command::Status { status, index } = *command {
                    if index == 0 {
                        // SAFETY: the batch holds the status until release below.
                        let trace = unsafe { &(*status).trace };
                        for entry in &commands[start..at] {
                            if let Command::Read { read, .. } = entry { trace.batch_read(read); }
                        }
                    }
                    start = at + 1;
                }
            }
        }
        self.running_ms.store(enginehook_contract::progress::now_ms(), Ordering::Relaxed);
        self.running.store(commands.len() as u64, Ordering::Relaxed);
        {
            timed!(super::BATCH_RUN);
            super::wave::run(&commands, &self.loaded).unwrap_or_else(|failed| failed.stop());
        }
        self.running.store(0, Ordering::Relaxed);
        super::com::release(&commands);
        commands.clear();
        let mut pending = self.pending.lock().unwrap_or_else(|e| e.into_inner());
        if pending.spares.len() < SPARES {
            pending.spares.push(commands);
        }
        // The batch completed: its entries' room is free for a waiting enqueue.
        pending.in_flight -= entries;
        drop(pending);
        enginehook_telemetry::hitch::released(std::ptr::from_ref(self) as usize);
        self.room.notify_all();
    }
}

#[cfg(test)]
impl Queue {
    /// Waits until every batch submitted so far ran (tests: `Submit` returns
    /// before its batch runs).
    pub(super) fn ran_all(&self) {
        if let Some(worker) = self.worker.get() {
            worker.wait(worker.submitted());
        }
    }
}

/// Command vectors kept for reuse per queue: one per batch in flight in the
/// steady state.
const SPARES: usize = 4;

#[cfg(test)]
#[path = "tests_worker.rs"]
mod tests;
