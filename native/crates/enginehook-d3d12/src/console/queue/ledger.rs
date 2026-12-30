//! The submission ledger, in every build: per queue clock what was issued and
//! completed and the last [`KEPT`] issues, each with its lists, the waits
//! handed to the queue before it and the labels it wrote.
//! A report: nothing reads it to
//! decide anything.
//!
//! An **issue** is one `Signal` of a queue's clock. The waits, writes and
//! lists of the issue being built are gathered on the submitting thread
//! without a lock, per native queue (an upload submit runs inside an engine
//! queue's), and enter the ring at the `Signal`: one uncontended lock and one
//! copy of about 700 bytes per issue.
//!
//! [`tick`] runs once a second on the watchdog thread: it reads the completed
//! values (so that a removed device's report has the last ones) and writes the
//! `timeline-held` report, once per stall, when a clock with issued work has
//! not moved for [`HELD_MS`], or a queue has been held on the CPU that long
//! for one label or update, with the GPU trail behind it: whatever ends the
//! game later finds both in the log. A report, never a stop.

use std::cell::RefCell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Once, PoisonError, Weak};

use enginehook_contract::plan::LoadLane;
use enginehook_core::point::{Point, QueueId};
use windows::Win32::Graphics::Direct3D12::{ID3D12CommandList, ID3D12CommandQueue, ID3D12Fence};
use windows::core::Interface as _;

use super::EngineTimeline;
use super::timeline_report::{self, QueueView, View};

/// Issues kept per clock. Per clock, so that the queues that go on cannot push
/// out the issues of the one that stopped.
pub const KEPT: usize = 128;
/// How long a clock with issued work may stand before the report.
pub const HELD_MS: u64 = 5_000;
/// Waits, label writes and list pointers one issue keeps.
pub const WAITS: usize = 16;
pub const WRITES: usize = 32;
pub const LISTS: usize = 4;

const REMOVED: u64 = u64::MAX;

pub(super) fn value_of(point: Point) -> u64 {
    match point {
        Point::Queue(_, value) | Point::Storage(_, value) => value,
    }
}

/// The later of the two when both are of one fence.
fn joined(a: Point, b: Point) -> Option<Point> {
    let same = match (a, b) {
        (Point::Queue(a, _), Point::Queue(b, _)) => a == b,
        (Point::Storage(a, _), Point::Storage(b, _)) => a == b,
        _ => false,
    };
    same.then(|| if value_of(b) > value_of(a) { b } else { a })
}

/// Labels with their values, each once at its highest.
#[derive(Clone, Copy, Debug)]
pub struct Labels<const N: usize> {
    labels: [u8; N],
    values: [u64; N],
    count: u8,
    pub dropped: u16,
}

impl<const N: usize> Labels<N> {
    const EMPTY: Self = Self { labels: [0; N], values: [0; N], count: 0, dropped: 0 };

    pub fn entries(&self) -> impl Iterator<Item = (u8, u64)> + '_ {
        let n = usize::from(self.count);
        self.labels[..n].iter().copied().zip(self.values[..n].iter().copied())
    }

    fn add(&mut self, label: u8, value: u64) {
        let n = usize::from(self.count);
        if let Some(at) = self.labels[..n].iter().position(|&l| l == label) {
            self.values[at] = self.values[at].max(value);
        } else if n < N {
            self.labels[n] = label;
            self.values[n] = value;
            self.count += 1;
        } else {
            self.dropped = self.dropped.saturating_add(1);
        }
    }
}

/// One issue of a clock. A fence is waited once per issue at its highest
/// value; what does not fit is counted as dropped.
#[derive(Clone, Copy, Debug)]
pub struct Issue {
    /// The value signalled.
    pub value: u64,
    /// The order of this issue among every clock's.
    pub order: u64,
    /// `progress::now_ms` at the `Signal`.
    pub at_ms: u64,
    /// Lists executed, and the first [`LISTS`] of their pointers.
    pub lists: u32,
    list: [usize; LISTS],
    waits: [Point; WAITS],
    wait_count: u8,
    pub waits_dropped: u16,
    /// The title's order: the labels its lists waited for, met or not, and
    /// those they wrote.
    pub asked: Labels<WAITS>,
    pub writes: Labels<WRITES>,
}

