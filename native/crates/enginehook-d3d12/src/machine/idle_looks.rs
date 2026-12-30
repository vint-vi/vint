//! Time that threads without work spend awake, looking for the next job
//! before they sleep. Windows counts it as processor time; the performance
//! panel takes it out, so that a thread which only waits is not called busy.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::time::Duration;

use windows::Win32::System::Threading::GetCurrentThreadId;

/// One thread's sum, on a cache line of its own: only that thread writes it.
#[repr(align(64))]
struct Looked {
    thread: AtomicU32,
    /// In 100 ns, as Windows' thread times.
    time: AtomicU64,
}

const THREADS: usize = 8;
static LOOKED: [Looked; THREADS] = [const { Looked { thread: AtomicU32::new(0), time: AtomicU64::new(0) } }; THREADS];
/// Whether somebody reads the sums.
static READ: AtomicBool = AtomicBool::new(false);

/// Whether the sums are read now; else no thread needs to take the time.
#[inline]
pub fn read() -> bool {
    READ.load(Ordering::Relaxed)
}

pub(crate) fn set_read(on: bool) {
    READ.store(on, Ordering::Relaxed);
}

/// The calling thread, the only one that uses `slot`, looked for `time`.
pub fn add(slot: usize, time: Duration) {
    let Some(looked) = LOOKED.get(slot) else { return };
    // SAFETY: no arguments, no state.
    looked.thread.store(unsafe { GetCurrentThreadId() }, Ordering::Relaxed);
    let sum = looked.time.load(Ordering::Relaxed) + time.as_nanos() as u64 / 100;
    looked.time.store(sum, Ordering::Relaxed);
}

/// What `thread` looked in all, in 100 ns.
pub(crate) fn of(thread: u32) -> u64 {
    LOOKED.iter().filter(|l| l.thread.load(Ordering::Relaxed) == thread).map(|l| l.time.load(Ordering::Relaxed)).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thread_reads_its_own_sum() {
        let slot = THREADS - 1;
        let id = std::thread::spawn(move || {
            add(slot, Duration::from_micros(30));
            add(slot, Duration::from_micros(20));
            add(THREADS, Duration::from_micros(5));
            // SAFETY: no arguments, no state.
            unsafe { GetCurrentThreadId() }
        });
        assert_eq!(of(id.join().unwrap()), 500);
    }
}
