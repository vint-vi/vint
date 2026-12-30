//! Smooth+ deadlines follow simulation starts and completed pictures.
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const SAMPLES: usize = 30;
const STALL: Duration = Duration::from_millis(250);
/// The longest a picture is held after it is ready.
pub const HOLD: Duration = Duration::from_millis(20);

/// The reserve: how long after its start a frame is shown.
#[derive(Default)]
pub struct Clock {
    /// Recent times from a frame's start to the card finishing it.
    work: VecDeque<Duration>,
    reserve: Option<Duration>,
    period: Duration,
    last: Option<Instant>,
}

impl Clock {
    /// The current reserve measured from the simulated frame's start.
    pub fn current_reserve(&self) -> Option<Duration> {
        self.reserve
    }

    /// When to show a picture that the card finished at `ready`. `blocked` is
    /// what our own queue held this frame up by: it is not the game's work
    /// and must not feed back into the reserve. None after a stall: show it
    /// now.
    pub fn due(
        &mut self,
        start: Instant,
        ready: Instant,
        blocked: Duration,
    ) -> Option<Instant> {
        let work = ready.saturating_duration_since(start);
        let Some(last) = self.last.replace(start) else {
            self.learn(work.saturating_sub(blocked));
            return None;
        };
        let step = start.saturating_duration_since(last);
        if step.is_zero() || step > STALL || work > STALL {
            *self = Self {
                last: Some(start),
                ..Self::default()
            };
            return None;
        }
        let sample = step.clamp(Duration::from_millis(4), Duration::from_millis(100));
        self.period = if self.period.is_zero() {
            sample
        } else {
            (self.period * 7 + sample.clamp(self.period / 2, self.period * 3 / 2)) / 8
        };
        let reserve = self.reserve();
        self.learn(work.saturating_sub(blocked));
        let latest = ready + (self.period * 3 / 4).min(HOLD);
        Some((start + reserve).clamp(ready, latest))
    }

    fn learn(&mut self, work: Duration) {
        if self.work.len() == SAMPLES {
            self.work.pop_front();
        }
        self.work.push_back(work);
    }

    /// Covers all but the slowest frames, and moves slowly: a change of the
    /// reserve is itself a motion error.
    fn reserve(&mut self) -> Duration {
        let mut sorted: Vec<_> = self.work.iter().copied().collect();
        sorted.sort_unstable();
        let Some(&median) = sorted.get(sorted.len() / 2) else {
            return Duration::ZERO;
        };
        let high = sorted[(sorted.len() * 19 / 20).min(sorted.len() - 1)];
        let goal = high.min(median + Duration::from_millis(16));
        let next = self.reserve.map_or(goal, |now| {
            goal.clamp(now.saturating_sub(goal * 3 / 100), now + goal * 6 / 100)
        });
        self.reserve = Some(next);
        next
    }
}
