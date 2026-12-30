//! The engine queues' clocks and the upload dependency.
//!
//! Every queue that executes the engine's own lists (the direct queue and the
//! four async compute queues the console device makes) has its own fence and
//! value order. Two facts follow from that:
//!
//! - **Retirement**: a released resource may still be read by a list on *any* of those
//!   queues, so the book retires it only after every queue passed its **next** value at
//!   release: the engine may record a list using the resource, release the resource, and
//!   only then submit the list, so the value already issued would not cover it. A
//!   compute queue books its next value only while a compute pool list is open
//!   ([`OpenLists`]: reset, not yet submitted); with none open nothing recorded can
//!   still reach it and its newest value covers the release. A compute queue that stays
//!   idle is not waited for forever: once every list opened before the booked value was
//!   submitted, the queue signals that value itself, behind all it executed
//!   ([`EngineClocks::settle`]). A compute slot's clock goes on across the queues that
//!   claim it ([`ComputeSlot`]). The direct queue's next value does not cover a direct
//!   list submitted several submissions after the release: the clock the retirement
//!   reads is held back for every direct pool list open or running
//!   ([`RetireClocks::retired_all`], `direct_lists`). [`QueueOrder`] answers both clocks
//!   for all queues as one [`QueueUse`]: index 0 is the direct queue, 1..=4 the compute
//!   queues in creation order ([`ComputeOrder`] claims its index).
//! - **Uploads**: content the uploader recorded is a GPU dependency of the
//!   next engine list that may read it (the
//!   engine checks no CPU readiness flag before first use). Each batch
//!   sends the uploads its lists may read, and its queue waits for them once
//!   ([`EngineTimeline::submit_on`]); a streamed copy, whose proof somebody
//!   asks for first, is not waited for.
//! - **Overwrites**: an upload over live content needs no step here: it is
//!   ordered before every later submission by the same wait, and the upload
//!   queue never waits on an engine queue (`resource::upload`, "Overwrites":
//!   label waits between engine queues would close a cycle).
//!
//! A **value** here is one the queue was promised: it is given when the work
//! is submitted, and the work may still be on the CPU, held for a label. The
//! retirement needs no more than that: nothing completes a value before its
//! work ran.
//!
//! [`EngineClocks`] is that per-device state. The adapter's [`QueueOrder`]
//! makes it; the backend binds the uploader's timeline to it, and the adapter
//! passes the same clocks to the console device it builds, which hands them
//! to its direct queue and to every compute order it makes. Nothing is
//! process-wide. Clocks with no uploader bound (a device-only test) have no
//! upload to wait for.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, PoisonError};

use enginehook_core::point::QueueId;
use enginehook_core::resources::{QueueUse, QUEUE_CLOCKS};
use enginehook_core::timeline::ROOM;
use windows::Win32::Graphics::Direct3D12::ID3D12Device;

use super::clock::QueueClock;
use super::engine_timeline::EngineTimeline;
use super::open_lists::{OpenLists, DEVICE_LISTS};
use super::timeline_host::{Clock, EngineQueue};
use super::FrameOrder;
use crate::error::{Error, Result, Step};
use crate::fence::{FenceTimeline, Submit, wait_raw};
use crate::frame::FrameHost;
use crate::queue::ComputeQueue;
use crate::resource::upload::{EngineQueues, UploadTimeline};

/// The async compute queues one engine clock set covers (the console device
/// makes four; index 0 of [`QueueUse`] is the direct queue).
pub const COMPUTE_CLOCKS: usize = QUEUE_CLOCKS - 1;

const DEVICE_REMOVED_VALUE: u64 = u64::MAX;

fn named(shape: &'static str) -> Error {
    Error::Unsupported { step: Step::Execute, shape }
}

