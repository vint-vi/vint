//! The monitor the picture is shown on: one fact with a version, shared by
//! everything that depends on it (the frame limiter, the menus' values, the
//! refresh rate the title is told, the performance panel).
//!
//! One writer, the backend's watch (`enginehook_d3d12::present::monitor`),
//! which asks Windows again when the window went to another monitor or the
//! monitor's own state changed. The launcher, which has no game window,
//! publishes the main monitor. Readers never ask Windows.
//!
//! The version rises only when the fact really changed, so a reader that
//! keeps something computed from it compares one number. Whether the monitor
//! has a variable refresh rate is not here: Windows has no answer for it, it
//! is the player's own choice (`present`).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

use crate::hdr;

/// A refresh rate as Windows states it: a fraction, so 59.94 Hz is
/// 60000/1001 and not 59.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rate {
    pub numerator: u32,
    pub denominator: u32,
}

impl Rate {
    /// The rate of a fraction; `None` for one with a zero part, and for the
    /// 0/1 and 1/1 that stand for "the hardware's default".
    pub const fn of(numerator: u32, denominator: u32) -> Option<Rate> {
        if denominator == 0 || numerator <= denominator { None } else { Some(Rate { numerator, denominator }) }
    }

    /// Pictures a second.
    pub fn hz(self) -> f64 {
        f64::from(self.numerator) / f64::from(self.denominator)
    }

    /// The nearest whole rate.
    pub const fn rounded(self) -> u32 {
        ((self.numerator as u64 * 2 + self.denominator as u64) / (self.denominator as u64 * 2)) as u32
    }

    /// The time of one refresh in nanoseconds.
    pub const fn period_ns(self) -> i64 {
        (self.denominator as u64 as u128 * 1_000_000_000 / self.numerator as u128) as i64
    }
}

/// What Windows says of the monitor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Monitor {
    /// Its size in real pixels.
    pub size: (u32, u32),
    /// Its refresh rate; `None` when Windows names none.
    pub rate: Option<Rate>,
    /// Its figures while HDR is on in Windows.
    pub hdr: Option<hdr::Screen>,
}

/// The fact and its version, 0 before the first [`Fact::publish`].
struct Fact {
    now: Mutex<(u64, Option<Monitor>)>,
    /// The rate again, numerator high and denominator low, 0 for none: what
    /// the frame path reads.
    rate: AtomicU64,
}

impl Fact {
    const fn new() -> Self {
        Fact { now: Mutex::new((0, None)), rate: AtomicU64::new(0) }
    }

    fn publish(&self, monitor: Monitor) -> Option<u64> {
        let mut now = self.now.lock().unwrap_or_else(PoisonError::into_inner);
        if now.1 == Some(monitor) {
            return None;
        }
        *now = (now.0 + 1, Some(monitor));
        let rate = monitor.rate.map_or(0, |rate| u64::from(rate.numerator) << 32 | u64::from(rate.denominator));
        self.rate.store(rate, Ordering::Release);
        Some(now.0)
    }

    fn now(&self) -> Option<Monitor> {
        self.now.lock().unwrap_or_else(PoisonError::into_inner).1
    }

    fn rate(&self) -> Option<Rate> {
        let packed = self.rate.load(Ordering::Acquire);
        Rate::of((packed >> 32) as u32, packed as u32)
    }
}

static FACT: Fact = Fact::new();

/// Makes `monitor` the fact. Answers the new version when it differs from the
/// one before, `None` when nothing changed.
pub fn publish(monitor: Monitor) -> Option<u64> {
    FACT.publish(monitor)
}

/// The monitor now; `None` before the first [`publish`].
pub fn now() -> Option<Monitor> {
    FACT.now()
}

/// The monitor's refresh rate now (one atomic load).
pub fn rate() -> Option<Rate> {
    FACT.rate()
}

#[cfg(test)]
mod tests {
    use super::*;

    const NTSC: Rate = Rate { numerator: 60_000, denominator: 1001 };

    #[test]
    fn a_rate_is_a_fraction() {
        for (numerator, denominator) in [(60, 0), (0, 1), (1, 1), (0, 0)] {
            assert_eq!(Rate::of(numerator, denominator), None, "{numerator}/{denominator}");
        }
        assert_eq!(Rate::of(60_000, 1001), Some(NTSC));
        assert_eq!((NTSC.rounded(), NTSC.period_ns()), (60, 16_683_333));
        assert!((NTSC.hz() - 59.94).abs() < 0.001);
        let r144 = Rate { numerator: 143_981, denominator: 1000 };
        assert_eq!((r144.rounded(), r144.period_ns()), (144, 6_945_360));
        // The largest parts do not overflow.
        let large = Rate { numerator: u32::MAX, denominator: u32::MAX - 1 };
        assert_eq!((large.rounded(), large.period_ns()), (1, 999_999_999));
    }

    #[test]
    fn the_version_rises_only_when_the_fact_changed() {
        let fact = Fact::new();
        assert_eq!((fact.now(), fact.rate()), (None, None));
        let first = Monitor { size: (2560, 1440), rate: Some(NTSC), hdr: None };
        assert_eq!(fact.publish(first), Some(1));
        assert_eq!(fact.publish(first), None, "the same again");
        assert_eq!((fact.now(), fact.rate()), (Some(first), Some(NTSC)));
        // Only the HDR state.
        let hdr = Monitor { hdr: hdr::Screen::of(0.01, 1000.0, 600.0, 240.0), ..first };
        assert_eq!(fact.publish(hdr), Some(2));
        // A monitor whose rate Windows does not name.
        assert_eq!(fact.publish(Monitor { rate: None, ..hdr }), Some(3));
        assert_eq!(fact.rate(), None);
    }
}
