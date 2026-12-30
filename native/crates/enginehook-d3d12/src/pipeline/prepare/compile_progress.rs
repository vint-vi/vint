//! How much shader compilation is pending, as a few atomics the overlay
//! reads once per present.
//!
//! Two kinds of work are counted, honestly apart:
//!
//! - the pre-create walk knows its total (the listed records): `queued` and
//!   `queued_done` give a real percentage;
//! - driver compiles the title asks for have no known total: only
//!   `in_flight` and `done` are shown, never a percentage. Only creates past
//!   25 ms count: the driver answers the others from its own cache. With that
//!   cache cold a title thread can sit in the driver for minutes, and the line
//!   says so.
//!
//! The walk's own driver creates are shown as `walk_in_flight` beside its
//! percentage.
//!
//! The shader translation ([`super::precompile`]) ends before the title
//! starts and shows in the first window, not here. When that window waits for
//! the walk, it reads the same counts ([`super::prewarm`]).
//!
//! [`active`] is a few relaxed loads, the whole cost while nothing compiles.
//! No time left is computed or shown: such estimates were too unreliable.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;

use super::compiling::{LONG, Origin, running_long};

/// Title driver compiles ended ([`LONG`]).
static DONE: AtomicU64 = AtomicU64::new(0);
/// The walk's driver creates in flight.
static WALK_IN_FLIGHT: AtomicU64 = AtomicU64::new(0);
static QUEUED: AtomicU64 = AtomicU64::new(0);
static QUEUED_DONE: AtomicU64 = AtomicU64::new(0);

/// A driver create for `origin` starts.
pub(in crate::pipeline) fn compile_started(origin: Origin) {
    if origin != Origin::Title {
        WALK_IN_FLIGHT.fetch_add(1, Relaxed);
    }
}

/// That create ended after `took`.
pub(in crate::pipeline) fn compile_finished(origin: Origin, took: Duration) {
    if origin != Origin::Title {
        WALK_IN_FLIGHT.fetch_sub(1, Relaxed);
    } else if took >= LONG {
        DONE.fetch_add(1, Relaxed);
    }
}

/// The pre-create walk lists `n` more records.
pub(in crate::pipeline) fn queue(n: usize) {
    QUEUED.fetch_add(n as u64, Relaxed);
}

/// One listed record is settled; `took` is set when it compiled.
pub(in crate::pipeline) fn queued_settled(_took: Option<Duration>) {
    QUEUED_DONE.fetch_add(1, Relaxed);
}

/// Whether anything is compiling or queued (the per-present check).
#[inline]
pub fn active() -> bool {
    QUEUED_DONE.load(Relaxed) < QUEUED.load(Relaxed) || {
        let (title, apart, _) = running_long();
        title + apart > 0
    }
}

/// The counts at one moment.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// Title driver compiles in flight.
    pub in_flight: u64,
    /// The walk's driver creates in flight.
    pub walk_in_flight: u64,
    pub done: u64,
    pub queued: u64,
    pub queued_done: u64,
}

/// The counts now.
pub fn snapshot() -> Snapshot {
    let queued_done = QUEUED_DONE.load(Relaxed);
    let (title, ..) = running_long();
    Snapshot {
        in_flight: title,
        walk_in_flight: WALK_IN_FLIGHT.load(Relaxed),
        done: DONE.load(Relaxed),
        queued: QUEUED.load(Relaxed),
        queued_done,
    }
}

/// Distinct pipelines this process holds ready to draw with.
pub fn ready() -> u64 {
    super::super::make::book::held().1
}

#[cfg(test)]
#[path = "tests/compile_progress.rs"]
mod tests;