/// One async compute queue's clock as the retirement reads it.
///
/// The clock goes on across the queues that claim the slot: a new queue's
/// fence is born at the last value the one before it was promised, once that
/// one has completed it.
struct ComputeSlot {
    /// Newest value given to a submission, or to releases ([`Self::settle`]).
    issued: AtomicU64,
    /// Whether a compute order holds the slot (read lock-free by releases).
    held: AtomicBool,
    /// Highest value the fence completed; the answer for a lost device.
    observed: AtomicU64,
    /// Highest next value a release booked: above the queue's promised value,
    /// a release waits for a submission the queue has not made.
    wanted: AtomicU64,
    /// The value an idle queue will signal itself (0: none), and the open
    /// list tickets handed out when it was fixed: every release that booked
    /// it read lists opened at or below that ticket. Written with no
    /// submission running.
    sealed: AtomicU64,
    sealed_at: AtomicU64,
    /// The clock of the queue that holds the slot, or held it last.
    clock: crate::locks::TimedMutex<Option<Arc<dyn Clock>>>,
}

impl ComputeSlot {
    const fn new() -> Self {
        Self {
            issued: AtomicU64::new(0),
            held: AtomicBool::new(false),
            observed: AtomicU64::new(0),
            wanted: AtomicU64::new(0),
            sealed: AtomicU64::new(0),
            sealed_at: AtomicU64::new(0),
            clock: crate::locks::TimedMutex::new(&crate::locks::QUEUE_FENCE, None),
        }
    }

    /// A value every submission at or below has completed, now and for good.
    fn passed(&self) -> u64 {
        let clock = self.clock.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(clock) = clock.as_ref() else {
            return 0;
        };
        // SAFETY: a live fence.
        match unsafe { clock.fence().GetCompletedValue() } {
            DEVICE_REMOVED_VALUE => self.observed.load(Ordering::Acquire),
            done => self.observed.fetch_max(done, Ordering::AcqRel).max(done),
        }
    }

    /// [`Self::passed`], and everything when no queue holds the slot and
    /// none still runs on it.
    fn completed(&self) -> u64 {
        // The last queue's order settles `issued` before it lets go.
        let held = self.held.load(Ordering::Acquire);
        let done = self.passed();
        if !held && done >= self.issued.load(Ordering::SeqCst) { u64::MAX } else { done }
    }

    /// The value a release books on this slot. `open`: a compute pool list
    /// is open (read by the caller *before* this call). Then a held queue
    /// books its next submission: a list recorded before the release may be
    /// executed in it. With no list open, or on an unheld slot, nothing
    /// recorded reaches the queue any more and its newest value covers
    /// everything it was handed.
    fn retire_value(&self, open: bool) -> u64 {
        let issued = self.issued.load(Ordering::SeqCst);
        if open && self.held.load(Ordering::Acquire) {
            let next = issued.saturating_add(ROOM);
            self.wanted.fetch_max(next, Ordering::AcqRel);
            next
        } else {
            issued
        }
    }

    /// Whether the idle queue may signal `next`, its next value, for the
    /// releases that wait for it: once no list those releases may have read
    /// is still open. Asked with no submission running on the queue
    /// ([`EngineTimeline::signal_idle`]):
    /// 1. No value fixed yet and a release booked the next one: fix it
    ///    (`sealed`), raise `issued` to it, then read the tickets handed out
    ///    (`sealed_at`). A release that booked this value read `issued`
    ///    before the raise, so every list it may depend on was opened at or
    ///    below `sealed_at`; later releases book the value after it.
    /// 2. Once the oldest open list is newer than `sealed_at`, all those
    ///    lists were submitted: the ones this queue got are in it already,
    ///    so the signal of the fixed value completes behind them.
    ///
    /// A submission in between takes the fixed value itself, as booked.
    fn settles(&self, next: u64, lists: &OpenLists) -> bool {
        if !self.held.load(Ordering::Acquire) {
            return false;
        }
        if self.issued.load(Ordering::SeqCst) < next {
            if self.wanted.load(Ordering::SeqCst) < next {
                return false;
            }
            self.issued.fetch_max(next, Ordering::SeqCst);
            self.sealed_at.store(lists.tickets(), Ordering::SeqCst);
            self.sealed.store(next, Ordering::SeqCst);
        } else if self.sealed.load(Ordering::SeqCst) != next {
            return false;
        }
        lists.oldest() > self.sealed_at.load(Ordering::SeqCst)
    }
}

