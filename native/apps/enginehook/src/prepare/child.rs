//! The preparation of a game that starts unprepared, in a process of its own:
//! `enginehook prewarm`, started here and followed over the launcher's pipes
//! ([`crate::launcher::session`]). What the driver touches while it compiles
//! ends with that process, and so does a crash of the driver.
//!
//! The child writes down each pipeline before it makes it and after
//! (`enginehook_d3d12::pipeline::Preparation`). When the driver crashes in it,
//! or answers nothing for [`Limits::still`], what it began and did not end says
//! where:
//!
//! - one pipeline: it is written down with what it did and the child starts again
//!   past it (`prepare-child-crashed`, `prepare-child-timeout`, one line each);
//! - several, as many workers compile at once: the child starts again, makes
//!   those first and one at a time, and the next crash names one;
//! - none: the crash is not a pipeline's, and starting again would only repeat
//!   it. The game stops by name with the child's own reason.
//!
//! A child that started a new driver cache ends too, before the first pipeline
//! (`Failure::starts_again`), and the next one fills it.
//!
//! After [`Limits::restarts`] the game stops by name; what was refused stays
//! written, so the next launch goes on from there.

use std::time::{Duration, Instant};

use enginehook_contract::refusal::Refusal;
use enginehook_d3d12::pipeline::Preparation;

use crate::launcher::child::Failure;
use crate::launcher::session::{Outcome, Session};

/// The driver crashed in the child while it made a pipeline.
const CRASHED: Refusal = Refusal::new("prepare-child-crashed");
/// The driver held the child in a pipeline.
const TIMEOUT: Refusal = Refusal::new("prepare-child-timeout");
/// The child was started again too often.
const RESTARTS: Refusal = Refusal::new("prepare-child-restarts");
/// The child ended with a reason of its own, or outside any pipeline.
const FAILED: Refusal = Refusal::new("prepare-child-failed");
/// Windows did not start the child.
const NOT_STARTED: Refusal = Refusal::new("prepare-child-not-started");

/// How often the child is looked at.
const TICK: Duration = Duration::from_millis(50);
/// The most a tick counts: the PC may have slept.
const TICK_AT_MOST: Duration = Duration::from_secs(1);

/// What a child may take.
pub(super) struct Limits {
    /// Without one pipeline begun or ended while some are in the making. The
    /// slowest compile seen took under half a minute.
    pub(super) still: Duration,
    /// To end after it was asked to: the item in hand is finished first.
    pub(super) leave: Duration,
    pub(super) restarts: u32,
}

pub(super) const LIMITS: Limits = Limits { still: Duration::from_secs(120), leave: Duration::from_secs(60), restarts: 10 };

/// The pipelines a child has in the making, as it writes them down.
pub(super) trait Entries {
    /// Grows with each pipeline begun or ended.
    fn written(&self) -> u64;
    /// What the child of process `pid` began and did not end.
    fn unfinished(&self, pid: u32) -> Vec<u128>;
    /// Leaves one that the child of process `pid` began out from now on: it `hung`
    /// in it, or crashed.
    fn refuse(&self, pid: u32, entry: u128, hung: bool);
}

impl Entries for Preparation {
    fn written(&self) -> u64 {
        self.attempts()
    }

    fn unfinished(&self, pid: u32) -> Vec<u128> {
        self.unfinished(pid)
    }

    fn refuse(&self, pid: u32, entry: u128, hung: bool) {
        self.refuse(pid, entry, hung);
    }
}

/// What the player asks meanwhile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Asked {
    Nothing,
    /// The rest of the pipelines is left for the next launch.
    Skip,
    Stop,
}

/// How the preparation ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum End {
    Prepared,
    /// The child is gone, as the player asked.
    Left(Asked),
}

/// Why the game cannot go on.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Broken {
    pub(super) refusal: Refusal,
    /// The child's own reason.
    pub(super) cause: String,
}

