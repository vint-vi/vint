// VINT, 2026-12-30. Generate paced FSR 2x pictures on the native direct queue.
//! The one way to the five engine queues: every execute, signal and present
//! of the title and of the backend's own frame work is an item of the
//! timeline ([`enginehook_core::timeline`]), handed to D3D12 when its labels
//! are written.
//!
//! One mutex covers the order and the native calls. Not under it: the uploads
//! a batch may read, sent before (they can wait for the disk), and the
//! `Present` call. Whoever submits hands all that got ready, on whatever
//! thread it is.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, PoisonError};
use std::time::Duration;

use enginehook_core::point::{Point, QueueId};
use enginehook_core::timeline::{ENGINE_QUEUES, Item, Kept, Refused, Timeline, Wanted};
use enginehook_telemetry::{count, counters};
use windows::Win32::Graphics::Direct3D12::ID3D12CommandList;

use super::submission::{self, Batch};
use super::timeline_host::{Clock, Clocks, Queues, Work, index};
use crate::console::fence::ClockEnd;
use crate::console::labels;
use crate::error::{Error, Result, Step};
use crate::fence::{self, FenceTimeline, Submit, wait_raw};
use crate::locks::{NativeCondvar, NativeGuard, NativeMutex};
use crate::present::{PresentAnswer, PresentCall};
use crate::resource::upload::{Engine, UploadTimeline, Visible};
use crate::resource::upload_queues;

/// A held `Present` was not made, and the direct queue's fence stood still for
/// the bound of who waited for it.
pub const PRESENT_HELD_LONG: &str = "present-held";
/// An uploader is already bound.
pub const UPLOADS_BOUND: &str = "upload-timeline-bound";
/// A queue whose earlier owner left items on the CPU.
pub const QUEUE_HOLDS: &str = "timeline-queue-holds";
/// The update value went back.
pub const UPDATE_NOT_MONOTONIC: &str = "update-not-monotonic";

counters! {
    // Submissions with an item that stayed on the CPU: a label nobody had
    // written yet, or an update the CPU had not signalled.
    pub TIMELINE_HELD = "timeline/held";
    // Presents behind such an item: the pacer paced on nothing.
    pub PRESENT_HELD = "timeline/present-held";
}

/// The engine queues by clock index ([`index`]).
const HANDED: [QueueId; ENGINE_QUEUES] =
    [QueueId::Direct, QueueId::Compute(0), QueueId::Compute(1), QueueId::Compute(2), QueueId::Compute(3)];

/// A held head as the reports saw it first.
#[derive(Clone, Copy)]
struct Look {
    queue: QueueId,
    wanted: Wanted,
    since_ms: u64,
    told: bool,
}

struct State {
    timeline: Timeline<Work>,
    clocks: Clocks,
    /// The newest upload values the timeline was told of.
    visible: Visible,
    /// The last value of the update cell.
    update: u64,
    /// Presents not made yet, and the answer of the last one that was made
    /// behind its caller's back.
    presents: u32,
    late: Option<Result<PresentAnswer>>,
    spare: Vec<Vec<Option<ID3D12CommandList>>>,
    looks: Vec<Look>,
}

/// The work on the CPU as a report takes it, all in one look.
#[derive(Debug, Default)]
pub(crate) struct HeldNow {
    /// The held heads as report lines; empty when none is.
    pub chains: String,
    /// Per queue with work on the CPU what it is, and how long its head has
    /// waited for the same (`None`: less than a look, a second).
    pub queues: Vec<(Kept, Option<u64>)>,
}

/// See the module text.
pub struct EngineTimeline {
    state: NativeMutex<State>,
    /// A held present was made.
    made: NativeCondvar,
    /// Per queue the value its last execute ends at, held or not.
    promised: [AtomicU64; ENGINE_QUEUES],
    /// Per queue the last value D3D12 was given the signal of, by the queue's
    /// clock index: all work up to it is on the native queue.
    handed: [AtomicU64; ENGINE_QUEUES],
    direct: OnceLock<Arc<dyn Clock>>,
    uploads: OnceLock<Arc<UploadTimeline>>,
    waited_uploads: [AtomicU64; ENGINE_QUEUES],
}