/// The queue of compute slot `index`.
fn compute(index: usize) -> QueueId {
    QueueId::Compute(index as u8)
}

/// The engine queues' clocks of the one console device.
pub struct EngineClocks {
    engine: Arc<EngineTimeline>,
    /// The direct queue's timeline, set with the upload binding (the reports
    /// read it).
    direct: OnceLock<Arc<dyn FenceTimeline>>,
    compute: [ComputeSlot; COMPUTE_CLOCKS],
    /// The compute pool lists the title has open.
    lists: &'static OpenLists,
}

impl Default for EngineClocks {
    fn default() -> Self {
        Self::new()
    }
}

impl EngineClocks {
    /// Fresh clocks over a timeline of their own: no uploader bound, every
    /// compute slot free. They read the open lists of the process's one
    /// console device.
    pub fn new() -> Self {
        Self::over(&DEVICE_LISTS, Arc::new(EngineTimeline::new()))
    }

    /// Fresh clocks over `lists` (a test's own set) and `engine`.
    pub(crate) fn over(lists: &'static OpenLists, engine: Arc<EngineTimeline>) -> Self {
        Self { engine, direct: OnceLock::new(), compute: [const { ComputeSlot::new() }; COMPUTE_CLOCKS], lists }
    }

    /// The timeline the queues are submitted through.
    pub(crate) fn engine(&self) -> &Arc<EngineTimeline> {
        &self.engine
    }

    /// The compute pool lists the title has open.
    pub(crate) fn lists(&self) -> &'static OpenLists {
        self.lists
    }

    /// Lets every idle compute queue with a release booked on its next
    /// value signal that value once it is safe ([`ComputeSlot::settles`]).
    /// Two loads per slot when no release waits for an idle queue.
    fn settle(&self) {
        for (index, slot) in self.compute.iter().enumerate() {
            if slot.wanted.load(Ordering::Acquire) <= self.engine.promised(compute(index)) {
                continue;
            }
            if let Err(error) = self.engine.signal_idle(compute(index), |next| slot.settles(next, self.lists)) {
                enginehook_telemetry::once! {
                    tracing::error!(%error, index, "compute clock: an idle queue's signal failed; its releases wait for its next submission");
                }
            }
        }
    }

    /// Per queue ([`QueueUse`] index) a value that every submission at or
    /// below has completed, now and for good. 0 for a direct queue not bound
    /// or lost.
    pub fn passed(&self) -> [u64; QUEUE_CLOCKS] {
        std::array::from_fn(|clock| match clock {
            0 => self.direct.get().and_then(|direct| direct.completed().ok()).unwrap_or(0),
            slot => self.compute[slot - 1].passed(),
        })
    }

    /// Waits up to `timeout_ms` for compute clock `clock` (`QueueUse` index
    /// 1..=4) to complete `value`, which a submission on that queue was
    /// given. A clock outside the compute range is `compute-clock-index`; a
    /// value no submission was given is `compute-clock-value-unissued`.
    pub fn wait_compute(&self, clock: usize, value: u64, timeout_ms: u32) -> Result<()> {
        let index = clock.checked_sub(1).filter(|i| *i < COMPUTE_CLOCKS).ok_or(named("compute-clock-index"))?;
        let slot = &self.compute[index];
        if slot.completed() >= value {
            return Ok(());
        }
        let promised = self.engine.promised(compute(index));
        let clock = slot.clock.lock().unwrap_or_else(PoisonError::into_inner).clone();
        match clock.filter(|_| value <= promised) {
            Some(clock) => wait_raw(clock.fence(), promised, value, timeout_ms),
            None => Err(named("compute-clock-value-unissued")),
        }
    }

    /// Claims a free compute slot for the queue `make` makes a clock of, given
    /// its slot and the value its fence is born at; all four held is the
    /// named `compute-clock-slots`.
    fn claim(&self, make: impl FnOnce(QueueId, u64) -> Result<Arc<dyn Clock>>) -> Result<usize> {
        for (index, slot) in self.compute.iter().enumerate() {
            let mut clock = slot.clock.lock().unwrap_or_else(PoisonError::into_inner);
            if slot.held.load(Ordering::Acquire) {
                continue;
            }
            let queue = compute(index);
            if let Some(last) = clock.as_ref() {
                // The new fence says "completed" for all the last queue was
                // given.
                let promised = self.engine.promised(queue);
                wait_raw(last.fence(), promised, promised, super::SUSPEND_DRAIN_MS)?;
            }
            *clock = Some(self.engine.attach(queue, |born| make(queue, born))?);
            slot.held.store(true, Ordering::Release);
            return Ok(index);
        }
        Err(Error::Unsupported { step: Step::QueueCreation, shape: "compute-clock-slots" })
    }

    /// Frees slot `index`. A value fixed for releases and never signalled is
    /// given back: the next queue on the slot is given it again, so a release
    /// booked on it still waits for that queue's first submission.
    fn unclaim(&self, index: usize) {
        let slot = &self.compute[index];
        self.engine.with_promised(compute(index), |promised| {
            slot.issued.store(promised, Ordering::SeqCst);
            slot.sealed.store(0, Ordering::SeqCst);
            slot.held.store(false, Ordering::Release);
        });
    }
}

