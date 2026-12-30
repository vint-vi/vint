//! Telemetry builds only: which of an engine queue's clock signals stand
//! between two of its own `ExecuteCommandLists`, and whether any queue was
//! handed a `Wait` they are the first to meet. A measuring instrument for the
//! question:
//! nothing reads it to decide anything.
//!
//! A signal *inside* a submission is one whose value is no multiple of
//! [`ROOM`]. It is counted when [`KEPT`] later signals of its queue have been
//! handed, as one of three: lists of the same queue came next and no queue
//! waited for it (`join-unwaited`), lists came next and a queue waited
//! (`join-waited`), or something else came next (`alone`).

use std::collections::VecDeque;
#[cfg(feature = "telemetry")]
use std::sync::Mutex;

#[cfg(feature = "telemetry")]
use enginehook_core::timeline::ENGINE_QUEUES;
use enginehook_core::timeline::ROOM;

/// Signals of a queue remembered, so that a late `Wait` still finds its own.
const KEPT: usize = 64;

/// What a signal inside a submission turned out to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    JoinUnwaited,
    JoinWaited,
    Alone,
}

struct Seen {
    value: u64,
    work_next: bool,
    waited: bool,
}

/// One queue's recent signals, oldest first.
pub(crate) struct Track {
    seen: VecDeque<Seen>,
    /// The newest signal is the queue's last call so far.
    last: bool,
}

impl Track {
    pub(crate) const fn new() -> Self {
        Self { seen: VecDeque::new(), last: false }
    }

    /// The queue's clock was signalled to `value`; the answer is the kind of
    /// the signal that leaves the memory, when it was one inside a submission.
    pub(crate) fn signalled(&mut self, value: u64) -> Option<Kind> {
        self.seen.push_back(Seen { value, work_next: false, waited: false });
        self.last = true;
        if self.seen.len() <= KEPT {
            return None;
        }
        let old = self.seen.pop_front()?;
        if old.value % ROOM == 0 {
            return None;
        }
        Some(match (old.work_next, old.waited) {
            (true, false) => Kind::JoinUnwaited,
            (true, true) => Kind::JoinWaited,
            (false, _) => Kind::Alone,
        })
    }

    /// The queue was handed lists.
    pub(crate) fn ran(&mut self) {
        if std::mem::take(&mut self.last) {
            if let Some(newest) = self.seen.back_mut() {
                newest.work_next = true;
            }
        }
    }

    /// The queue was handed a call that is neither lists nor its clock's
    /// signal (a `Wait`, the title's own signal).
    pub(crate) fn broke(&mut self) {
        self.last = false;
    }

    /// A queue was handed a `Wait` for `value` of this queue's clock: the
    /// first signal at or past it is the one that releases the waiter.
    pub(crate) fn waited(&mut self, value: u64) {
        let first = self.seen.partition_point(|seen| seen.value < value);
        // With nothing older in the memory the first one may have left it.
        let known = first > 0 || self.seen.front().is_some_and(|seen| seen.value == value);
        if let Some(seen) = self.seen.get_mut(first).filter(|_| known) {
            seen.waited = true;
        }
    }
}

#[cfg(feature = "telemetry")]
static TRACKS: Mutex<[Track; ENGINE_QUEUES]> = Mutex::new([const { Track::new() }; ENGINE_QUEUES]);

/// Runs `with` on the track of the engine queue at `index`, if it is one.
#[cfg(feature = "telemetry")]
pub(crate) fn track<R>(index: usize, with: impl FnOnce(&mut Track) -> R) -> Option<R> {
    let mut tracks = TRACKS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    tracks.get_mut(index).map(with)
}

#[cfg(test)]
#[path = "tests_inner_signals.rs"]
mod tests;
