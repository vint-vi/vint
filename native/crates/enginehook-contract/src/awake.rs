//! The clock a stall limit measures with: time the PC was awake.
//!
//! `std::time::Instant` keeps counting while the PC sleeps, and a wait's own
//! timeout (`WaitForSingleObject`, `Sleep`) does not. A limit measured with
//! `Instant` is therefore already over at the first look after a sleep, and
//! ends a healthy session. [`Awake`] reads `QueryUnbiasedInterruptTime`: the
//! time since boot without sleep and hibernation, in 100 ns units, stepping
//! with the timer interrupt (0.5 to 16 ms). For limits, not for profiling.

use std::time::Duration;

/// One reading of the awake clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Awake(u64);

impl Awake {
    /// Now.
    #[inline]
    pub fn now() -> Self {
        Awake(ticks())
    }

    /// Awake time since this reading.
    #[inline]
    pub fn elapsed(self) -> Duration {
        Self::now().since(self)
    }

    /// Awake time from `earlier` to this reading (zero when it is later).
    #[inline]
    pub fn since(self, earlier: Self) -> Duration {
        let ticks = self.0.saturating_sub(earlier.0);
        Duration::new(ticks / 10_000_000, (ticks % 10_000_000) as u32 * 100)
    }
}

#[cfg(windows)]
fn ticks() -> u64 {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn QueryUnbiasedInterruptTime(time: *mut u64) -> i32;
    }
    let mut time = 0;
    // SAFETY: a valid out pointer; the call fails only for a null one.
    unsafe { QueryUnbiasedInterruptTime(&mut time) };
    time
}

/// Off Windows only the device-free tests run.
#[cfg(not(windows))]
fn ticks() -> u64 {
    static EPOCH: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    (EPOCH.get_or_init(std::time::Instant::now).elapsed().as_nanos() / 100) as u64
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_counts_in_100_ns_units_and_never_goes_negative() {
        let (a, b) = (Awake(5), Awake(10_000_005 + 7));
        assert_eq!(b.since(a), Duration::new(1, 700));
        assert_eq!(a.since(b), Duration::ZERO);
    }

    /// While the PC stays awake it follows the ordinary clock.
    #[test]
    fn it_runs_while_the_pc_is_awake() {
        let (awake, real) = (Awake::now(), std::time::Instant::now());
        std::thread::sleep(Duration::from_millis(60));
        let (awake, real) = (awake.elapsed(), real.elapsed());
        assert!(awake >= Duration::from_millis(40), "{awake:?}");
        assert!(awake <= real + Duration::from_millis(40), "{awake:?} against {real:?}");
    }
}