impl Issue {
    pub const EMPTY: Self = Self {
        value: 0,
        order: 0,
        at_ms: 0,
        lists: 0,
        list: [0; LISTS],
        waits: [Point::Queue(QueueId::Direct, 0); WAITS],
        wait_count: 0,
        waits_dropped: 0,
        asked: Labels::EMPTY,
        writes: Labels::EMPTY,
    };

    pub fn lists_kept(&self) -> &[usize] {
        &self.list[..(self.lists as usize).min(LISTS)]
    }

    pub fn waits(&self) -> &[Point] {
        &self.waits[..usize::from(self.wait_count)]
    }

    pub fn add_list(&mut self, list: usize) {
        if let Some(slot) = self.list.get_mut(self.lists as usize) {
            *slot = list;
        }
        self.lists = self.lists.saturating_add(1);
    }

    pub fn add_wait(&mut self, point: Point) {
        let n = usize::from(self.wait_count);
        for kept in &mut self.waits[..n] {
            if let Some(joined) = joined(*kept, point) {
                *kept = joined;
                return;
            }
        }
        match self.waits.get_mut(n) {
            Some(slot) => {
                *slot = point;
                self.wait_count += 1;
            }
            None => self.waits_dropped = self.waits_dropped.saturating_add(1),
        }
    }
}

thread_local! {
    /// The issues this thread is building, keyed by native queue (0: free).
    static BUILDING: RefCell<[(usize, Issue); 4]> = const { RefCell::new([(0, Issue::EMPTY); 4]) };
}

fn building(queue: &ID3D12CommandQueue, add: impl FnOnce(&mut Issue)) {
    let key = queue.as_raw() as usize;
    BUILDING.with(|slots| {
        let mut slots = slots.borrow_mut();
        // A full table (queues with no clock never commit) gives up the
        // first entry: only a report's detail.
        let at = slots.iter().position(|s| s.0 == key).or_else(|| slots.iter().position(|s| s.0 == 0)).unwrap_or(0);
        let slot = &mut slots[at];
        if slot.0 != key {
            *slot = (key, Issue::EMPTY);
        }
        add(&mut slot.1);
    });
}

/// The lists of one `ExecuteCommandLists` on `queue`.
pub(crate) fn executed(queue: &ID3D12CommandQueue, lists: &[Option<ID3D12CommandList>]) {
    building(queue, |issue| {
        for list in lists.iter().flatten() {
            issue.add_list(list.as_raw() as usize);
        }
    });
}

/// A `Wait` handed to `queue`.
pub(crate) fn waited(queue: &ID3D12CommandQueue, point: Point) {
    building(queue, |issue| issue.add_wait(point));
}

/// The next work of `queue` waited for `label` to reach `value`.
pub(crate) fn asked(queue: &ID3D12CommandQueue, label: u8, value: u64) {
    building(queue, |issue| issue.asked.add(label, value));
}

/// `queue` was handed the work that writes `label` = `value`.
pub(crate) fn wrote(queue: &ID3D12CommandQueue, label: u8, value: u64) {
    building(queue, |issue| issue.writes.add(label, value));
}

/// What the ledger keeps of one clock.
pub(crate) struct Tracked {
    queue: QueueId,
    fence: ID3D12Fence,
    issued: AtomicU64,
    /// Highest completed value read.
    completed: AtomicU64,
    /// The completed value at the last look ([`Tracked::stood`]).
    looked: AtomicU64,
    /// `now_ms` when the clock last moved or had nothing left.
    moved_ms: AtomicU64,
    told: AtomicBool,
    ring: Mutex<VecDeque<Issue>>,
}

static ORDER: AtomicU64 = AtomicU64::new(0);
static CLOCKS: Mutex<Vec<Weak<Tracked>>> = Mutex::new(Vec::new());
/// `now_ms` of the last look at every clock of a living device.
static LOOKED_MS: AtomicU64 = AtomicU64::new(0);
/// The timelines of the devices alive now; each belongs to its frame host.
static TIMELINES: Mutex<Vec<Weak<EngineTimeline>>> = Mutex::new(Vec::new());

/// Lists a device's `timeline` for the reports, for as long as it lives.
pub(crate) fn watch(timeline: &Arc<EngineTimeline>) {
    let mut timelines = TIMELINES.lock().unwrap_or_else(PoisonError::into_inner);
    timelines.retain(|t| t.strong_count() != 0);
    timelines.push(Arc::downgrade(timeline));
}