fn named(shape: &'static str) -> Error {
    Error::Unsupported { step: Step::Execute, shape }
}

/// The refusal by its name; what it is about goes to the log.
#[cold]
fn stopped(why: Refused) -> Error {
    tracing::error!(refusal = why.name, detail = why.detail, "timeline refused");
    named(why.name)
}

impl Default for EngineTimeline {
    fn default() -> Self {
        Self::new()
    }
}

impl EngineTimeline {
    /// A timeline with no queue; each joins with its clock.
    pub fn new() -> Self {
        Self {
            state: NativeMutex::new(
                &crate::locks::TIMELINE,
                State {
                    timeline: Timeline::new(),
                    clocks: [const { None }; ENGINE_QUEUES],
                    visible: Visible::default(),
                    update: 0,
                    presents: 0,
                    late: None,
                    spare: Vec::new(),
                    looks: Vec::new(),
                },
            ),
            made: NativeCondvar::new(),
            promised: [const { AtomicU64::new(0) }; ENGINE_QUEUES],
            handed: [const { AtomicU64::new(0) }; ENGINE_QUEUES],
            direct: OnceLock::new(),
            uploads: OnceLock::new(),
            waited_uploads: [const { AtomicU64::new(0) }; ENGINE_QUEUES],
        }
    }

    /// The timeline of the direct queue `clock`.
    pub(crate) fn over(clock: Arc<dyn Clock>) -> Self {
        let this = Self::new();
        this.lock().clocks[0] = Some(Arc::clone(&clock));
        let _ = this.direct.set(clock);
        this
    }

    fn lock(&self) -> NativeGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The timeline unless another thread hands work right now.
    fn free(&self) -> Option<NativeGuard<'_, State>> {
        match self.state.try_lock() {
            Ok(state) => Some(state),
            Err(std::sync::TryLockError::Poisoned(poison)) => Some(poison.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => None,
        }
    }

    /// Binds the uploader every batch waits for; once.
    pub(crate) fn bind_uploads(&self, uploads: Arc<UploadTimeline>) -> Result<()> {
        self.uploads.set(uploads).map_err(|_| named(UPLOADS_BOUND))
    }

    /// Puts `make`'s clock on `queue`, its fence born at the value it gets:
    /// the last one given to the queue before it.
    pub(crate) fn attach(&self, queue: QueueId, make: impl FnOnce(u64) -> Result<Arc<dyn Clock>>) -> Result<Arc<dyn Clock>> {
        let mut state = self.lock();
        if state.timeline.holds(queue).map_err(stopped)? {
            return Err(named(QUEUE_HOLDS));
        }
        let clock = make(state.timeline.promised(queue).map_err(stopped)?)?;
        state.clocks[index(queue)] = Some(Arc::clone(&clock));
        Ok(clock)
    }

    /// The value `queue`'s last execute ends at, held or not.
    pub(crate) fn promised(&self, queue: QueueId) -> u64 {
        self.promised[index(queue)].load(Ordering::Acquire)
    }

    /// Whether D3D12 was given all the work of the queue with clock index
    /// `clock` up to `value`; a list of it may then be reset.
    pub(crate) fn handed(&self, clock: usize, value: u64) -> bool {
        self.handed.get(clock).is_some_and(|handed| handed.load(Ordering::Acquire) >= value)
    }

    /// Runs `settle` with no submission on `queue` meanwhile; it gets the
    /// promised value.
    pub(crate) fn with_promised(&self, queue: QueueId, settle: impl FnOnce(u64)) {
        let _state = self.lock();
        settle(self.promised(queue));
    }

    /// The newest value of the copy route `queue` was handed a wait for.
    pub(crate) fn waited_uploads(&self, queue: QueueId) -> u64 {
        self.waited_uploads[index(queue)].load(Ordering::Acquire)
    }

