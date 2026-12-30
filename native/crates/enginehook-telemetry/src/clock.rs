//! The timer's clock: the TSC on x86-64 (a few cycles, no syscall), converted
//! to time on the reporter thread from the measured TSC rate.

#[cfg(target_arch = "x86_64")]
#[inline(always)]
pub fn ticks() -> u64 {
    // SAFETY: `rdtsc` has no preconditions on x86-64.
    unsafe { core::arch::x86_64::_rdtsc() }
}

#[cfg(not(target_arch = "x86_64"))]
#[inline(always)]
pub fn ticks() -> u64 {
    use std::sync::OnceLock;
    use std::time::Instant;
    static BASE: OnceLock<Instant> = OnceLock::new();
    BASE.get_or_init(Instant::now).elapsed().as_nanos() as u64
}

/// The ticks from `from` to `to`; 0 when the clock of the processor that read
/// `to` is behind the other's.
#[inline(always)]
pub fn elapsed(from: u64, to: u64) -> u64 {
    to.saturating_sub(from)
}

/// Ticks per nanosecond between two (instant, ticks) readings.
pub fn rate(from: (std::time::Instant, u64), to: (std::time::Instant, u64)) -> f64 {
    let ns = to.0.duration_since(from.0).as_nanos() as f64;
    let t = elapsed(from.1, to.1) as f64;
    if ns > 0.0 && t > 0.0 { t / ns } else { 1.0 }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_clock_that_is_behind_gives_no_time() {
        assert_eq!(super::elapsed(100, 130), 30);
        assert_eq!(super::elapsed(130, 100), 0);
    }
}
