//! Recording-time counters behind the "cpu profile" log lines: off unless `VINT_CPU_PROFILE=1`.
//! Keep recording threads on different cache lines. Contended updates
//! inside the measured sections used to distort the timings of the binds.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

static ON: AtomicBool = AtomicBool::new(false);

/// Reads `VINT_CPU_PROFILE` once (at device creation).
pub(crate) fn init() {
    let on = std::env::var_os("VINT_CPU_PROFILE").is_some_and(|v| v == "1");
    ON.store(on, Ordering::Relaxed);
    if on {
        tracing::info!("cpu profile counters on (VINT_CPU_PROFILE=1)");
    }
}

#[inline(always)]
pub(crate) fn on() -> bool {
    ON.load(Ordering::Relaxed)
}

/// The time stamp counter while profiling, else 0.
#[inline(always)]
pub(crate) fn tsc() -> u64 {
    #[cfg(target_arch = "x86_64")]
    if on() {
        // SAFETY: a plain instruction.
        return unsafe { std::arch::x86_64::_rdtsc() };
    }
    0
}

// Give a thread its own slot once. Reusing a slot after wraparound is
// safe, though two active writers might share a cache line again.
const SLOTS: usize = 64;
static NEXT: AtomicUsize = AtomicUsize::new(0);
thread_local! {
    static SLOT: usize = NEXT.fetch_add(1, Ordering::Relaxed) % SLOTS;
}

#[repr(align(64))]
struct Slot(AtomicU64);

pub(crate) struct Counter([Slot; SLOTS]);

impl Counter {
    pub(crate) const fn new() -> Self {
        Self([const { Slot(AtomicU64::new(0)) }; SLOTS])
    }

    #[inline(always)]
    pub(crate) fn add(&self, v: u64) {
        if on() {
            self.record(v);
        }
    }

    #[inline(always)]
    fn record(&self, v: u64) {
        SLOT.with(|&i| self.0[i].0.fetch_add(v, Ordering::Relaxed));
    }

    /// Reporting is best effort at the interval boundary. An add racing a
    /// snapshot is counted exactly once, in this period or in the next.
    pub(crate) fn take(&self) -> u64 {
        self.0.iter().fold(0u64, |total, slot| {
            total.wrapping_add(slot.0.swap(0, Ordering::Relaxed))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn profile_drains_all_writers_even_during_report_and_slot_reuse() {
        let c = Counter::new();
        let mut seen = 0;
        assert_eq!(std::mem::size_of::<Slot>(), 64);
        std::thread::scope(|scope| {
            for i in 1..=SLOTS + 5 {
                let counter = &c;
                scope.spawn(move || {
                    for _ in 0..512 {
                        counter.record(i as u64);
                    }
                });
                seen += c.take();
            }
        });
        seen += c.take();
        assert_eq!(seen, 512 * (1..=(SLOTS + 5) as u64).sum::<u64>());
        assert_eq!(c.take(), 0);
    }
}
