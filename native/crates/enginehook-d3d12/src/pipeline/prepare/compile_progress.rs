// VINT, 2026-12-30. Map the native renderer to VINT's on-screen display.
//! Pipeline jobs admitted and settled, and which driver calls are slow enough
//! to show a notice. The prewarm process owns the walk. During play the title
//! and worker threads discover more jobs as they go. Neither the driver cache
//! nor the number of known pipelines predicts that total.
//!
//! The walk counts each listed job once, even if already cached or skipped.
//! An on-demand job counts a driver request, including a fast cache hit. The
//! existing slow-call threshold controls visibility, not the tally. Shader
//! translation happens before play and is reported separately.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;

use super::compiling::{LONG, Origin, running_long};

/// Title driver compiles ended ([`LONG`]).
static DONE: AtomicU64 = AtomicU64::new(0);
/// The walk's driver creates in flight.
static WALK_IN_FLIGHT: AtomicU64 = AtomicU64::new(0);
static QUEUED: AtomicU64 = AtomicU64::new(0);
static QUEUED_DONE: AtomicU64 = AtomicU64::new(0);

/// Driver requests outside the walk. A walk's create is already accounted
/// for by queue/queued_settled, unlike a title, variant or ahead request.
struct Requests {
    started: AtomicU64,
    ended: AtomicU64,
}

impl Requests {
    const fn new() -> Self {
        Self { started: AtomicU64::new(0), ended: AtomicU64::new(0) }
    }

    fn started(&self, origin: Origin) {
        if origin != Origin::Walk {
            self.started.fetch_add(1, Relaxed);
        }
    }

    fn ended(&self, origin: Origin) {
        if origin != Origin::Walk {
            self.ended.fetch_add(1, Relaxed);
        }
    }

    fn progress(&self, settled: u64, queued: u64, known: u64) -> Progress {
        // Read completions first. Never paint a numerator larger than the
        // denominator if a different worker advanced between relaxed loads.
        let ended = self.ended.load(Relaxed);
        let started = self.started.load(Relaxed);
        Progress {
            done: settled.saturating_add(ended),
            total: queued.max(settled).saturating_add(started.max(ended)),
            known,
        }
    }
}

static REQUESTS: Requests = Requests::new();

/// A driver create for `origin` starts.
pub(in crate::pipeline) fn compile_started(origin: Origin) {
    REQUESTS.started(origin);
    if origin != Origin::Title {
        WALK_IN_FLIGHT.fetch_add(1, Relaxed);
    }
}

/// That create ended after `took`.
pub(in crate::pipeline) fn compile_finished(origin: Origin, took: Duration) {
    REQUESTS.ended(origin);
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

/// The progress panel counts jobs and distinct resident pipelines separately.
/// A completed job need not have added a new driver object.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Progress {
    pub done: u64,
    pub total: u64,
    pub known: u64,
}

/// Read only by the HUD worker, without taking the pipeline book's lock.
pub fn progress() -> Progress {
    REQUESTS.progress(QUEUED_DONE.load(Relaxed), QUEUED.load(Relaxed), ready())
}

/// Distinct pipelines this process holds ready to draw with.
pub fn ready() -> u64 {
    super::super::make::book::held().1
}

#[cfg(test)]
#[path = "tests/compile_progress.rs"]
mod tests;