/// The engine queues as the upload stall report reads them; the uploader
/// waits on none of them.
impl EngineQueues for EngineClocks {
    /// Failure path only: each queue's clock and the heads still held.
    fn stall_report(&self) -> crate::resource::upload_stall::EngineStall {
        use crate::resource::upload_stall::{EngineStall, QueueState};
        let mut stall = EngineStall { detail: self.engine.held_text(), ..EngineStall::default() };
        let state = |queue, completed| QueueState {
            held: true,
            completed,
            issued: self.engine.promised(queue),
            upload_fence_waited: self.engine.waited_uploads(queue),
        };
        if let Some(direct) = self.direct.get() {
            stall.queues[0] = state(QueueId::Direct, direct.completed().unwrap_or(0));
        }
        for (index, slot) in self.compute.iter().enumerate().filter(|(_, slot)| slot.held.load(Ordering::Acquire)) {
            stall.queues[index + 1] = state(compute(index), slot.passed());
        }
        stall
    }
}

/// The engine queues' retirement clocks and the upload binding, as the
/// backend reads them.
///
/// `last_issued`/`completed` are the direct queue's alone; `issued_all` /
/// `completed_all` cover every engine queue ([`QueueUse`]). A value too high
/// only delays a free; a lost or unreadable fence answers the last value it
/// proved, never a larger one.
pub trait RetireClocks: Send + Sync {
    /// The direct queue's highest allocated value (0 = no submission yet).
    fn last_issued(&self) -> u64;

    /// The direct queue's highest completed value.
    fn completed(&self) -> u64;

    /// Every engine queue's retirement value for a release now: the value
    /// of the queue's next submission (newest given + [`ROOM`]), which covers a
    /// list recorded before the release and executed after it; a compute
    /// queue answers its newest value when no compute pool list is open or
    /// no order holds its slot (nothing recorded reaches it). Too high only
    /// delays a free.
    fn issued_all(&self) -> QueueUse;

    /// Every engine queue's highest completed value.
    fn completed_all(&self) -> QueueUse;

    /// The clocks a retirement is compared with: [`Self::completed_all`],
    /// with the direct queue's held at or below the value issued when the
    /// oldest direct pool list still open or still running was opened
    /// ([`super::direct_lists::DirectLists`]). A release booked the direct
    /// queue's next value, which a list recorded before it and submitted
    /// several submissions later would outlive. Each compute queue's is held
    /// the same way for the compute pool lists open or running on it.
    fn retired_all(&self) -> QueueUse;

    /// Binds the uploader's timeline: every engine queue then waits on it.
    /// A second binding is `upload-timeline-bound`.
    fn bind_uploads(&self, uploads: Arc<UploadTimeline>) -> Result<()>;
}