    fn queues<'a>(&'a self, clocks: &'a Clocks, spare: &'a mut Vec<Vec<Option<ID3D12CommandList>>>) -> Queues<'a> {
        Queues { clocks, uploads: self.uploads.get().map(|uploads| Engine::ALL.map(|engine| uploads.fence(engine))), riders: self.uploads.get().map(|uploads| &**uploads), waited_uploads: &self.waited_uploads, spare, open: None, aboard: None }
    }

    /// Submits `work` on `queue`; the answer is the value the queue's clock
    /// reaches when it is complete. `booked` gets that value before any of the
    /// work can run.
    pub(crate) fn submit_on(&self, queue: QueueId, work: &Submit<'_, '_>, booked: &mut dyn FnMut(u64)) -> Result<u64> {
        // Sent before the order is taken: this can wait for the disk.
        let visible = match (work, self.uploads.get()) {
            (Submit::Batch(_), Some(uploads)) => uploads.visible_for(queue == QueueId::Direct && upload_queues::rides_on()).map_err(|why| named(why.name()))?,
            _ => Visible::default(),
        };
        let mut state = self.lock();
        for (route, clock, value, told) in [
            (Engine::Copy, QueueId::Copy, visible.copy, state.visible.copy),
            (Engine::Direct, QueueId::UploadDirect, visible.direct, state.visible.direct),
        ] {
            if value > told {
                let on = self.uploads.get().and_then(|uploads| uploads.on(route));
                state.timeline.upload_issued(Point::Queue(clock, value), true, on).map_err(stopped)?;
            }
        }
        state.visible = Visible { copy: visible.copy.max(state.visible.copy), direct: visible.direct.max(state.visible.direct) };
        let value = match work {
            Submit::Signal => push(&mut state, queue, bare())?,
            Submit::Lists(lists) => {
                let held = filled(&mut state.spare, lists);
                push(&mut state, queue, Item { work: Some(Work::Lists(held)), gpu: true, ..bare() })?
            }
            Submit::Batch(batch) => self.push_batch(&mut state, queue, batch)?,
        };
        self.promised[index(queue)].store(value, Ordering::Release);
        booked(value);
        let state = self.hand(state)?;
        if state.timeline.holds(queue).map_err(stopped)? {
            count!(TIMELINE_HELD);
        }
        Ok(value)
    }

    /// One item per segment of the batch's plan.
    fn push_batch(&self, state: &mut State, queue: QueueId, batch: &Batch<'_, '_>) -> Result<u64> {
        let State { timeline, clocks, spare, .. } = &mut *state;
        let splits = {
            let mut host = self.queues(clocks, spare);
            submission::plan_segments(batch.lists, labels::waiter_bit(queue), &labels::WAITERS, &mut |label, value| {
                timeline.meets(queue, label, value, &mut host).map_err(|why| why.name)
            })?
        };
        let mut value = 0;
        for units in submission::segments(splits, batch.units.count) {
            let (first, last) = (units.start == 0, units.end == batch.units.count);
            let mut item = Item { waits: state.timeline.list(), writes: state.timeline.list(), ends: last, ..bare() };
            if first {
                item.update = batch.update;
            }
            submission::segment_labels(batch.lists, units.clone(), &mut item.waits, &mut item.writes)?;
            #[cfg(feature = "telemetry")]
            crate::measure::sync_trace::segment(queue, batch.handles.len(), &units, &item.waits, &item.writes);
            let held = batch.units.handles(units.clone());
            if units.len() != held.len() {
                count!(labels::EMPTY_LISTS_OMITTED, units.len() - held.len());
            }
            if held.is_empty() {
                count!(labels::EMPTY_EXECUTES_OMITTED);
            } else {
                item.work = Some(Work::Lists(filled(&mut state.spare, &batch.handles[held])));
                item.gpu = true;
            }
            value = push(state, queue, item)?;
        }
        Ok(value)
    }

    /// Hands what is ready, on every queue. A present comes back to this
    /// thread, which makes it without the mutex and goes on.
    fn hand<'a>(&'a self, mut state: NativeGuard<'a, State>) -> Result<NativeGuard<'a, State>> {
        loop {
            let State { timeline, clocks, spare, .. } = &mut *state;
            let work = timeline.pump(&mut self.queues(clocks, spare)).map_err(stopped)?;
            for (queue, handed) in HANDED.iter().zip(&self.handed) {
                handed.store(timeline.issued(*queue).map_err(stopped)?, Ordering::Release);
            }
            let Some(work) = work else {
                return Ok(state);
            };
            let Work::Present(call) = work else {
                return Err(named(enginehook_core::timeline::OUTSIDE_SHAPE));
            };
            drop(state);
            let answer = call.make();
            state = self.lock();
            state.timeline.outside_done();
            state.presents -= 1;
            state.late = Some(answer);
            self.made.notify_all();
        }
    }

    /// The end of all `queue` was given until now, held or not.
    pub(crate) fn end_of(&self, queue: QueueId) -> Result<ClockEnd> {
        let state = self.lock();
        let clock = state.clocks.get(index(queue)).and_then(Option::as_ref).ok_or(named(super::timeline_host::NO_CLOCK))?;
        Ok(ClockEnd { fence: clock.fence().clone(), value: self.promised(queue) })
    }

    /// Signals the next value of a queue nothing is submitted on, when `go`
    /// says so of that value. Whether it did; no when a submission runs.
    pub(crate) fn signal_idle(&self, queue: QueueId, go: impl FnOnce(u64) -> bool) -> Result<bool> {
        let Some(mut state) = self.free() else {
            return Ok(false);
        };
        let next = state.timeline.next_end(queue).map_err(stopped)?;
        if state.clocks[index(queue)].is_none() || !go(next) {
            return Ok(false);
        }
        let value = push(&mut state, queue, bare())?;
        self.promised[index(queue)].store(value, Ordering::Release);
        count!(crate::queue::SIGNAL_ORDER_IDLE);
        self.hand(state).map(|_| true)
    }

    /// The CPU signalled the update: `read` reads the cell's value, in the
    /// order the values are told here.
    pub(crate) fn update(&self, read: impl FnOnce() -> u64) -> Result<u64> {
        let mut state = self.lock();
        let value = read();
        if value < state.update {
            return Err(named(UPDATE_NOT_MONOTONIC));
        }
        state.update = value;
        state.timeline.update_signalled(value);
        self.hand(state).map(|_| value)
    }

    /// Whether the GPU has finished what `label` at `value` stands for. No
    /// when the timeline is in use: a late wait then cuts the list, which is
    /// always right.
    pub(crate) fn reached(&self, label: u8, value: u64) -> bool {
        self.free().is_some_and(|mut state| {
            let State { timeline, clocks, spare, .. } = &mut *state;
            timeline.reached(label, value, &mut self.queues(clocks, spare)).unwrap_or(false)
        })
    }

    /// The held heads as report lines; empty when none is, or when the
    /// timeline is in use.
    #[cold]
    pub(crate) fn held_text(&self) -> String {
        self.free().map_or_else(String::new, |state| state.timeline.held_text())
    }

    /// What is held on the CPU, at `now_ms`; `None` when the timeline is in use.
    #[cold]
    pub(crate) fn held_now(&self, now_ms: u64) -> Option<HeldNow> {
        let state = self.free()?;
        let work = |work: Option<&Work>| match work {
            Some(Work::Lists(lists)) => format!("{} lists", lists.len()),
            Some(Work::Present(_)) => "a present".to_owned(),
            None => "no work".to_owned(),
        };
        let since = |kept: &Kept| {
            let wants = &kept.first.first()?.wants;
            let look = state.looks.iter().find(|look| look.queue == kept.queue && wants.contains(&look.wanted))?;
            Some(now_ms.saturating_sub(look.since_ms))
        };
        let queues = state.timeline.kept(work).into_iter().map(|kept| (since(&kept), kept)).map(|(ms, kept)| (kept, ms)).collect();
        Some(HeldNow { chains: state.timeline.held_text(), queues })
    }

    /// One look at `now_ms`: whether a queue's head has just been held `bound`
    /// ms for one wait. Told once per wait.
    pub(crate) fn held_long(&self, now_ms: u64, bound: u64) -> bool {
        let Some(mut state) = self.free() else {
            return false;
        };
        let held = state.timeline.held();
        let mut long = false;
        let mut looks = Vec::with_capacity(held.len());
        for head in held.iter().filter_map(|chain| chain.links.first()) {
            let seen = state.looks.iter().find(|look| (look.queue, look.wanted) == (head.queue, head.wanted));
            let mut look = seen.copied().unwrap_or(Look { queue: head.queue, wanted: head.wanted, since_ms: now_ms, told: false });
            if !look.told && now_ms.saturating_sub(look.since_ms) >= bound {
                (look.told, long) = (true, true);
            }
            looks.push(look);
        }
        state.looks = looks;
        long
    }

    fn direct(&self) -> Result<&Arc<dyn Clock>> {
        self.direct.get().ok_or(named(super::timeline_host::NO_CLOCK))
    }
}

