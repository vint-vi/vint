//! The uploader's two routes: the **copy route** runs every copy-legal record on the copy queue
//! (DMA); the **direct route** runs the records a copy list cannot hold (layout
//! moves out of `COMMON`, the first-use discard, a detile) on the title's own
//! direct queue. There is no second direct queue: a card runs one at a time.
//!
//! Both count the same values and each has a fence of its own, signalled only
//! after lists of that route. So nobody waits for a route he needs nothing of:
//! an upload answers a value that says its route ([`Engine::answer`]).
//!
//! One submit of value `w` hands the direct lists, then the copy lists. A route
//! GPU-waits the other one only at the newest value one of its resources needs
//! (`upload_order`, "Two routes"), which was handed before it: inside one value
//! that is direct before copy (`upload-direct-after-copy`).
//!
//! These are all the waits a route ever takes: [`UploadQueues::behind_other`]
//! knows no fence but these two. A load is waited for on the CPU
//! ([`super::loads`]), an engine queue never.
//!
//! The direct lists go to the direct queue at once, in front of the title's
//! work the timeline still holds on the CPU: an upload is never behind a label
//! somebody has yet to write, so a wait for it always ends. What the queue was
//! handed before runs first, which is at most a frame or so of work. In the
//! trial `upload-ride` they may leave in the title's next call instead ([`ride`]).

use std::sync::Arc;

use enginehook_core::point::{Point, QueueId};
use enginehook_telemetry::{count, counters};
use windows::Win32::Graphics::Direct3D12::{ID3D12CommandList, ID3D12Device, ID3D12Fence, ID3D12GraphicsCommandList};
use windows::core::Interface as _;

use super::queue_layout;
pub use super::upload_order::Engine;
use crate::console::queue::{ledger, QueueClock};
use crate::fence::Fence;
use crate::queue::{Copy, CopyQueue, Direct, DirectQueue, QueueKind};

#[path = "upload/ride.rs"]
mod ride;
pub(crate) use ride::{Boarded, on as rides_on};
pub(super) use ride::close_order;
pub use ride::COUNTERS as RIDE_COUNTERS;

counters! {
    // Upload submits that executed lists on the copy queue (units: lists).
    pub UPLOAD_COPY_BATCHES = "upload/copy-batches";
    // Upload submits that executed lists on the direct queue (units: lists): a
    // record a copy list cannot hold.
    pub UPLOAD_DIRECT_BATCHES = "upload/direct-batches";
}

/// The list a record writes into, with the queue it executes on. A record
/// on [`Engine::Copy`] records copies and no barrier of any kind.
pub struct UploadList<'a> {
    raw: &'a ID3D12GraphicsCommandList,
    engine: Engine,
}

impl<'a> UploadList<'a> {
    pub(super) fn new(raw: &'a ID3D12GraphicsCommandList, engine: Engine) -> Self {
        Self { raw, engine }
    }

    /// The open list.
    pub fn raw(&self) -> &ID3D12GraphicsCommandList {
        self.raw
    }

    /// The queue the list executes on.
    pub fn engine(&self) -> Engine {
        self.engine
    }
}

/// One value's lists of a submit, in ticket order per engine.
pub(super) struct Group<H> {
    pub value: u64,
    pub direct: Vec<H>,
    pub copy: Vec<H>,
    /// Where in `copy` an execute call of its own starts, ascending, never 0.
    pub cuts: Vec<usize>,
    /// Per route ([`Engine::index`]) the value of the other one its lists run
    /// after; 0: none.
    pub behind: [u64; 2],
}

/// The execute calls of `lists` copy lists with `cuts` ([`Group::cuts`]), in
/// order: every list in exactly one call, no call empty.
pub(super) fn calls(lists: usize, cuts: &[usize]) -> impl Iterator<Item = std::ops::Range<usize>> {
    let starts = std::iter::once(0).chain(cuts.iter().copied());
    let ends = cuts.iter().copied().chain(std::iter::once(lists));
    starts.zip(ends).map(|(start, end)| start..end).filter(|call| !call.is_empty())
}

/// The lists a submit took, grouped by the value they run at, ascending, each
/// engine in ticket order. One group in the common case; more when a held
/// record raised the open value past a value not submitted yet, and one per
/// held record sent. No list, no group: nothing is signalled for nobody.
pub(super) fn by_value<H>(taken: [Vec<(u64, u64, H, bool)>; 2]) -> Vec<Group<H>> {
    let mut groups: Vec<Group<H>> = Vec::with_capacity(1);
    let [copy, direct] = taken;
    for (e, mut part) in [(Engine::Copy, copy), (Engine::Direct, direct)] {
        part.sort_unstable_by_key(|p| (p.0, p.1));
        for (value, _, handle, cut) in part {
            let at = match groups.iter().position(|g| g.value == value) {
                Some(at) => at,
                None => {
                    groups.push(Group { value, direct: Vec::new(), copy: Vec::new(), cuts: Vec::new(), behind: [0; 2] });
                    groups.len() - 1
                }
            };
            match e {
                Engine::Copy => {
                    let group = &mut groups[at];
                    if cut && !group.copy.is_empty() {
                        group.cuts.push(group.copy.len());
                    }
                    group.copy.push(handle);
                }
                Engine::Direct => groups[at].direct.push(handle),
            }
        }
    }
    groups.sort_by_key(|g| g.value);
    groups
}

