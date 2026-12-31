//! Seam `policy/job-worker-wake`: a job worker of the title that runs out of
//! jobs looks at its awake flag for a while ([`LOOKS`]) before it sleeps in Windows, so
//! the next job costs a store instead of two system calls.
//!
//! The title's protocol stays: the worker clears its flag, looks at its queue
//! once more, then sleeps; a waker picks the first workers whose flag is 0,
//! sets it to 1 and signals the worker's event. The flag alone says "awake".
//! What this seam adds is one mark per worker, "asleep in Windows", so that a
//! waker signals the event only for a worker that is.
//!
//! - Worker: flag seen -> run. Else mark, flag looked at again, event wait.
//! - Waker: flag = 1 (the title's store), mark taken with a locked swap (a
//!   full fence), event signalled only if the mark was set.
//!
//! Either the waker takes the mark or the worker sees the flag: no wake is
//! lost. The title's stop (`running = 0`, then every event signalled, no flag)
//! ends the wait too.

mod install;
// VINT, 2026-12-31. Optional join-wake trial on the existing sleep seam.
#[cfg(feature = "telemetry")]
pub mod join;
#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use enginehook_contract::refusal::{Refusal, Value, stop_with};
use enginehook_d3d12::machine::idle_looks;
use enginehook_telemetry::{count, counters};

pub use install::{audit, install, install_table};

/// Seam of the two calls.
pub const SEAM: &str = "policy/job-worker-wake";

counters! {
    // A worker saw its flag before it slept in Windows.
    pub CAUGHT = "job-wake/caught-awake";
    // A worker slept in Windows.
    pub SLEPT = "job-wake/slept";
    // A wake that had to signal the event.
    pub SIGNALLED = "job-wake/signalled";
}

/// A worker record whose queue or index is outside the title's tables.
const BAD_WORKER: Refusal = Refusal::new("job-worker-wake-record");

/// How long each queue-0 worker looks at its flag before it sleeps, in
/// microseconds, by its index. The title wakes the first sleeper in index
/// order, so the first workers get their next wake soonest and look longest;
/// the last ones, which idle for long, hardly look.
const LOOKS: [u32; WORKERS] = [200, 200, 100, 100, 50, 30, 20, 10];
/// Processors of the title's frame threads from which each of the eight
/// queue-0 workers has a core of its own; below, a waiting worker would hold up
/// other threads. All of a PC's processors where its cores are alike, else the
/// fast ones, which the frame threads cannot leave.
const SPIN_PROCESSORS: usize = 16;
/// The frame's job queue. Queue 1 idles for long, 2 and 3 are off the frame.
const FRAME_QUEUE: u32 = 0;

const QUEUES: usize = 4;
/// The build's most workers per queue.
const WORKERS: usize = 8;

/// The worker record (64 bytes, one cache line) and its queue.
mod off {
    pub const QUEUE: usize = 0x08;
    pub const FLAG: usize = 0x10;
    pub const EVENT: usize = 0x18;
    pub const INDEX: usize = 0x20;
    pub const QUEUE_ID: usize = 0x10;
    pub const QUEUE_RUNNING: usize = 0x20;
}

/// "Asleep in Windows", one per worker, each on its own cache line.
#[repr(align(64))]
struct Mark(AtomicU32);

static MARKS: [Mark; QUEUES * WORKERS] = [const { Mark(AtomicU32::new(0)) }; QUEUES * WORKERS];

/// VINT, 2026-12-30. Read-only snapshot for the main-thread join report.
/// A worker may be entering or leaving its wait. The observer never clears its mark.
#[cfg(feature = "telemetry")]
pub fn sleep_mask(queue: usize) -> u8 {
    let Some(marks) = MARKS.chunks_exact(WORKERS).nth(queue) else { return 0 };
    marks.iter().enumerate().fold(0, |bits, (i, mark)| {
        bits | (u8::from(mark.0.load(Ordering::Acquire) != 0) << i)
    })
}

/// The title's thunks (`WaitForSingleObject(h, INFINITE)`, `SetEvent(h)`),
/// set by `install` before any byte is patched.
static WAIT: AtomicUsize = AtomicUsize::new(0);
static SIGNAL: AtomicUsize = AtomicUsize::new(0);
/// Whether queue-0 workers look on this PC (false: they sleep at once).
static LOOKING: AtomicBool = AtomicBool::new(false);

/// Whether `processors` for the frame have room for looking workers.
fn looks_on(processors: usize) -> bool {
    processors >= SPIN_PROCESSORS
}

/// One worker, as its record names it.
#[derive(Clone, Copy)]
struct Worker<'a> {
    flag: &'a AtomicU32,
    running: &'a AtomicU32,
    mark: &'a AtomicU32,
    event: usize,
    queue: u32,
    index: u32,
}

