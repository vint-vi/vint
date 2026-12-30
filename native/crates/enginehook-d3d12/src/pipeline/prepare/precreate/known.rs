//! What the driver of this card has compiled already, by driver key, so that a
//! walk leaves it out: the prepared log of the pipeline store
//! ([`enginehook_cache::pipeline_logs`]).
//!
//! After an update of the program most pipelines come out as they were: the same
//! DXIL, root signature and state are the same [`DriverKey`]. The driver has
//! their code, and the walk goes to those that changed.
//!
//! **Which record is which driver key** is written with the answers
//! ([`Known::linked`]): a record of the list is made when its own driver key was,
//! whatever else the walk covered. So a record listed after the walk, or one the
//! walk left out, is not taken for made, and the walk after asks for it.
//!
//! **Written at the end of a walk alone.** The driver saves its own cache when it
//! likes. A walk that was stopped or crashed says nothing of what it made, and the
//! next one asks for all of it again. What the driver had to compile while the title
//! played is on record too ([`Answer::MadeInPlay`]), as something the driver should
//! have: the game is ended from outside, so a walk asks for it once more.
//!
//! **What the driver crashed or hung in** is written by the process that started the
//! walk ([`super::super::preparation`]), and no walk asks this driver for it
//! again, whatever build it is of. The title's own create goes to the driver as ever.
//!
//! **The driver's cache may be gone** (emptied by hand, by Windows, by the driver
//! at its limit). So a walk asks for the first [`TRIES`] known pipelines all the
//! same and looks at the clock: a pipeline the driver has comes back in a
//! millisecond or two, one it compiles in [`SLOW`] or more. When most were
//! slow the log is not believed and the whole list is asked for
//! (`pipeline-driver-cold`).

use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, PoisonError};
use std::time::Duration;

use enginehook_cache::pipeline_logs::{Answer, Prepared, Writer};

use crate::pipeline::make::driver_key::DriverKey;

/// The known pipelines a walk asks for before it believes the log.
const TRIES: u32 = 64;
/// The driver compiled it: the slowest seen from its cache took 7.7 ms.
const SLOW: Duration = Duration::from_millis(20);

/// What a walk does with a pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::pipeline) enum Ask {
    /// The driver is asked for it.
    New,
    /// It is known, and asked for to see whether the driver still has it.
    Try,
    /// The driver has it.
    Leave,
    /// The driver crashed or hung in it.
    Avoid,
}

/// The log as one walk reads it, and what the walk adds.
#[derive(Default)]
pub(in crate::pipeline) struct Known {
    prepared: Prepared,
    /// The build whose driver keys this walk makes ([`super::super::disk::walk_tag`]).
    walk: u64,
    tried: AtomicU32,
    slow: AtomicU32,
    fresh: Mutex<Vec<(u128, Answer)>>,
    /// The records this walk rebuilt, each with its driver key.
    links: Mutex<Vec<(u128, u128)>>,
}

impl Known {
    pub(in crate::pipeline) fn of(prepared: Prepared, walk: u64) -> Self {
        Self { prepared, walk, ..Self::default() }
    }

    /// Whether nothing says which records this build had made: the log of an
    /// earlier version, or one an earlier version wrote anew.
    pub(super) fn unlinked(&self) -> bool {
        !self.prepared.walked(self.walk)
    }

    /// This walk rebuilt the listed `record`: it is the driver key `key`.
    pub(super) fn linked(&self, record: u128, key: &DriverKey) {
        self.links.lock().unwrap_or_else(PoisonError::into_inner).push((record, key.0));
    }

    pub(super) fn prepared(&self) -> &Prepared {
        &self.prepared
    }

    pub(super) fn ask(&self, key: &DriverKey) -> Ask {
        let had = self.prepared.get(key.0);
        if matches!(had, Some(Answer::Crashed | Answer::TimedOut)) {
            Ask::Avoid
        } else if had != Some(&Answer::Made) || self.cold() {
            Ask::New
        } else if self.tried.load(Relaxed) < TRIES {
            Ask::Try
        } else {
            Ask::Leave
        }
    }

    /// The driver took `time` for one it was tried with.
    pub(super) fn tried(&self, time: Duration) {
        // The slow ones first: whoever sees the last try sees them.
        if time >= SLOW {
            self.slow.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        self.tried.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }

    /// Whether the driver no longer has what the log says.
    pub(super) fn cold(&self) -> bool {
        use std::sync::atomic::Ordering::SeqCst;
        self.tried.load(SeqCst) >= TRIES && self.slow.load(SeqCst) * 2 > TRIES
    }

    /// The driver's answer for `key` in this walk.
    pub(super) fn answered(&self, key: &DriverKey, answer: Answer) {
        self.fresh.lock().unwrap_or_else(PoisonError::into_inner).push((key.0, answer));
    }

    /// The walk ended: what it had made is known to the next.
    pub(super) fn keep(&self, writer: &Writer) {
        for (key, answer) in std::mem::take(&mut *self.fresh.lock().unwrap_or_else(PoisonError::into_inner)) {
            writer.prepared(key, answer);
        }
        // Behind the answers: a torn end loses a link before what it names.
        for (record, key) in std::mem::take(&mut *self.links.lock().unwrap_or_else(PoisonError::into_inner)) {
            if self.prepared.key_of(record, self.walk) != Some(key) {
                writer.linked(record, key, self.walk);
            }
        }
    }
}

#[cfg(test)]
#[path = "known_tests.rs"]
mod tests;
