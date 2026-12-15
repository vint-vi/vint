//! Throttle process-wide stack samples from the flight reporter.
use std::time::Duration;

#[derive(Default)]
pub(crate) struct Watch {
    frame: u64,
    changed: Duration,
    previous: Duration,
    here: u8,
    total: u8,
}

impl Watch {
    /// Observe the main-thread callback count on the reporter's monotonic
    /// clock. The delay is a lower bound on the time without a callback.
    pub(crate) fn poll(&mut self, frame: u64, now: Duration) -> Option<(u8, Duration)> {
        if frame != self.frame {
            self.frame = frame;
            self.changed = now;
            self.previous = now;
            self.here = 0;
        }
        if frame == 0
            || self.total >= 8
            || self.here >= 2
            || now.saturating_sub(self.previous) < Duration::from_millis(500)
        {
            return None;
        }
        self.here += 1;
        self.total += 1;
        self.previous = now;
        Some((self.total, now - self.changed))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(t: u64) -> Duration {
        Duration::from_millis(t)
    }

    #[test]
    fn excludes_startup_and_restarts_the_delay_when_frames_advance() {
        let mut w = Watch::default();
        assert_eq!(w.poll(0, ms(0)), None);
        assert_eq!(w.poll(0, ms(9000)), None);
        assert_eq!(w.poll(1, ms(9100)), None);
        assert_eq!(w.poll(1, ms(9599)), None);
        assert_eq!(w.poll(2, ms(9600)), None);
        assert_eq!(w.poll(2, ms(10_099)), None);
        assert_eq!(w.poll(2, ms(10_100)), Some((1, ms(500))));
        assert_eq!(w.poll(3, ms(12_000)), None);
        assert_eq!(w.poll(3, ms(12_500)), Some((2, ms(500))));
    }

    #[test]
    fn late_observer_never_takes_back_to_back_samples_or_a_third_one() {
        let mut w = Watch::default();
        assert_eq!(w.poll(87, ms(0)), None);
        assert_eq!(w.poll(87, ms(2400)), Some((1, ms(2400))));
        assert_eq!(w.poll(87, ms(2899)), None);
        assert_eq!(w.poll(87, ms(2900)), Some((2, ms(2900))));
        assert_eq!(w.poll(87, ms(12_750)), None);
        assert_eq!(w.poll(88, ms(13_000)), None);
        assert_eq!(w.poll(88, ms(13_550)), Some((3, ms(550))));
    }

    #[test]
    fn caps_the_number_of_dumps_across_stalls() {
        let mut w = Watch::default();
        let mut taken = Vec::new();
        for frame in 1..=12 {
            for delta in [0, 500, 1000, 1500] {
                if let Some((n, _)) = w.poll(frame, ms(frame * 2000 + delta)) {
                    taken.push((frame, n));
                }
            }
        }
        assert_eq!(
            taken,
            [
                (1, 1),
                (1, 2),
                (2, 3),
                (2, 4),
                (3, 5),
                (3, 6),
                (4, 7),
                (4, 8)
            ]
        );
    }
}