/// An execute of nothing.
fn bare() -> Item<Work> {
    Item { waits: Vec::new(), update: 0, work: None, gpu: false, writes: Vec::new(), ends: true, outside: false }
}

fn filled(spare: &mut Vec<Vec<Option<ID3D12CommandList>>>, lists: &[Option<ID3D12CommandList>]) -> Vec<Option<ID3D12CommandList>> {
    let mut held = spare.pop().unwrap_or_default();
    held.extend_from_slice(lists);
    held
}

/// The value the item signals; 0: none.
fn push(state: &mut State, queue: QueueId, item: Item<Work>) -> Result<u64> {
    Ok(state.timeline.push(queue, item).map_err(stopped)?.unwrap_or(0))
}

/// The direct queue's clock, as the frame's own submitters see it.
impl FenceTimeline for EngineTimeline {
    fn submit(&self, work: &Submit<'_, '_>, booked: &mut dyn FnMut(u64)) -> Result<u64> {
        self.submit_on(QueueId::Direct, work, booked)
    }

    fn completed(&self) -> Result<u64> {
        // SAFETY: a live fence.
        match unsafe { self.direct()?.fence().GetCompletedValue() } {
            u64::MAX => Err(Error::WaitUnsatisfied { step: Step::DeviceLost, value: self.promised(QueueId::Direct) }),
            value => Ok(value),
        }
    }