impl Tracked {
    /// A clock of `queue` over `fence`, listed for the reports.
    pub(crate) fn new(queue: QueueId, fence: ID3D12Fence) -> Arc<Self> {
        static TICK: Once = Once::new();
        TICK.call_once(|| enginehook_contract::watchdog::set_tick(tick));
        let tracked = Arc::new(Self {
            queue,
            fence,
            issued: AtomicU64::new(0),
            completed: AtomicU64::new(0),
            looked: AtomicU64::new(0),
            moved_ms: AtomicU64::new(0),
            told: AtomicBool::new(false),
            ring: Mutex::new(VecDeque::with_capacity(KEPT)),
        });
        let mut clocks = CLOCKS.lock().unwrap_or_else(PoisonError::into_inner);
        clocks.retain(|c| c.strong_count() != 0);
        clocks.push(Arc::downgrade(&tracked));
        tracked
    }

    pub(crate) fn queue(&self) -> QueueId {
        self.queue
    }

    /// The `Signal` of `value` was handed to `queue`: the issue the calling
    /// thread built for it enters the ring.
    pub(crate) fn issue(&self, queue: &ID3D12CommandQueue, value: u64) {
        let key = queue.as_raw() as usize;
        let mut issue = BUILDING.with(|slots| {
            let mut slots = slots.borrow_mut();
            slots.iter_mut().find(|s| s.0 == key).map_or(Issue::EMPTY, |slot| {
                slot.0 = 0;
                slot.1
            })
        });
        issue.value = value;
        issue.order = ORDER.fetch_add(1, Ordering::Relaxed) + 1;
        issue.at_ms = enginehook_contract::progress::now_ms();
        let mut ring = self.ring.lock().unwrap_or_else(PoisonError::into_inner);
        if ring.len() == KEPT {
            ring.pop_front();
        }
        ring.push_back(issue);
        self.issued.fetch_max(value, Ordering::AcqRel);
    }

    /// The completed value: read from the host, or the last one read once
    /// the device is removed. Whether it is removed.
    fn read(&self) -> (u64, bool) {
        // SAFETY: a live fence.
        let raw = unsafe { self.fence.GetCompletedValue() };
        if raw == REMOVED {
            return (self.completed.load(Ordering::Acquire), true);
        }
        (self.completed.fetch_max(raw, Ordering::AcqRel).max(raw), false)
    }

    /// One look at `now_ms`: the milliseconds the clock has stood with work
    /// left, 0 when it moved or has none.
    fn stood(&self, now_ms: u64) -> u64 {
        let (completed, removed) = self.read();
        let before = self.looked.swap(completed, Ordering::AcqRel);
        if !removed && (completed != before || completed >= self.issued.load(Ordering::Acquire)) {
            self.moved_ms.store(now_ms, Ordering::Release);
            self.told.store(false, Ordering::Release);
            return 0;
        }
        match self.moved_ms.load(Ordering::Acquire) {
            // Never looked at before: the clock starts now.
            0 => {
                self.moved_ms.store(now_ms, Ordering::Release);
                0
            }
            moved => now_ms.saturating_sub(moved),
        }
    }

    fn view(&self, now_ms: u64) -> QueueView {
        let (completed, removed) = self.read();
        let issued = self.issued.load(Ordering::Acquire);
        let moved = self.moved_ms.load(Ordering::Acquire);
        QueueView {
            queue: self.queue,
            issued,
            completed,
            removed,
            read_ms_ago: if removed { now_ms.saturating_sub(LOOKED_MS.load(Ordering::Relaxed)) } else { 0 },
            still_ms: if completed >= issued || moved == 0 { 0 } else { now_ms.saturating_sub(moved) },
            issues: self.ring.lock().unwrap_or_else(PoisonError::into_inner).iter().copied().collect(),
        }
    }
}

fn clocks() -> Vec<Arc<Tracked>> {
    CLOCKS.lock().unwrap_or_else(PoisonError::into_inner).iter().filter_map(Weak::upgrade).collect()
}

/// Per compute queue the value it finished and the last [`KEPT`] issues.
#[cfg(feature = "telemetry")]
pub(crate) fn compute_work() -> Vec<(QueueId, u64, Vec<Issue>)> {
    let compute = clocks().into_iter().filter(|clock| matches!(clock.queue, QueueId::Compute(_)));
    compute.map(|clock| (clock.queue, clock.read().0, clock.ring.lock().unwrap_or_else(PoisonError::into_inner).iter().copied().collect())).collect()
}