/// How one child ended.
enum Fate {
    Prepared,
    Left(Asked),
    Hung,
    Failed(Failure),
}

/// Prepares: starts children with `start` until one reaches the end, shows each
/// with `show`, and does what that answers.
pub(super) fn run(
    entries: &impl Entries,
    limits: &Limits,
    mut start: impl FnMut() -> std::io::Result<Session>,
    mut show: impl FnMut(&Session) -> Asked,
) -> Result<End, Broken> {
    for restarts in 0.. {
        let session = start().map_err(|error| Broken { refusal: NOT_STARTED, cause: error.to_string() })?;
        let (refusal, cause) = match follow(entries, limits, &session, &mut show) {
            Fate::Prepared => return Ok(End::Prepared),
            Fate::Left(asked) => return Ok(End::Left(asked)),
            Fate::Failed(failure) if failure.starts_again() && restarts < limits.restarts => {
                tracing::info!("preparation: a new driver cache, the child starts again");
                continue;
            }
            Fate::Hung => (TIMEOUT, format!("nothing in {} s", limits.still.as_secs())),
            Fate::Failed(failure) => {
                let cause = reason(&failure);
                (if failure.crashed() { CRASHED } else { FAILED }, cause)
            }
        };
        let making = entries.unfinished(session.pid());
        if refusal == FAILED || making.is_empty() {
            return Err(Broken { refusal: FAILED, cause });
        }
        let left_out = if let [one] = making[..] {
            entries.refuse(session.pid(), one, refusal == TIMEOUT);
            format!("{one:032x}")
        } else {
            "-".to_owned()
        };
        tracing::warn!(refusal = refusal.name(), %cause, making = making.len(), %left_out, restarts, "preparation: the driver ended or held the child while it made pipelines");
        if restarts >= limits.restarts {
            return Err(Broken { refusal: RESTARTS, cause });
        }
    }
    unreachable!("the restarts are bounded")
}

/// The child's own words, else its code.
fn reason(failure: &Failure) -> String {
    failure.line.clone().unwrap_or_else(|| if failure.code.is_empty() { "no reason".to_owned() } else { format!("code {}", failure.code) })
}

/// Follows one child to its end.
fn follow(entries: &impl Entries, limits: &Limits, session: &Session, show: &mut impl FnMut(&Session) -> Asked) -> Fate {
    let (mut written, mut still, mut leaving) = (entries.written(), Duration::ZERO, Duration::ZERO);
    let mut asked = Asked::Nothing;
    let mut hung = false;
    let mut last = Instant::now();
    loop {
        if let Some(outcome) = session.take_outcome() {
            return match outcome {
                Outcome::Prepared => Fate::Prepared,
                // Asked to leave, whatever it then died of: nothing to repeat.
                _ if asked != Asked::Nothing => Fate::Left(asked),
                _ if hung => Fate::Hung,
                Outcome::Failed(failure) => Fate::Failed(failure),
                // Not for a child that only prepares, or that nobody stopped.
                Outcome::Stopped | Outcome::Playing(_) => Fate::Failed(Failure::without_log()),
            };
        }
        let passed = last.elapsed().min(TICK_AT_MOST);
        last = Instant::now();
        if asked == Asked::Nothing {
            asked = show(session);
            if asked != Asked::Nothing {
                session.stop();
            }
        } else {
            leaving += passed;
            if leaving >= limits.leave {
                session.end();
            }
        }
        still += passed;
        let now = entries.written();
        if now != written {
            (written, still) = (now, Duration::ZERO);
        } else if still >= limits.still && !hung {
            // The other stages, and a walk between two pipelines, take their time.
            hung = !entries.unfinished(session.pid()).is_empty();
            still = Duration::ZERO;
            if hung {
                session.end();
            }
        }
        std::thread::sleep(TICK);
    }
}

#[cfg(test)]
#[path = "child_tests.rs"]
mod tests;