/// A failed host call of a submit: the uploader's STRICT STOP names it.
pub(super) type Failed = &'static str;

/// The two routes' queues, each with its fence.
pub(super) struct UploadQueues {
    /// `None`: the copy role runs on `direct` (`queue_layout`).
    copy: Option<CopyQueue>,
    /// The copy route's fence: signalled only by its queue, under the
    /// uploader's submit lock, as the other one.
    copy_fence: QueueClock<Copy>,
    /// The title's direct queue.
    direct: Arc<DirectQueue>,
    direct_fence: QueueClock<Direct>,
    /// Direct lists that leave in the title's next execute call.
    riders: ride::Riders,
}

/// The value the copy route's fence is made at, so that "everything recorded so
/// far" has a completed value before the first record (`Uploader::marker`).
pub(super) const BORN: u64 = 1;

/// An upload the CPU waited this long for is named in the log: a slow card, not
/// a stop.
const LATE_MS: u64 = 2_000;

impl UploadQueues {
    pub fn new(device: &ID3D12Device, direct: Arc<DirectQueue>) -> crate::Result<Self> {
        let copy = CopyQueue::create(device)?;
        let layout = queue_layout::of_device(device, copy.raw())?;
        let copy = layout.copy_has_own_queue().then_some(copy);
        let direct_fence = QueueClock::new(direct.create_fence(device)?, QueueId::UploadDirect);
        let fence = match &copy {
            Some(copy) => copy.create_fence_at(device, BORN)?,
            None => Fence::create_on_route(device, direct.raw(), BORN, QueueKind::Direct)?,
        };
        let fence = QueueClock::new(fence, QueueId::Copy);
        #[cfg(feature = "diagnostics")]
        {
            if let Some(copy) = &copy {
                crate::measure::gpu_waits::name_queue(copy.raw(), "upload-copy");
            }
            crate::measure::gpu_waits::name_fence(fence.fence(), "upload".into());
            crate::measure::gpu_waits::name_fence(direct_fence.fence(), "upload-direct".into());
        }
        Ok(Self { copy, copy_fence: fence, direct, direct_fence, riders: ride::Riders::new() })
    }

    /// The queue of `engine`'s route.
    #[cfg(test)]
    pub fn raw(&self, engine: Engine) -> &windows::Win32::Graphics::Direct3D12::ID3D12CommandQueue {
        match engine {
            Engine::Copy => self.copy_raw(),
            Engine::Direct => self.direct.raw(),
        }
    }

    /// The queue the copy role runs on.
    fn copy_raw(&self) -> &windows::Win32::Graphics::Direct3D12::ID3D12CommandQueue {
        self.copy.as_ref().map_or_else(|| self.direct.raw(), CopyQueue::raw)
    }

    /// The engine queue `engine`'s route runs on, if it is one.
    pub fn on(&self, engine: Engine) -> Option<QueueId> {
        (engine == Engine::Direct || self.copy_on_direct()).then_some(QueueId::Direct)
    }

    /// Whether the copy role's lists are direct lists on the direct queue.
    pub fn copy_on_direct(&self) -> bool {
        self.copy.is_none()
    }

    fn execute_copy(&self, lists: &[Option<ID3D12CommandList>]) -> crate::Result<()> {
        match &self.copy {
            Some(copy) => copy.execute(lists),
            None => self.direct.execute(lists),
        }
    }

    /// Hands one value's closed lists: the direct ones, then the copy ones, each
    /// followed by the signal of its route's fence. `ride`: the direct ones may
    /// stay aboard for the caller's own execute call ([`ride`]), unless they
    /// wait for the copy route.
    pub fn submit(&self, group: &Group<Option<ID3D12CommandList>>, ride: bool) -> Result<(), Failed> {
        let w = group.value;
        let [copy_behind, direct_behind] = group.behind;
        if !group.direct.is_empty() {
            count!(UPLOAD_DIRECT_BATCHES, group.direct.len() as u64);
        }
        if ride && !group.direct.is_empty() && !self.must_wait(Engine::Direct, direct_behind) {
            self.board(&group.direct, w);
        } else if !group.direct.is_empty() {
            self.send_alone().map_err(|_| "direct-execute")?;
            self.behind_other(Engine::Direct, direct_behind)?;
            #[cfg(feature = "telemetry")]
            crate::measure::sync_trace::call(Some(self.direct.raw()), format_args!("Execute(upload-direct, lists={})", group.direct.len()));
            self.direct.execute(&group.direct).map_err(|_| "direct-execute")?;
            enginehook_telemetry::timed!(crate::queue::SIGNAL_UPLOAD_DIRECT, self.direct_fence.signal(w)).map_err(|_| "direct-signal")?;
            #[cfg(feature = "telemetry")]
            crate::measure::sync_trace::call(Some(self.direct.raw()), format_args!("Signal(upload-direct, {w})"));
        }
        if !group.copy.is_empty() {
            if self.copy_on_direct() || self.must_wait(Engine::Copy, copy_behind) {
                self.send_alone().map_err(|_| "direct-execute")?;
            }
            self.behind_other(Engine::Copy, copy_behind)?;
            count!(UPLOAD_COPY_BATCHES, group.copy.len() as u64);
            for call in calls(group.copy.len(), &group.cuts) {
                #[cfg(feature = "telemetry")]
                crate::measure::sync_trace::call(Some(self.copy_raw()), format_args!("Execute(upload-copy, lists={})", call.len()));
                self.execute_copy(&group.copy[call]).map_err(|_| "copy-execute")?;
            }
            enginehook_telemetry::timed!(crate::queue::SIGNAL_UPLOAD_COPY, self.copy_fence.signal(w)).map_err(|_| "copy-signal")?;
            #[cfg(feature = "telemetry")]
            crate::measure::sync_trace::call(Some(self.copy_raw()), format_args!("Signal(upload-copy, {w})"));
        }
        Ok(())
    }

