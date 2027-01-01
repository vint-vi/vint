//! The title's own pipeline load burst at boot.
//!
//! At boot the engine draws a warm-up frame before anything is shown: its
//! draws ask for about 100,000 pipelines, and the engine's main thread waits
//! until the render thread has closed that frame. The title's first present
//! comes before it, its second present is that frame's: the burst runs between
//! the two ([`Burst::presented`]). Its creates are answered by the driver's
//! cache; nothing else makes pipelines beside them. Its end says how many
//! pipelines the title named, how many driver objects they are, and how long
//! the longest create held its thread.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

/// The title presents around the burst: it starts at the first and ends at
/// the second.
const FIRST: u64 = 1;
const LAST: u64 = 2;

/// One boot's burst (see the module text).
#[derive(Default)]
pub(in crate::pipeline) struct Burst {
    /// The first present, and the creates before it.
    began: Mutex<Option<(Instant, u64)>>,
    /// The driver creates of the title's threads and of the variants built
    /// beside them.
    creates: AtomicU64,
    /// The longest create of the title's, from its call to the answer (its
    /// masked variant and every wait included), in microseconds.
    longest: AtomicU64,
}

/// What a burst was ([`Burst::presented`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::pipeline) struct Ended {
    pub(in crate::pipeline) length: Duration,
    pub(in crate::pipeline) creates: u64,
    pub(in crate::pipeline) longest: Duration,
}

impl Burst {
    /// The driver made a pipeline (one relaxed add beside a driver call).
    pub(in crate::pipeline) fn created(&self) {
        self.creates.fetch_add(1, Relaxed);
    }

    /// A create of the title's took `took`.
    pub(in crate::pipeline) fn answered(&self, took: Duration) {
        self.longest.fetch_max(took.as_micros() as u64, Relaxed);
    }

    /// The title's `count`-th present. Answers what the burst was when this one
    /// ends it.
    pub(in crate::pipeline) fn presented(&self, count: u64) -> Option<Ended> {
        let creates = self.creates.load(Relaxed);
        let mut began = self.began.lock().unwrap_or_else(PoisonError::into_inner);
        match count {
            FIRST => {
                *began = Some((Instant::now(), creates));
                self.longest.store(0, Relaxed);
                tracing::info!(creates_before = creates, "pipeline: title load burst starts");
                None
            }
            LAST => {
                let (length, creates) = began.map_or((Duration::ZERO, creates), |(at, before)| (at.elapsed(), creates - before));
                Some(Ended { length, creates, longest: Duration::from_micros(self.longest.load(Relaxed)) })
            }
            _ => None,
        }
    }
}

static BOOT: Burst = Burst { began: Mutex::new(None), creates: AtomicU64::new(0), longest: AtomicU64::new(0) };

/// This process's burst.
pub(in crate::pipeline) fn boot() -> &'static Burst {
    &BOOT
}

/// A create of the title's that began at `since` is answered. After the burst
/// it costs one load and one comparison.
#[inline]
pub(crate) fn title_create_answered(since: Instant) {
    if !load_burst_over() {
        BOOT.answered(since.elapsed());
    }
}

/// Frames the title has presented.
static PRESENTED: AtomicU64 = AtomicU64::new(0);

/// Frames the title has presented: the clock of what is a few frames late.
#[inline]
pub fn frame() -> u64 {
    PRESENTED.load(Relaxed)
}

/// The title presented its `count`-th frame ([`Burst::presented`]). The
/// present path pays a store and one comparison after the second.
#[inline]
pub(crate) fn title_presented(count: u64) {
    PRESENTED.store(count, Relaxed);
    if count <= LAST
        && let Some(Ended { length, creates, longest }) = BOOT.presented(count)
    {
        let (keys, objects) = super::super::make::book::held();
        tracing::info!(ms = length.as_millis() as u64, creates, longest_create_ms = longest.as_millis() as u64, keys, objects, "pipeline: title load burst ends");
        crate::machine::memory::shared_ledger::reached(crate::machine::memory::shared_ledger::Step::Pipelines);
        OVER.store(true, Relaxed);
    }
}

/// Set once, at [`LAST`].
static OVER: AtomicBool = AtomicBool::new(false);

/// Whether the title's load burst at boot has ended: from then on frames are
/// shown.
pub(in crate::pipeline) fn load_burst_over() -> bool {
    OVER.load(Relaxed)
}

/// Whether frames of the game are shown: the boot's burst is over and the
/// engine shows no loading screen.
pub fn in_play() -> bool {
    load_burst_over() && !crate::present::pacer::loading_screens()
}

#[cfg(test)]
#[path = "tests/burst.rs"]
mod tests;
