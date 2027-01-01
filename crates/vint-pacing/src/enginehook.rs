// VINT, 2026-12-30. Extracted from EngineHook 3.2.0,
// native/crates/enginehook-d3d12/src/present/pacer.rs (GPL-3.0-or-later).
// See native/NOTICE and native/LICENSE.
//! EngineHook's fixed-rate frame limiter.

/// The deadline arithmetic, in nanoseconds on one monotonic clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Deadline {
    period: i64,
    /// The deadline of the frame just paced (`None` before the first).
    last: Option<i64>,
}

/// The answer of one [`Deadline::step`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Step {
    /// This frame's deadline.
    pub deadline: i64,
    /// Nanoseconds to wait from `now` (0 = none).
    pub wait: i64,
    /// Whether the schedule was restarted at `now`.
    pub resynced: bool,
}

impl Deadline {
    pub const fn new(period: i64) -> Self {
        Deadline { period, last: None }
    }

    /// [`Deadline::step`] at `period`: a new period restarts the schedule at
    /// `now` (the first frame at the new rate is not held, no burst).
    pub fn step_at(&mut self, now: i64, period: i64) -> Step {
        if period != self.period {
            self.period = period;
            self.last = None;
        }
        self.step(now)
    }

    /// The first frame is never held (it starts the schedule); then
    /// `deadline = last + period`, and a deadline already more than one
    /// period in the past restarts the schedule at `now` (no burst).
    pub fn step(&mut self, now: i64) -> Step {
        let (deadline, resynced) = match self.last {
            None => (now, false),
            Some(last) => {
                let next = last + self.period;
                if now - next > self.period {
                    (now, true)
                } else {
                    (next, false)
                }
            }
        };
        self.last = Some(deadline);
        Step {
            deadline,
            wait: (deadline - now).max(0),
            resynced,
        }
    }
}