/// The [`FrameOrder`] the console direct queue runs under, plus the engine
/// queues' [`RetireClocks`]: one wrapper over the frame host, so the value a
/// submission is ordered at is recorded at the one place the engine's lists
/// reach the queue (`ExecuteCommandLists2X`), with no second submit path.
pub struct QueueOrder {
    frame: Arc<FrameHost>,
    issued: AtomicU64,
    /// Highest completed value the fence answered; the answer when it cannot
    /// be read.
    observed: AtomicU64,
    clocks: Arc<EngineClocks>,
}

impl QueueOrder {
    /// The order over `frame`, with fresh engine clocks; the adapter passes
    /// [`QueueOrder::clocks`] to the console device it builds.
    pub fn new(frame: Arc<FrameHost>) -> Self {
        let clocks = Arc::new(EngineClocks::over(&DEVICE_LISTS, Arc::clone(frame.engine())));
        Self { frame, issued: AtomicU64::new(0), observed: AtomicU64::new(0), clocks }
    }

    /// The order over `frame` with clocks that read `lists` (a test's own
    /// open lists).
    #[cfg(test)]
    pub(crate) fn over(frame: Arc<FrameHost>, lists: &'static OpenLists) -> Self {
        let clocks = Arc::new(EngineClocks::over(lists, Arc::clone(frame.engine())));
        Self { frame, issued: AtomicU64::new(0), observed: AtomicU64::new(0), clocks }
    }

    /// The engine clocks this order makes.
    pub fn clocks(&self) -> &Arc<EngineClocks> {
        &self.clocks
    }
}

impl FrameOrder for QueueOrder {
    fn submit(&self, work: &Submit<'_, '_>, booked: &mut dyn FnMut(u64)) -> Result<u64> {
        // Recorded before the work runs: a release that races this submission
        // sees a value no lower than the one the work is ordered at.
        FrameOrder::submit(&*self.frame, work, &mut |value| {
            self.issued.fetch_max(value, Ordering::AcqRel);
            self.clocks.lists.direct().issue(value);
            booked(value);
        })
    }

    fn submitted(&self, token: u64, value: u64) -> Result<()> {
        FrameOrder::submitted(&*self.frame, token, value)
    }

    fn presented(&self, token: u64, value: u64) -> Result<()> {
        FrameOrder::presented(&*self.frame, token, value)
    }

    fn drain(&self) -> Result<()> {
        let value = self.signal_next()?;
        self.frame.timeline().wait_for(value, super::SUSPEND_DRAIN_MS)
    }
}

impl RetireClocks for QueueOrder {
    fn last_issued(&self) -> u64 {
        // The loading frames go past this order.
        self.issued.load(Ordering::Acquire).max(self.clocks.engine.promised(QueueId::Direct))
    }

    fn completed(&self) -> u64 {
        match self.frame.timeline().completed() {
            Ok(done) => self.observed.fetch_max(done, Ordering::AcqRel).max(done),
            Err(_) => self.observed.load(Ordering::Acquire),
        }
    }

    fn issued_all(&self) -> QueueUse {
        // The next submission of every queue: a list the engine recorded
        // before the release but has not executed yet runs no later than it.
        let mut all = QueueUse::direct(self.last_issued().saturating_add(ROOM));
        // Read before any queue's value: a list no longer open was submitted
        // at or below the value its queue answers after this.
        let open = self.clocks.lists.any();
        for (out, slot) in all.0[1..].iter_mut().zip(&self.clocks.compute) {
            *out = slot.retire_value(open);
        }
        all
    }

    fn completed_all(&self) -> QueueUse {
        // The retirement's poll (once per frame): an idle compute queue a
        // release waits on moves here, by its own signal.
        self.clocks.settle();
        let mut all = QueueUse::direct(RetireClocks::completed(self));
        for (out, slot) in all.0[1..].iter_mut().zip(&self.clocks.compute) {
            *out = slot.completed();
        }
        all
    }

    fn retired_all(&self) -> QueueUse {
        let mut all = self.completed_all();
        all.0[0] = self.clocks.lists.direct().held(all.0[0]);
        // Each compute queue the same way, for the compute pool lists open
        // or running on it (`OpenLists`).
        for (slot, out) in all.0[1..].iter_mut().enumerate() {
            if let Some(lists) = self.clocks.lists.compute(slot) {
                *out = lists.held(*out);
            }
        }
        all
    }

