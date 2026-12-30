//! The frame host: the direct queue's one fence order and the count of the
//! frames the engine opened.
//!
//! - **Timeline.** [`FrameHost::new`] makes the [`EngineTimeline`] of the
//!   device's queues, with the direct queue's one fence on it. Every path that
//!   submits on the direct queue takes its value from [`FrameHost::submit`]:
//!   values rise in the order the queue executes.
//! - **Frames.** The engine's frame token producer opens a frame
//!   ([`FrameHost::token_opened`], the console device's `WaitFrameEventX`
//!   event 0, once per frame on the submit thread); the host counts it
//!   ([`FrameHost::frames`]). The count is read by stops (how far the run got)
//!   and by the upscaler's retirement of old contexts.
//!
//! What is not here: a book of frame generations. The engine retires its own
//! frame resources by its own fences, and a host resource is retired by the
//! value its last use was submitted at on the timeline; nothing in the product
//! asked the host whether a frame generation had retired. A value handed to
//! [`FrameHost::submitted_token`] or [`FrameHost::presented`] is checked to be
//! a real fence value of a real token, and nothing is kept of it.
//!
//! Failure: [`FrameRefusal`], by name; the caller stops.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use enginehook_core::point::QueueId;
use windows::Win32::Graphics::Direct3D12::ID3D12Device;

use crate::console::queue::{EngineQueue, EngineTimeline, QueueClock};
use crate::fence::{FenceTimeline, Submit};
use crate::queue::DirectQueue;

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_timeline;

/// Why a frame host request was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FrameRefusal {
    /// A zero or unset token, or a value that is no fence value of a
    /// submission (zero, or the removed device's).
    Stale,
    /// A present whose copy has no real fence value.
    PresentUnproven,
}

impl FrameRefusal {
    /// The refusal's stable name, lowercase with hyphens.
    pub const fn name(self) -> &'static str {
        match self {
            FrameRefusal::Stale => "frame-stale",
            FrameRefusal::PresentUnproven => "frame-present-unproven",
        }
    }
}

impl fmt::Display for FrameRefusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

impl std::error::Error for FrameRefusal {}

/// The answer of a frame host request.
pub type FrameResult<T> = std::result::Result<T, FrameRefusal>;

/// A value that proves a submission: a fence value some `Signal` can carry
/// (`u64::MAX` is what a removed device's fence answers).
const fn real(value: u64) -> bool {
    value != 0 && value != u64::MAX
}

/// The frame host (module doc).
pub struct FrameHost {
    timeline: Arc<dyn FenceTimeline>,
    /// The timeline of all the engine queues.
    engine: Arc<EngineTimeline>,
    /// Frames the engine opened.
    frames: AtomicU64,
}

impl FrameHost {
    /// Creates the frame host with one direct-queue fence on `queue`: its
    /// only fence and its only value source.
    pub fn new(device: &ID3D12Device, queue: &Arc<DirectQueue>) -> crate::Result<Self> {
        let clock = QueueClock::new(queue.create_fence(device)?, QueueId::Direct);
        let engine = Arc::new(EngineTimeline::over(Arc::new(EngineQueue { queue: Arc::clone(queue), clock })));
        crate::console::queue::ledger::watch(&engine);
        let timeline = Arc::clone(&engine) as Arc<dyn FenceTimeline>;
        Ok(FrameHost { timeline, engine, frames: AtomicU64::new(0) })
    }

    /// A host over a test's own direct order.
    #[cfg(test)]
    pub(crate) fn adopt(timeline: Arc<dyn FenceTimeline>) -> Self {
        FrameHost { timeline, engine: Arc::new(EngineTimeline::new()), frames: AtomicU64::new(0) }
    }

    /// The timeline of all the engine queues.
    pub fn engine(&self) -> &Arc<EngineTimeline> {
        &self.engine
    }

    /// The one fence order this host signals and reads.
    pub fn timeline(&self) -> Arc<dyn FenceTimeline> {
        Arc::clone(&self.timeline)
    }

    /// Submits `work` on the direct queue ([`FenceTimeline::submit`]).
    pub fn submit(&self, work: &Submit<'_, '_>, booked: &mut dyn FnMut(u64)) -> crate::Result<u64> {
        self.timeline.submit(work, booked)
    }

    /// Signals the order's next value with no work of this host's own: for a
    /// path whose queue work was recorded beside the order.
    pub fn signal_next(&self) -> crate::Result<u64> {
        self.timeline.submit(&Submit::Signal, &mut |_| {})
    }

    /// The engine opened the frame bound to the fresh `token`
    /// (`WaitFrameEventX(0, 0, NULL, 2, &t)`, once per frame on the submit thread, before
    /// any of that frame's batches). Answers the frame's number (1 = the first). A zero
    /// or unset (`u64::MAX`) token is `frame-stale`.
    pub fn token_opened(&self, token: u64) -> FrameResult<u64> {
        if token == 0 || token == u64::MAX {
            return Err(FrameRefusal::Stale);
        }
        Ok(self.frames.fetch_add(1, Ordering::AcqRel) + 1)
    }

    /// Frames the engine opened so far.
    pub fn frames(&self) -> u64 {
        self.frames.load(Ordering::Acquire)
    }

    /// A batch of the frame bound to `token` was submitted at `value`. Only
    /// checked: a zero token or a value that is no fence value is
    /// `frame-stale`.
    pub fn submitted_token(&self, token: u64, value: u64) -> FrameResult<()> {
        if token == 0 || !real(value) {
            return Err(FrameRefusal::Stale);
        }
        Ok(())
    }

    /// The present copy of the frame bound to `token` was submitted at
    /// `value`. Only checked: a value that is no fence value is
    /// `frame-present-unproven`, a zero token `frame-stale`.
    pub fn presented(&self, token: u64, value: u64) -> FrameResult<()> {
        if !real(value) {
            return Err(FrameRefusal::PresentUnproven);
        }
        if token == 0 {
            return Err(FrameRefusal::Stale);
        }
        Ok(())
    }
}