impl Worker<'_> {
    /// # Safety
    /// `record` is a live worker record of the title.
    unsafe fn of(record: *const u8) -> Self {
        // SAFETY: by this function's contract; the queue outlives its workers.
        unsafe {
            let queue = record.add(off::QUEUE).cast::<*const u8>().read();
            let id = queue.add(off::QUEUE_ID).cast::<u32>().read();
            let index = record.add(off::INDEX).cast::<u32>().read();
            if id as usize >= QUEUES || index as usize >= WORKERS {
                stop_with(SEAM, BAD_WORKER, &[("queue", Value::U(id.into())), ("worker", Value::U(index.into()))]);
            }
            Self {
                flag: &*record.add(off::FLAG).cast(),
                running: &*queue.add(off::QUEUE_RUNNING).cast(),
                mark: &MARKS[id as usize * WORKERS + index as usize].0,
                event: record.add(off::EVENT).cast::<usize>().read(),
                queue: id,
                index,
            }
        }
    }

    /// How long this worker looks before it sleeps.
    fn look(self) -> Duration {
        if self.queue != FRAME_QUEUE || !LOOKING.load(Ordering::Relaxed) {
            return Duration::ZERO;
        }
        // A/B trial `job-spin-off` (measuring build): no look, straight to sleep.
        if enginehook_telemetry::ab_on!("job-spin-off", false) {
            return Duration::ZERO;
        }
        LOOKS.get(self.index as usize).map_or(Duration::ZERO, |us| Duration::from_micros((*us).into()))
    }

    /// Returns when the flag is set or the queue stopped.
    fn sleep(self, spin: Duration, wait: impl Fn(usize)) {
        if self.seen_within(spin) {
            count!(CAUGHT);
            return;
        }
        loop {
            self.mark.store(1, Ordering::SeqCst);
            if self.flag.load(Ordering::SeqCst) != 0 {
                // A waker that took the mark signals (or has): that signal is
                // this sleep's, it must not end the next one.
                if self.mark.swap(0, Ordering::SeqCst) == 0 {
                    wait(self.event);
                }
                return;
            }
            count!(SLEPT);
            wait(self.event);
            if self.flag.load(Ordering::SeqCst) != 0 || self.running.load(Ordering::SeqCst) == 0 {
                self.mark.store(0, Ordering::SeqCst);
                return;
            }
        }
    }

    fn seen_within(self, spin: Duration) -> bool {
        if self.flag.load(Ordering::Acquire) != 0 {
            return true;
        }
        if spin.is_zero() {
            return false;
        }
        let start = Instant::now();
        let seen = 'look: loop {
            for _ in 0..16 {
                std::hint::spin_loop();
                if self.flag.load(Ordering::Acquire) != 0 {
                    break 'look true;
                }
            }
            if start.elapsed() >= spin {
                break false;
            }
        };
        // The panel's "busiest thread" is about work. Only queue 0 looks, so
        // the index names one thread. No look is longer than `spin`: the clock
        // also counts the time another thread had this processor.
        if idle_looks::read() {
            idle_looks::add(self.index as usize, start.elapsed().min(spin));
        }
        seen
    }

    /// After the title set the flag.
    fn wake(self, signal: impl Fn(usize)) -> bool {
        if self.mark.swap(0, Ordering::SeqCst) == 0 {
            return false;
        }
        count!(SIGNALLED);
        signal(self.event);
        true
    }
}

/// In place of the worker's `WaitForSingleObject(record.event, INFINITE)`;
/// the caller ignores the result.
extern "system" fn sleep(record: *const u8) {
    // SAFETY: the worker loop passes its own record.
    let worker = unsafe { Worker::of(record) };
    // SAFETY: the title's thunk, set before the call was redirected.
    let wait = unsafe { std::mem::transmute::<usize, extern "system" fn(usize) -> u32>(WAIT.load(Ordering::Relaxed)) };
    worker.sleep(worker.look(), |event| {
        #[cfg(feature = "telemetry")]
        join::sleeping(&worker, || { wait(event); });
        #[cfg(not(feature = "telemetry"))]
        wait(event);
    });
}

/// In place of the waker's `SetEvent(record.event)`, with the address of the
/// record's flag; the caller ignores the result.
extern "system" fn wake(flag: *const u8) {
    // SAFETY: the waker passes the flag of a live record of its queue.
    let worker = unsafe { Worker::of(flag.sub(off::FLAG)) };
    worker.wake(signal_event);
}

fn signal_event(event: usize) {
    // SAFETY: the title's thunk, set before the call was redirected.
    let signal = unsafe { std::mem::transmute::<usize, extern "system" fn(usize) -> i32>(SIGNAL.load(Ordering::Relaxed)) };
    signal(event);
}