    fn bind_uploads(&self, uploads: Arc<UploadTimeline>) -> Result<()> {
        let bound = || Error::Unsupported { step: Step::QueueCreation, shape: super::engine_timeline::UPLOADS_BOUND };
        // Checked before anything is set, and the timeline (the one binding
        // that can refuse on the other side) is bound first: a refusal
        // leaves these clocks untouched. Binding runs once, at backend
        // creation, before any engine queue submits.
        if self.clocks.direct.get().is_some() {
            return Err(bound());
        }
        // Weak: the clocks hold the timeline, so a strong reference back
        // would keep both alive forever.
        let engine: std::sync::Weak<dyn EngineQueues> = Arc::downgrade(&self.clocks) as _;
        uploads
            .bind_engine(engine)
            .map_err(|why| Error::Unsupported { step: Step::QueueCreation, shape: why.name() })?;
        self.clocks.direct.set(self.frame.timeline()).map_err(|_| bound())?;
        // VINT, 2026-12-30. Share the actual direct queue fence.
        crate::ray_regeneration::timeline(self.frame.timeline());
        self.clocks.engine.bind_uploads(uploads)
    }
}

/// The order of one async compute queue: its own clock, which the retirement
/// reads through the slot the order claimed. Nothing here is a frame token.
pub struct ComputeOrder {
    clocks: Arc<EngineClocks>,
    index: usize,
}

impl ComputeOrder {
    /// Puts `queue` on the timeline of the device's engine `clocks`, with one
    /// native fence of its own (`compute-clock-slots` when all four are held).
    pub fn create(queue: &Arc<ComputeQueue>, device: &ID3D12Device, clocks: Arc<EngineClocks>) -> Result<Self> {
        let index = clocks.claim(|id, born| {
            let clock = QueueClock::new(queue.create_fence_at(device, born)?, id);
            Ok(Arc::new(EngineQueue { queue: Arc::clone(queue), clock }))
        })?;
        Ok(ComputeOrder { clocks, index })
    }

    /// The engine clocks this order joined.
    pub(crate) fn clocks(&self) -> &Arc<EngineClocks> {
        &self.clocks
    }

    /// The compute slot this order's clock occupies.
    pub(crate) fn slot(&self) -> usize {
        self.index
    }

    /// The clock's index in [`QueueUse`].
    pub(crate) fn clock(&self) -> usize {
        self.index + 1
    }

    pub(crate) fn queue(&self) -> QueueId {
        compute(self.index)
    }

    /// Submits `work` on the queue ([`EngineTimeline::submit_on`]). The
    /// retirement clock sees the value before the work can run (too high only
    /// delays a free).
    pub(super) fn submit(&self, work: &Submit<'_, '_>) -> Result<u64> {
        self.clocks.engine.submit_on(self.queue(), work, &mut |value| {
            self.clocks.compute[self.index].issued.fetch_max(value, Ordering::SeqCst);
            self.clocks.lists.issue(self.index, value);
        })
    }

    /// Signals the next value with no work and waits, bounded, until the
    /// fence reaches it: every list this queue was given before is complete
    /// (`SuspendX`).
    pub(super) fn drain(&self) -> Result<()> {
        let value = self.submit(&Submit::Signal)?;
        self.clocks.wait_compute(self.clock(), value, super::SUSPEND_DRAIN_MS)
    }

    /// Waits for the fence for a device test's cleanup, bounded; a product path
    /// never blocks here.
    #[cfg(test)]
    pub(crate) fn wait_for_test(&self, value: u64) -> bool {
        self.clocks.wait_compute(self.clock(), value, 5_000).is_ok()
    }
}

impl Drop for ComputeOrder {
    fn drop(&mut self) {
        self.clocks.unclaim(self.index);
    }
}

#[cfg(test)]
#[path = "tests_clocks.rs"]
mod tests;
#[cfg(test)]
#[path = "tests_idle.rs"]
mod tests_idle;