    fn wait_for(&self, value: u64, timeout_ms: u32) -> Result<()> {
        wait_raw(self.direct()?.fence(), self.promised(QueueId::Direct), value, timeout_ms)
    }

    fn ready_for_extra_present(&self) -> bool {
        let queue = QueueId::Direct;
        self.handed(index(queue), self.promised(queue))
    }

    fn present(&self, call: PresentCall) -> Result<Option<PresentAnswer>> {
        let mut state = self.lock();
        state.presents += 1;
        state.late = None;
        let item = Item { work: Some(Work::Present(call)), ends: false, outside: true, ..bare() };
        state.timeline.push(QueueId::Direct, item).map_err(stopped)?;
        let mut state = self.hand(state)?;
        if state.presents != 0 {
            count!(PRESENT_HELD);
            return Ok(None);
        }
        state.late.take().transpose()
    }

    fn presented(&self, still_ms: u32) -> Result<Option<PresentAnswer>> {
        let mut state = self.lock();
        if state.presents == 0 {
            return state.late.take().transpose();
        }
        drop(state);
        // For the stall report, the whole wait.
        let _waiting = enginehook_contract::progress::waiting("held-present", 0, 0, None);
        let mut made = None;
        // What holds the present is a label or an update, so no fence reaches
        // it; the direct queue's says whether the card still works.
        let waited = fence::wait_while_moving(still_ms, || self.passed(), |ms| {
            let mut state = self.lock();
            if state.presents != 0 {
                state = self.made.wait_timeout(state, Duration::from_millis(u64::from(ms))).0;
            }
            if state.presents != 0 {
                let not_yet = Error::WaitUnsatisfied { step: Step::FenceWait, value: self.promised(QueueId::Direct) };
                return Err(self.completed().err().unwrap_or(not_yet));
            }
            made = state.late.take();
            Ok(())
        });
        match waited {
            Ok(()) => made.transpose(),
            Err(why) if why.is_timeout() => {
                for line in self.held_text().lines() {
                    tracing::error!("{line}");
                }
                crate::measure::gpu_trail::log(PRESENT_HELD_LONG);
                Err(Error::Unsupported { step: Step::Present, shape: PRESENT_HELD_LONG })
            }
            Err(why) => Err(why),
        }
    }
}

#[cfg(test)]
#[path = "tests_engine_timeline.rs"]
mod tests;
