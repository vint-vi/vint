//! The storage worker: the queue entries that did not fit when a load or a
//! batch close asked (`entries.rs`) wait here, in order, and this thread
//! enqueues them once DirectStorage freed their slots. It never blocks in an
//! enqueue either (it enqueues only what fits) and never holds the queue lock
//! while it waits, so a caller of `load` (the title's streaming thread, under
//! the engine's page lock) never waits on it.
//!
//! Order: while anything is deferred every later entry is deferred too, so a
//! batch's signal is always enqueued after every request of that batch and
//! of every earlier batch. The fence stays the only readiness proof: a
//! deferred load answered its value at once and that value is signalled only
//! after its request entered the queue.

use std::sync::Arc;
use std::time::{Duration, Instant};

use enginehook_telemetry::count;
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::core::Interface;

use super::entries::{Need, wait_target};
use super::ffi::{self, IDStorageFile, IDStorageQueue};
use super::lane::{Lane, Ordered};

/// One deferred queue entry. A request holds its own references to the file
/// and the destination until it is enqueued (the queue takes its own then).
pub(super) enum Op {
    Request { request: ffi::Request, _file: Option<IDStorageFile>, _resource: ID3D12Resource },
    Close(Close),
}

/// What ends a batch in the queue: its status entry and its fence value.
#[derive(Clone, Copy)]
pub(super) struct Close {
    pub(super) slot: u32,
    pub(super) value: u64,
    /// The end of a second try, on the fence of its own (`again.rs`).
    pub(super) again: bool,
}

impl Op {
    fn need(&self) -> Need {
        match self {
            Op::Request { .. } => Need::Request,
            Op::Close(_) => Need::Close,
        }
    }
}

/// The queue's empty slots (`DSTORAGE_QUEUE_INFO::EmptySlotCount`).
pub(super) fn empty_slots(queue: &IDStorageQueue) -> u32 {
    // SAFETY: an all-zero `DSTORAGE_QUEUE_INFO` (plain integers and pointers).
    let mut info: ffi::QueueInfo = unsafe { std::mem::zeroed() };
    // SAFETY: a live queue and a record of the header's layout.
    unsafe { queue.Query(&mut info) };
    u32::from(info.empty_slots)
}

/// An enqueue that took longer than this is a stall note.
const STALL_NOTE: Duration = Duration::from_millis(1);

/// Runs one enqueue call, timed (`storage/enqueue-time`); a call that blocked
/// is counted (`storage/enqueue-stall`) and noted.
pub(super) fn enqueue(what: &'static str, call: impl FnOnce()) {
    let start = Instant::now();
    enginehook_telemetry::timed!(super::STORAGE_ENQUEUE_TIME, call());
    let took = start.elapsed();
    if took >= STALL_NOTE {
        count!(super::STORAGE_ENQUEUE_STALL);
        enginehook_telemetry::every!(64, tracing::warn!(what, took_us = took.as_micros() as u64, "DirectStorage enqueue blocked"));
    }
}

/// Enqueues a request (it fits: never blocks).
pub(super) fn enqueue_request(queue: &IDStorageQueue, request: &ffi::Request) {
    // SAFETY: a request whose file and resource outlive the call (the queue
    // takes its own references at enqueue); a live queue.
    let _doing = enginehook_telemetry::doing::enter(enginehook_telemetry::doing::Doing::Storage);
    enqueue("request", || unsafe { queue.EnqueueRequest(request) });
}

/// Enqueues a batch close: its status entry, then the fence signal.
pub(super) fn enqueue_close(lane: &Lane, queue: &IDStorageQueue, Close { slot, value, again }: Close) {
    enginehook_telemetry::count!(crate::queue::SIGNAL_STORAGE);
    #[cfg(feature = "telemetry")]
    crate::measure::sync_trace::call(None, format_args!("EnqueueSignal(storage, {value})"));
    let fence = if again { &lane.again.fence } else { &lane.fence };
    // SAFETY: a status entry no unproven batch holds (the ledger opened it, or
    // it is the second try's, one at a time);
    // a live fence; a live queue.
    enqueue("close", || unsafe {
        queue.EnqueueStatus(lane.status.as_raw(), slot);
        queue.EnqueueSignal(fence.as_raw(), value);
    });
}

impl Lane {
    /// Enqueues the deferred entries that fit, in order.
    fn drain_locked(&self, ordered: &mut Ordered) {
        while let Some(need) = ordered.backlog.front().map(Op::need) {
            let queue = &ordered.queue;
            if !ordered.room.take(need, || empty_slots(queue)) {
                break;
            }
            match ordered.backlog.pop_front() {
                Some(Op::Request { request, .. }) => enqueue_request(&ordered.queue, &request),
                Some(Op::Close(close)) => {
                    enqueue_close(self, &ordered.queue, close);
                    ordered.ended(close);
                }
                None => break,
            }
            self.unsubmitted.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        }
    }
}

/// The worker's loop: sleeps until something is deferred, enqueues what
/// fits, submits, and waits (lock released) for DirectStorage to free slots,
/// as long as the disk takes ([`super::lane::wait_passed`]). A removed device with
/// entries still waiting is the STRICT STOP `storage-fence-failed`. Ends once
/// stopping with nothing deferred.
pub(super) fn run(lane: Arc<Lane>) {
    let mut ordered = lane.lock();
    loop {
        while ordered.backlog.is_empty() {
            if ordered.stopping {
                return;
            }
            ordered = lane.wake.wait(ordered).unwrap_or_else(|p| p.into_inner());
        }
        lane.drain_locked(&mut ordered);
        lane.submit_locked(&ordered);
        if ordered.backlog.is_empty() {
            continue;
        }
        let waiting = ordered.backlog.len();
        let signalled = ordered.signalled;
        drop(ordered);
        // SAFETY: a live fence.
        let completed = unsafe { lane.fence.GetCompletedValue() };
        if completed == u64::MAX {
            device_removed(waiting, signalled);
        }
        count!(super::STORAGE_WORKER_WAIT);
        // A completed batch frees its slots. With only an unsignalled batch in
        // flight there is no value to wait on, and with an event the host
        // refused there is no wake: the slots are asked again a tick later.
        let woken = wait_target(signalled, completed).is_some_and(|value| super::lane::wait_passed(&lane.fence, value).is_ok());
        if !woken {
            std::thread::sleep(Duration::from_millis(1));
        }
        ordered = lane.lock();
    }
}

/// The STRICT STOP of a removed device while entries wait for the queue.
#[cold]
#[inline(never)]
fn device_removed(waiting: usize, signalled: u64) -> ! {
    use enginehook_contract::refusal::{Value, stop_with};
    stop_with(
        "d3d12/storage",
        super::FENCE_FAILED,
        &[("deferred_entries", Value::U(waiting as u64)), ("signalled", Value::U(signalled))],
    )
}
