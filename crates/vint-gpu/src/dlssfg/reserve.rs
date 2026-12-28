//! Optional headroom for a capped, synchronous FSR 2x proxy.
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering::Relaxed};
use std::time::{Duration, Instant};

static OVERRIDE: AtomicU8 = AtomicU8::new(0);
pub(super) static ACTIVE: AtomicBool = AtomicBool::new(false);

/// F10 may override the launcher preference while the game is running.
pub fn ask_reserve(value: Option<bool>) {
    OVERRIDE.store(value.map_or(0, |v| 1 + u8::from(v)), Relaxed);
}

pub(super) fn requested() -> bool {
    static LAUNCH: OnceLock<bool> = OnceLock::new();
    match OVERRIDE.load(Relaxed) {
        1 => false,
        2 => true,
        _ => *LAUNCH.get_or_init(|| std::env::var_os("VINT_FG_RESERVE").is_some_and(|v| v == "1")),
    }
}

/// None when off, otherwise whether the last accepted pair used this clock.
pub fn reserve_status() -> Option<bool> {
    requested().then(|| ACTIVE.load(Relaxed))
}

#[derive(Default)]
pub(super) struct Clock {
    next: Option<(Duration, Instant)>,
}

impl Clock {
    /// Anchor to renderer entry. A late frame goes straight through and
    /// becomes the next reference. An early one can only spend the reserve.
    pub(super) fn deadline(
        &mut self,
        arrival: Instant,
        enabled: bool,
        output: Option<Duration>,
    ) -> Option<Instant> {
        let prior = self.next.take();
        let step = output.filter(|_| enabled)?;
        let latest = arrival + Duration::from_millis(4).min(step);
        let at = prior
            .filter(|(old, _)| *old == step)
            .map_or(latest, |(_, due)| due.clamp(arrival, latest));
        self.next = Some((step, at + step * 2));
        Some(at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration as D;

    #[test]
    fn only_explicit_capped_proxy_frames_get_a_deadline() {
        let now = Instant::now();
        let period = D::from_millis(16);
        let mut c = Clock::default();
        assert_eq!(c.deadline(now, false, Some(period)), None);
        assert_eq!(c.deadline(now, true, None), None);
        assert_eq!(
            c.deadline(now, true, Some(period)),
            Some(now + D::from_millis(4))
        );
        // The 4 ms includes work already done. Never sleep another 4 ms
        // on top of it or at the second flip of a generated pair.
        assert_eq!(
            c.deadline(now + D::from_millis(34), true, Some(period)),
            Some(now + D::from_millis(36))
        );
        assert_eq!(
            c.deadline(now + D::from_millis(70), true, Some(period)),
            Some(now + D::from_millis(70))
        );
    }

    #[test]
    fn the_budget_resets_on_disable_pause_or_rate_change_and_never_accumulates() {
        let base = Instant::now();
        let mut c = Clock::default();
        let mut step = |ms, on, interval: Option<u64>| {
            let t = base + D::from_millis(ms);
            c.deadline(t, on, interval.map(D::from_millis))
                .map(|at| at.duration_since(t).as_millis())
        };
        assert_eq!(step(0, true, Some(16)), Some(4));
        assert_eq!(step(50, true, Some(16)), Some(0));
        assert_eq!(step(85, true, Some(16)), Some(0));
        assert_eq!(step(120, true, Some(10)), Some(4));
        assert_eq!(step(121, true, Some(10)), Some(4));
        assert_eq!(step(150, false, Some(10)), None);
        assert_eq!(step(199, true, Some(10)), Some(4));
        assert_eq!(step(230, true, None), None);
        assert_eq!(step(280, true, Some(10)), Some(4));
        assert_eq!(step(300, true, Some(1)), Some(1));
    }
}
