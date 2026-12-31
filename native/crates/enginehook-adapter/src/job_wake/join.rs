//! VINT, 2026-12-31. Optional measuring-build trial. A join may borrow a
//! worker only while its existing sleep seam is inside wait(event). Never
//! follow a pointer obtained from the observer. The observer's addresses
//! only check that the live worker still belongs to the sampled pool.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use super::{Worker, WORKERS, SIGNAL, WAIT, off, signal_event};

static TRIAL: AtomicBool = AtomicBool::new(false);
static WAITERS: [[Slot; WORKERS]; 2] = [const { [const { Slot(Mutex::new(0)) }; WORKERS] }; 2];

/// Called after the known image and both worker seams have been checked.
/// Register sleepers on both sides of the trial so A and B pay the same cost.
pub fn start() {
    if enginehook_telemetry::ab::names("join-wake") && WAIT.load(Ordering::Acquire) != 0 && SIGNAL.load(Ordering::Acquire) != 0 {
        TRIAL.store(true, Ordering::Release);
    }
}

/// Pointer to a borrowed Worker, valid only while holding this lock.
struct Slot(Mutex<usize>);

impl Slot {
    fn during(&self, worker: &Worker<'_>, wait: impl FnOnce()) {
        struct Clear<'a>(&'a Slot);
        impl Drop for Clear<'_> {
            fn drop(&mut self) {
                *self.0.0.lock().unwrap_or_else(|e| e.into_inner()) = 0;
            }
        }

        // Never hold the lock across the OS wait. A probe already holding
        // the lock, or a bad slot, simply misses this optional opportunity.
        {
            let Ok(mut slot) = self.0.try_lock() else { return wait() };
            if *slot != 0 {
                drop(slot);
                return wait();
            }
            *slot = std::ptr::from_ref(worker) as usize;
        }
        // Clear even on unwind, before the worker's borrow can end.
        let _clear = Clear(self);
        wait();
    }

    /// None means no claim. A simultaneous normal wake can take the mark
    /// after our flag claim and perform the signal itself (Some(false)).
    fn claim(&self, queue: usize, index: usize, running: usize, flag: usize, signal: impl Fn(usize)) -> Option<bool> {
        let slot = self.0.try_lock().ok()?;
        if *slot == 0 {
            return None;
        }
        // SAFETY: during() publishes only its borrowed Worker. Its Clear
        // must regain this mutex before that borrow or the wait seam ends.
        // The only mutable fields used across threads are existing atomics.
        let worker = unsafe { &*(*slot as *const Worker<'_>) };
        if worker.queue as usize != queue || worker.index as usize != index
            || std::ptr::from_ref(worker.flag) as usize != flag
            || std::ptr::from_ref(worker.running) as usize != running
            || matches!(worker.event, 0 | usize::MAX)
            || worker.running.load(Ordering::Acquire) != 1 || worker.mark.load(Ordering::Acquire) != 1
        {
            return None;
        }
        worker.flag.compare_exchange(0, 1, Ordering::SeqCst, Ordering::Relaxed).ok()?;
        Some(worker.wake(signal))
    }
}

pub(super) fn sleeping(worker: &Worker<'_>, wait: impl FnOnce()) {
    if TRIAL.load(Ordering::Acquire)
        && let Some(queue) = WAITERS.get(worker.queue as usize)
        && let Some(slot) = queue.get(worker.index as usize)
    {
        return slot.during(worker, wait);
    }
    wait();
}

/// Take no more flags than queued jobs and no more than the sampled idle
/// marked workers. Never wait for a worker to enter or leave its OS wait.
pub fn assist(queue: usize, pool: usize, workers: usize, eligible: u8, limit: u8) -> u8 {
    if !TRIAL.load(Ordering::Acquire) || u32::from(limit) > eligible.count_ones() {
        return 0;
    }
    let Some(slots) = WAITERS.get(queue) else { return 0 };
    let Some(running) = pool.checked_add(off::QUEUE_RUNNING) else { return 0 };
    let (mut claims, mut signals) = (0, 0);
    for (i, slot) in slots.iter().enumerate() {
        if claims == limit { break; }
        if eligible & (1 << i) == 0 { continue; }
        let Some(flag) = workers.checked_add(i * 0x40 + off::FLAG) else { break };
        if let Some(sent) = slot.claim(queue, i, running, flag, signal_event) {
            claims += 1;
            signals += u8::from(sent);
        }
    }
    signals
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicU32;

    #[test]
    fn only_an_idle_marked_live_worker_in_the_sampled_pool_can_be_signalled() {
        let slot = Slot(Mutex::new(0));
        let (flag, running, mark) = (AtomicU32::new(0), AtomicU32::new(1), AtomicU32::new(0));
        let worker = Worker { flag: &flag, running: &running, mark: &mark, event: 7, queue: 1, index: 2 };
        let expected = std::ptr::from_ref(&flag) as usize;
        let signals = AtomicU32::new(0);
        let claim = |addr| slot.claim(1, 2, std::ptr::from_ref(&running) as usize, addr, |event| {
            assert_eq!(event, 7);
            signals.fetch_add(1, Ordering::Relaxed);
        });
        slot.during(&worker, || {
            assert_eq!(claim(expected), None, "no sleep mark");
            mark.store(1, Ordering::Relaxed);
            assert_eq!(claim(expected + 64), None, "different worker");
            running.store(0, Ordering::Relaxed);
            assert_eq!(claim(expected), None, "stopping");
            running.store(1, Ordering::Relaxed);
            flag.store(1, Ordering::Relaxed);
            assert_eq!(claim(expected), None, "busy");
            assert_eq!(mark.load(Ordering::Relaxed), 1);
            flag.store(0, Ordering::Relaxed);
            assert_eq!(claim(expected), Some(true));
            assert_eq!(mark.load(Ordering::Relaxed), 0);
            assert_eq!(flag.load(Ordering::Relaxed), 1);
            assert_eq!(claim(expected), None);
        });
        flag.store(0, Ordering::Relaxed);
        mark.store(1, Ordering::Relaxed);
        assert_eq!(claim(expected), None, "borrow ended");
        assert_eq!(signals.load(Ordering::Relaxed), 1);
    }
}
