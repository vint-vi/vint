//! EngineHook's absolute-deadline policy on VINT's event clock. In play a
//! frame is held before input. A blocking flip consumes one such start. Where
//! the title produces flips alone (menus, loading or an absent input hook),
//! that same schedule runs at the flip instead. Polls and tokens stay in frame.
use std::sync::Mutex;
use std::time::{Duration, Instant};

use vint_pacing::enginehook::Deadline;

static LIMITER: Mutex<Option<Limiter>> = Mutex::new(None);

struct Limiter {
    start: Instant,
    interval: Duration,
    deadline: Deadline,
    due: u8,
}

impl Limiter {
    fn new(now: Instant, interval: Duration) -> Self {
        Self {
            start: now,
            interval,
            deadline: Deadline::new(interval.as_nanos() as i64),
            due: 0,
        }
    }

    fn reserve(&mut self, now: Instant, interval: Duration, input: bool) -> Duration {
        if self.interval != interval {
            *self = Self::new(now, interval);
        }
        // Peek before spending a credit. A pause of more than two periods
        // starts a fresh schedule even with unconsumed game frames.
        let elapsed = now.saturating_duration_since(self.start).as_nanos() as i64;
        let mut next = self.deadline;
        let step = next.step(elapsed);
        if !input && self.due != 0 && !step.resynced {
            self.due -= 1;
            return Duration::ZERO;
        }
        self.deadline = next;
        if step.resynced {
            self.due = 0;
        }
        if input {
            // As in the native limiter, never bank more than three flips.
            self.due = (self.due + 1).min(3);
        }
        Duration::from_nanos(step.wait as u64)
    }
}

pub(crate) fn reset() {
    *LIMITER.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

fn reserve(interval: Duration, input: bool) -> Duration {
    let mut limiter = LIMITER.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    limiter
        .get_or_insert_with(|| Limiter::new(now, interval))
        .reserve(now, interval, input)
}

/// Keep the driver's input update after our hold. Its optional pair-rate
/// limiter runs only in the Smooth modes, never alongside this one.
pub fn before_input() {
    if !crate::pacing::enginehook() {
        return;
    }
    if !matches!(super::cap_interval(), super::Cap::Rate(_)) {
        reset();
        return;
    }
    let asked = super::clock().as_ref().map_or(super::SIXTIETH, |c| c.asked);
    let wait = reserve(super::render_interval(asked), true);
    super::pace_sleep(wait);
}

pub(super) fn flip(kind: u32, timeout_ms: u32) -> Option<Duration> {
    // The title's back-buffer reuse wait. Never consume a credit on a
    // timed wait that can fail, or on a poll that just makes a token.
    if kind != 2 || timeout_ms != u32::MAX || !crate::pacing::enginehook() {
        return None;
    }
    if !matches!(super::cap_interval(), super::Cap::Rate(_)) {
        reset();
        return None;
    }
    Some(reserve(super::clock_interval(), false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn input_and_flip_only_frames_share_one_deadline() {
        let start = Instant::now();
        let ms = Duration::from_millis;
        let mut limiter = Limiter::new(start, ms(20));
        assert_eq!(limiter.reserve(start, ms(20), true), ms(0));
        assert_eq!(limiter.reserve(start + ms(4), ms(20), false), ms(0));
        assert_eq!(limiter.reserve(start + ms(6), ms(20), true), ms(14));
        assert_eq!(limiter.reserve(start + ms(24), ms(20), false), ms(0));
        assert_eq!(limiter.reserve(start + ms(27), ms(20), false), ms(13));
        assert_eq!(limiter.reserve(start + ms(100), ms(20), false), ms(0));
        assert_eq!(limiter.reserve(start + ms(102), ms(20), false), ms(18));
    }

    #[test]
    fn after_a_pause_stale_starts_do_not_release_menu_frames() {
        let start = Instant::now();
        let ms = Duration::from_millis;
        let mut limiter = Limiter::new(start, ms(20));
        for tick in 0..3 {
            limiter.reserve(start + ms(20 * tick), ms(20), true);
        }
        assert_eq!(limiter.reserve(start + ms(5000), ms(20), false), ms(0));
        assert_eq!(limiter.due, 0);
        assert_eq!(limiter.reserve(start + ms(5001), ms(20), false), ms(19));
    }

    #[test]
    fn bounded_credits_and_rate_changes_do_not_release_bursts() {
        let start = Instant::now();
        let ms = Duration::from_millis;
        let mut limiter = Limiter::new(start, ms(20));
        for tick in 0..8 {
            limiter.reserve(start + ms(20 * tick), ms(20), true);
        }
        assert_eq!(limiter.due, 3);
        assert_eq!(limiter.reserve(start + ms(141), ms(10), false), ms(0));
        assert_eq!(limiter.due, 0);
        assert_eq!(limiter.reserve(start + ms(143), ms(10), false), ms(8));
    }
}