    /// Whether lists of `engine`'s route that run after the other route's
    /// `value` need a wait: not for 0 or a completed value, and one queue for
    /// both already runs them in order.
    fn must_wait(&self, engine: Engine, value: u64) -> bool {
        value != 0 && !self.copy_on_direct() && self.passed(engine.other()) < value
    }

    /// The queue of `engine` GPU-waits the other route at `value`, which that
    /// one was already handed, if it must ([`Self::must_wait`]).
    fn behind_other(&self, engine: Engine, value: u64) -> Result<(), Failed> {
        if !self.must_wait(engine, value) {
            return Ok(());
        }
        let fence = self.fence(engine.other());
        let (queue, id, failed) = match engine {
            Engine::Direct => (self.direct.raw(), QueueId::Copy, "direct-wait-copy"),
            Engine::Copy => (self.copy_raw(), QueueId::UploadDirect, "copy-wait-direct"),
        };
        match engine {
            Engine::Direct => count!(crate::queue::WAIT_UPLOAD_DIRECT_ON_COPY),
            Engine::Copy => count!(crate::queue::WAIT_UPLOAD_COPY_ON_DIRECT),
        }
        #[cfg(feature = "diagnostics")]
        crate::measure::gpu_waits::wait(queue, fence, value);
        #[cfg(feature = "telemetry")]
        crate::measure::sync_trace::call(Some(queue), format_args!("Wait({id}, {value}) on the {engine:?} route"));
        // SAFETY: a live queue and fence; the GPU waits, the CPU does not.
        unsafe { queue.Wait(fence, value) }.map_err(|_| failed)?;
        ledger::waited(queue, Point::Queue(id, value));
        Ok(())
    }

    /// Waits on the CPU until the route of `engine` ran every list up to
    /// `value`, as long as the card works: not reached only when the route's
    /// fence did not move for `still_ms`.
    pub fn wait_while_moving(&self, engine: Engine, value: u64, still_ms: u32) -> crate::Result<()> {
        let started = enginehook_contract::awake::Awake::now();
        // The whole wait, for the stall report: each look below lists its own.
        let fence = self.fence(engine).as_raw() as usize;
        let _waiting = enginehook_contract::progress::waiting("upload-wait", value, fence, Some(crate::fence::completed_of_raw));
        let answer = crate::fence::wait_while_moving(still_ms, || self.passed(engine), |ms| self.wait_for(engine, value, ms));
        let waited_ms = started.elapsed().as_millis() as u64;
        if answer.is_ok() && waited_ms >= LATE_MS {
            tracing::warn!(value, ?engine, waited_ms, "the card was late with an upload");
        }
        answer
    }

    /// Waits on the CPU, at most `ms`, until the route of `engine` ran every
    /// list up to `value`.
    fn wait_for(&self, engine: Engine, value: u64, ms: u32) -> crate::Result<()> {
        match engine {
            Engine::Copy => self.copy_fence.wait_for(value.min(self.issued(engine)), ms),
            Engine::Direct => {
                self.send_alone()?;
                self.direct_fence.wait_for(value.min(self.direct_fence.issued()), ms)
            }
        }
    }

    /// What the fence of `engine`'s route passed (`u64::MAX`: device removed).
    pub fn passed(&self, engine: Engine) -> u64 {
        // SAFETY: a live fence.
        unsafe { self.fence(engine).GetCompletedValue() }
    }

    /// The newest value signalled on it, or aboard to be signalled ([`ride`]).
    pub fn issued(&self, engine: Engine) -> u64 {
        match engine {
            Engine::Copy => self.copy_fence.issued(),
            // In this order: what left the riders was signalled.
            Engine::Direct => self.riders.newest().max(self.direct_fence.issued()),
        }
    }

    pub fn fence(&self, engine: Engine) -> &ID3D12Fence {
        match engine {
            Engine::Copy => self.copy_fence.fence(),
            Engine::Direct => self.direct_fence.fence(),
        }
    }
}

#[cfg(test)]
#[path = "tests_upload_queues.rs"]
mod tests;