fn timelines() -> Vec<Arc<EngineTimeline>> {
    TIMELINES.lock().unwrap_or_else(PoisonError::into_inner).iter().filter_map(Weak::upgrade).collect()
}

/// The DirectStorage lanes' fences, with their last completed values.
static STORAGE_SEEN: [AtomicU64; LoadLane::COUNT] = [const { AtomicU64::new(0) }; LoadLane::COUNT];
static STORAGE: Mutex<[Option<ID3D12Fence>; LoadLane::COUNT]> = Mutex::new([const { None }; LoadLane::COUNT]);

/// Names a DirectStorage lane's fence for the reports; what was read of the
/// fence before it is forgotten.
pub(crate) fn storage_lane(lane: LoadLane, fence: &ID3D12Fence) {
    let mut fences = STORAGE.lock().unwrap_or_else(PoisonError::into_inner);
    fences[lane as usize] = Some(fence.clone());
    STORAGE_SEEN[lane as usize].store(0, Ordering::Release);
}

/// The DirectStorage lanes' completed values, kept as the last ones for a
/// removed device.
fn storage() -> [u64; LoadLane::COUNT] {
    let fences = STORAGE.lock().unwrap_or_else(PoisonError::into_inner);
    std::array::from_fn(|lane| {
        // SAFETY: a live fence.
        match fences[lane].as_ref().map(|fence| unsafe { fence.GetCompletedValue() }) {
            Some(raw) if raw != REMOVED => STORAGE_SEEN[lane].fetch_max(raw, Ordering::AcqRel).max(raw),
            _ => STORAGE_SEEN[lane].load(Ordering::Acquire),
        }
    })
}

/// The report's facts now.
fn view(clocks: &[Arc<Tracked>], timelines: &[Arc<EngineTimeline>], now_ms: u64) -> View {
    let mut queues: Vec<QueueView> = clocks.iter().map(|c| c.view(now_ms)).collect();
    queues.sort_by_key(|q| q.queue.to_string());
    // One in use leaves the whole answer open: a queue it holds would read as
    // one with nothing held.
    let held = timelines.iter().map(|t| t.held_now(now_ms)).collect();
    View { now_ms, queues, storage: storage(), held }
}

/// One look over `clocks` at `now_ms`: the report when one of them newly
/// stood [`HELD_MS`].
pub(crate) fn look(clocks: &[Arc<Tracked>], timelines: &[Arc<EngineTimeline>], now_ms: u64) -> Option<String> {
    let mut held = false;
    for clock in clocks {
        if clock.stood(now_ms) >= HELD_MS && !clock.told.swap(true, Ordering::AcqRel) {
            held = true;
        }
    }
    if held {
        return Some(timeline_report::render(&view(clocks, timelines, now_ms)));
    }
    // Keeps the last values of the storage fences too.
    storage();
    None
}

/// The watchdog's once-a-second look.
fn tick() {
    let now_ms = enginehook_contract::progress::now_ms();
    if !crate::removal::lost() {
        LOOKED_MS.store(now_ms, Ordering::Relaxed);
    }
    let (clocks, timelines) = (clocks(), timelines());
    let waits = timelines.iter().filter(|t| t.held_long(now_ms, HELD_MS)).count() != 0;
    let report = look(&clocks, &timelines, now_ms)
        .or_else(|| waits.then(|| timeline_report::render(&view(&clocks, &timelines, now_ms))));
    if let Some(report) = report {
        for line in report.lines() {
            tracing::error!("{line}");
        }
        for line in crate::measure::gpu_trail::report() {
            tracing::error!("GPU trail: {line}");
        }
    }
}

/// The report as it stands, for a failure another detector saw.
#[cold]
pub(crate) fn report() -> String {
    timeline_report::render(&view(&clocks(), &timelines(), enginehook_contract::progress::now_ms()))
}

/// [`report`] into the log, at the failure `at`.
#[cold]
pub(crate) fn log(at: &'static str) {
    for line in report().lines() {
        tracing::error!(at, "{line}");
    }
}

#[cfg(test)]
#[path = "tests_ledger.rs"]
mod tests;
