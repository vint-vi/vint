//! The partial measuring tier's queue timing (module doc of
//! `gpu_time::stamps`): the part rings, the prime list and the frame timer
//! of the direct and compute queues.
//!
//! Per native list part two `EndQuery` (open, close) and, at the close, one
//! map insert under a lock. Per execute one lock of the part map, one of the
//! program heap while blocks wait, one while read stretches wait, and the
//! timer's own. Per presented frame
//! and queue one small resolve list recorded from a ring of
//! [`RESOLVERS`] and put in front of that queue's execute. Nothing waits on
//! the GPU: a resolve list still in flight is skipped, the work it would
//! have resolved waits for the next one.

use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{LazyLock, Mutex, OnceLock, PoisonError};

use enginehook_telemetry::count;
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D12::{
    ID3D12CommandAllocator, ID3D12CommandList, ID3D12CommandQueue, ID3D12Device, ID3D12Fence, ID3D12GraphicsCommandList,
    D3D12_COMMAND_LIST_TYPE, D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_FENCE_FLAG_NONE, D3D12_QUERY_TYPE_TIMESTAMP,
};

use super::exposed::Part;
use super::frame_span::FrameSpan;
use super::on::{account, count_submits, frame_fold, drop_wait, qpc, qpc_frequency, register_waits, report_busy, take_wait, Queries, CALIBRATE_EVERY};
use super::program_on::Pending;
use super::stamps::{close_query, open_query, part_ranges, widen, Carriers, Exec, EXECS, RING};
use super::unmarked::{Gaps, Head, Stretch, What};
use super::{cpu_to_gpu, interval, ticks_to_ns, Lane, GPU_UNTIMED};

/// Resolve lists per frame timer (in flight at once at most).
const RESOLVERS: usize = 4;

/// One list kind's part ring: its timestamps and the part each slot holds.
struct Ring {
    queries: Queries,
    next: AtomicU64,
    ids: Box<[AtomicU64]>,
    /// The part whose timestamps each slot's readback holds for certain: its
    /// execute was read behind the timer's fence.
    read: Box<[AtomicU64]>,
}

/// A closed part until an execute carries its list: its ring and what the
/// timer's list queue keeps of it.
type Closed = (usize, Listed);

/// One list of an execute: its part id (0: not a part of the queue's ring),
/// its head (`None`: a marker write ended it, the program block has it) and
/// the acceleration-structure work it recorded (`exposed::ACCEL_NAMES`).
#[derive(Clone, Copy, Debug, Default)]
struct Listed {
    id: u64,
    head: Option<Head>,
    accel: u8,
}

/// The open timestamp of a part, as far as it is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Opened {
    /// Its execute was not read yet.
    Waiting,
    At(u64),
    /// A newer part took its slot.
    Lost,
}

// SAFETY: the mapped values are read only for a part whose resolve completed
// (`stamps::Carriers`); telemetry tolerates a torn read. The COM objects are
// free-threaded.
unsafe impl Send for Ring {}
// SAFETY: as above.
unsafe impl Sync for Ring {}

/// The direct ring and the compute ring.
static RINGS: OnceLock<[Ring; 2]> = OnceLock::new();
/// Closed parts by their native list, until an execute carries the list.
static PARTS: LazyLock<Mutex<HashMap<usize, Closed>>> = LazyLock::new(|| Mutex::new(HashMap::with_capacity(1024)));
/// Entries of `PARTS` (the execute hook's fast test).
static PARTS_WAITING: AtomicUsize = AtomicUsize::new(0);

/// The prime list until its fence passed.
struct Prime {
    _allocator: ID3D12CommandAllocator,
    _list: ID3D12GraphicsCommandList,
    fence: ID3D12Fence,
}

// SAFETY: free-threaded COM objects, touched under the lock only.
unsafe impl Send for Prime {}

static PRIME: Mutex<Option<Prime>> = Mutex::new(None);
static PRIMED: AtomicBool = AtomicBool::new(false);

fn ring(device: &ID3D12Device) -> windows::core::Result<Ring> {
    Ok(Ring {
        queries: Queries::create(device, (2 * RING) as u32)?,
        next: AtomicU64::new(0),
        ids: (0..RING).map(|_| AtomicU64::new(0)).collect(),
        read: (0..RING).map(|_| AtomicU64::new(0)).collect(),
    })
}

/// Creates the part rings and executes the prime list on `queue` (the
/// frame's direct queue): every query a frame resolve may cover is written
/// once, so no resolve reads an unwritten query. Once; after the program
/// and statistics heaps exist.
pub(super) fn init(device: &ID3D12Device, queue: &ID3D12CommandQueue) {
    if RINGS.get().is_some() {
        return;
    }
    match ring(device).and_then(|direct| Ok([direct, ring(device)?])) {
        Ok(rings) => {
            let _ = RINGS.set(rings);
        }
        Err(e) => {
            tracing::warn!(error = %e, "gpu part rings not created: direct and compute executes run untimed");
            return;
        }
    }
    if let Err(e) = start_prime(device, queue) {
        tracing::warn!(error = %e, "gpu prime list refused: frame resolves never start");
    }
}

fn start_prime(device: &ID3D12Device, queue: &ID3D12CommandQueue) -> windows::core::Result<()> {
    let _doing = enginehook_telemetry::doing::enter(enginehook_telemetry::doing::Doing::CommandTimers);
    // SAFETY: a live device.
    let allocator: ID3D12CommandAllocator = unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }?;
    crate::machine::memory::shared_ledger::object(crate::machine::memory::shared_ledger::Item::OtherAllocators, &allocator, 0);
    // SAFETY: a live device and allocator.
    let list: ID3D12GraphicsCommandList = unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None) }?;
    for ring in RINGS.get().into_iter().flatten() {
        for at in 0..(2 * RING) as u32 {
            // SAFETY: an open list and a live heap; the index is inside it.
            unsafe { list.EndQuery(&ring.queries.heap, D3D12_QUERY_TYPE_TIMESTAMP, at) };
        }
    }
    super::program_on::prime(&list);
    super::work_on::prime(&list);
    // SAFETY: the open list.
    unsafe { list.Close() }?;
    // SAFETY: a live device.
    let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }?;
    // SAFETY: a closed direct list on the direct queue, then a signal.
    unsafe {
        queue.ExecuteCommandLists(&[Some(list.cast::<ID3D12CommandList>()?)]);
        queue.Signal(&fence, 1)?;
    }
    *PRIME.lock().unwrap_or_else(PoisonError::into_inner) = Some(Prime { _allocator: allocator, _list: list, fence });
    Ok(())
}

/// Whether the prime list completed (then it is released). Never waits.
fn primed() -> bool {
    if PRIMED.load(Ordering::Acquire) {
        return true;
    }
    let mut prime = PRIME.lock().unwrap_or_else(PoisonError::into_inner);
    let done = prime.as_ref().is_some_and(|p| {
        // SAFETY: a live fence.
        let value = unsafe { p.fence.GetCompletedValue() };
        // `u64::MAX` is a removed device, not a completion.
        value >= 1 && value != u64::MAX
    });
    if done {
        *prime = None;
        PRIMED.store(true, Ordering::Release);
    }
    done
}

/// A native list part opens in `list` (a compute list when `compute`): its
/// open timestamp. The part id, 0 without rings.
pub fn open(list: &ID3D12GraphicsCommandList, compute: bool) -> u64 {
    let Some(rings) = RINGS.get() else { return 0 };
    let ring = &rings[usize::from(compute)];
    let id = ring.next.fetch_add(1, Ordering::Relaxed) + 1;
    ring.ids[(id % RING) as usize].store(id, Ordering::Release);
    // SAFETY: an open list and the live heap; the index is inside it.
    unsafe { list.EndQuery(&ring.queries.heap, D3D12_QUERY_TYPE_TIMESTAMP, open_query(id)) };
    id
}

/// Part `id` closes: its close timestamp as the list's last command, and the
/// list waits for the execute that carries it. `head` is the part's head when
/// no marker write ended it, `accel` its acceleration-structure work.
pub fn close(list: &ID3D12GraphicsCommandList, compute: bool, id: u64, head: Option<Head>, accel: u8) {
    let Some(rings) = RINGS.get().filter(|_| id != 0) else { return };
    let ring = &rings[usize::from(compute)];
    // SAFETY: an open list and the live heap; the index is inside it.
    unsafe { list.EndQuery(&ring.queries.heap, D3D12_QUERY_TYPE_TIMESTAMP, close_query(id)) };
    let key = list.cast::<ID3D12CommandList>().map(|l| l.as_raw() as usize).unwrap_or(0);
    if key != 0 {
        let mut parts = PARTS.lock().unwrap_or_else(PoisonError::into_inner);
        parts.insert(key, (usize::from(compute), Listed { id, head, accel }));
        PARTS_WAITING.store(parts.len(), Ordering::Relaxed);
    }
}

/// The parts one execute carries, as [`take_parts`] found them.
#[derive(Clone, Copy, Default)]
struct Taken {
    /// The open part of the first list and the close part of the last, when
    /// both are parts of the queue's ring.
    bounds: Option<(u64, u64)>,
    /// The lowest and highest part, for the resolve range.
    range: Option<(u64, u64)>,
    /// Lists appended to the queue.
    lists: u32,
}

/// The parts of `lists` leave the map; each list goes to `out` in order (id
/// 0: not a part of ring `ring`).
fn take_parts(ring: usize, lists: &[Option<ID3D12CommandList>], out: &mut VecDeque<Listed>) -> Taken {
    let mut taken = Taken::default();
    if PARTS_WAITING.load(Ordering::Relaxed) == 0 {
        return taken;
    }
    let mut parts = PARTS.lock().unwrap_or_else(PoisonError::into_inner);
    let (mut first, mut last) = (0, 0);
    for (at, list) in lists.iter().enumerate() {
        let part = list.as_ref().and_then(|l| parts.remove(&(l.as_raw() as usize))).filter(|part| part.0 == ring);
        let listed = part.map_or(Listed::default(), |part| part.1);
        let id = listed.id;
        if at == 0 {
            first = id;
        }
        last = id;
        if id != 0 {
            taken.range = Some(widen(taken.range, (id, id)));
        }
        out.push_back(listed);
    }
    PARTS_WAITING.store(parts.len(), Ordering::Relaxed);
    taken.lists = lists.len() as u32;
    taken.bounds = (first != 0 && last != 0).then_some((first, last));
    taken
}

/// The open timestamp of part `id` of the direct (or compute) ring, once its
/// execute was read.
pub(super) fn opened(compute: bool, id: u64) -> Opened {
    let ring = usize::from(compute);
    let Some(r) = RINGS.get().map(|r| &r[ring]) else { return Opened::Lost };
    let slot = (id % RING) as usize;
    if r.read[slot].load(Ordering::Acquire) != id {
        return if r.ids[slot].load(Ordering::Acquire) == id { Opened::Waiting } else { Opened::Lost };
    }
    match stamp(ring, id, false) {
        0 => Opened::Lost,
        at => Opened::At(at),
    }
}

/// The close timestamp of part `id` once [`opened`] answered `At` (0: lost).
pub(super) fn closed(compute: bool, id: u64) -> u64 {
    stamp(usize::from(compute), id, true)
}

/// The resolved open (or close) timestamp of part `id` of ring `ring`; 0
/// when its slot holds a newer part.
fn stamp(ring: usize, id: u64, close: bool) -> u64 {
    let Some(ring) = RINGS.get().map(|r| &r[ring]) else { return 0 };
    if ring.ids[(id % RING) as usize].load(Ordering::Acquire) != id {
        return 0;
    }
    ring.queries.value(if close { close_query(id) } else { open_query(id) } as usize)
}

struct Resolver {
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    plain: Option<ID3D12CommandList>,
}

struct State {
    next: u64,
    last_end: u64,
    calibration: (u64, u64),
    execs: VecDeque<Exec>,
    carriers: Carriers,
    /// Per resolver: the execute that carried its last use.
    in_flight: [u64; RESOLVERS],
    /// The presented frame of the newest resolve.
    resolved_frame: u64,
    /// Parts and blocks of executes since the newest resolve.
    parts: Option<(u64, u64)>,
    blocks: Vec<Pending>,
    /// The lists of `execs`, in order.
    lists: VecDeque<Listed>,
    /// The frame the read executes fold into (`frame-times.tsv`).
    span: FrameSpan,
    /// Scratch, reused.
    stretches: Vec<Stretch>,
    fresh: Vec<Pending>,
    keys: Vec<(u32, u16)>,
    ranges: Vec<(u32, u32)>,
    batch: Vec<Option<ID3D12CommandList>>,
}

/// The partial tier's timer of a direct or compute queue (module doc).
pub(crate) struct FrameTimer {
    lane: Lane,
    ring: usize,
    frequency: u64,
    cpu_frequency: u64,
    fence: ID3D12Fence,
    waits: Option<usize>,
    resolvers: Vec<Resolver>,
    state: Mutex<State>,
}

// SAFETY: the state is touched under its lock; the COM objects are
// free-threaded.
unsafe impl Send for FrameTimer {}
// SAFETY: as above.
unsafe impl Sync for FrameTimer {}

impl FrameTimer {
    pub(super) fn create(device: &ID3D12Device, queue: &ID3D12CommandQueue, kind: D3D12_COMMAND_LIST_TYPE, lane: Lane) -> windows::core::Result<Self> {
        let _doing = enginehook_telemetry::doing::enter(enginehook_telemetry::doing::Doing::CommandTimers);
        // SAFETY: a live queue.
        let frequency = unsafe { queue.GetTimestampFrequency() }?;
        // SAFETY: a live device.
        let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }?;
        let mut resolvers = Vec::with_capacity(RESOLVERS);
        for _ in 0..RESOLVERS {
            // SAFETY: a live device.
            let allocator: ID3D12CommandAllocator = unsafe { device.CreateCommandAllocator(kind) }?;
            crate::machine::memory::shared_ledger::object(crate::machine::memory::shared_ledger::Item::OtherAllocators, &allocator, 0);
            // SAFETY: a live device and allocator.
            let list: ID3D12GraphicsCommandList = unsafe { device.CreateCommandList(0, kind, &allocator, None) }?;
            // SAFETY: the open list.
            unsafe { list.Close() }?;
            let plain = Some(list.cast::<ID3D12CommandList>()?);
            resolvers.push(Resolver { allocator, list, plain });
        }
        let state = State {
            next: 0,
            last_end: 0,
            calibration: (0, 0),
            execs: VecDeque::with_capacity(EXECS),
            carriers: Carriers::default(),
            in_flight: [0; RESOLVERS],
            resolved_frame: u64::MAX,
            parts: None,
            blocks: Vec::with_capacity(1024),
            lists: VecDeque::with_capacity(4096),
            stretches: Vec::with_capacity(256),
            span: FrameSpan::default(),
            fresh: Vec::with_capacity(64),
            keys: Vec::with_capacity(1024),
            ranges: Vec::with_capacity(256),
            batch: Vec::with_capacity(64),
        };
        Ok(Self {
            lane,
            ring: usize::from(lane == Lane::Compute),
            frequency,
            cpu_frequency: qpc_frequency(),
            fence,
            waits: register_waits(queue, lane),
            resolvers,
            state: Mutex::new(state),
        })
    }

    /// Executes `lists` on `queue`; once per presented frame the resolve of
    /// the work executed before goes in front of them. Reads the executes
    /// whose resolve completed first. Never waits.
    pub(crate) fn execute(&self, queue: &ID3D12CommandQueue, lists: &[Option<ID3D12CommandList>]) {
        count_submits(self.lane, lists.len());
        let mut guard = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let st = &mut *guard;
        // SAFETY: a live fence.
        let completed = unsafe { self.fence.GetCompletedValue() };
        if completed == u64::MAX {
            count!(GPU_UNTIMED);
            // SAFETY: closed lists of the queue's type (the caller's contract).
            unsafe { queue.ExecuteCommandLists(lists) };
            return;
        }
        self.read(st, completed);
        let seq = st.next + 1;
        let taken = take_parts(self.ring, lists, &mut st.lists);
        let parts = taken.bounds;
        super::program_on::executed(lists, &mut st.fresh);
        if seq % CALIBRATE_EVERY == 1 {
            let (mut gpu, mut cpu) = (0u64, 0u64);
            // SAFETY: a live queue and two live out pointers.
            if unsafe { queue.GetClockCalibration(&mut gpu, &mut cpu) }.is_ok() {
                st.calibration = (gpu, cpu);
            }
        }
        let waited = if parts.is_some() {
            take_wait(self.waits)
        } else {
            count!(GPU_UNTIMED);
            drop_wait(self.waits);
            false
        };
        let at = qpc();
        let submitted = cpu_to_gpu(at, st.calibration, self.frequency, self.cpu_frequency).unwrap_or(0);
        if st.execs.len() >= EXECS {
            // The resolves are that far behind: the oldest is given up.
            let gone = st.execs.pop_front().map_or(0, |e| e.lists as usize);
            st.lists.drain(..gone);
            st.last_end = 0;
            count!(GPU_UNTIMED);
        }
        let frame_index = enginehook_telemetry::frame_times::frame_index();
        let at_ns = (u128::from(at) * 1_000_000_000 / u128::from(self.cpu_frequency.max(1))) as u64;
        super::executes_on::submitted(frame_index, self.waits, seq, lists.len(), at_ns);
        let carried = st.lists.len() - taken.lists as usize;
        super::barriers_on::executed(self.lane == Lane::Compute, seq, st.lists.range(carried..).map(|l| l.id));
        let frame = super::marker_on::presented();
        st.execs.push_back(Exec { seq, frame: frame_index, parts, submitted, waited, presented: frame, lists: taken.lists });
        let due = frame != st.resolved_frame && (st.parts.is_some() || !st.blocks.is_empty());
        match due.then(|| self.record(st, completed, seq)).flatten() {
            Some(resolve) => {
                let mut batch = std::mem::take(&mut st.batch);
                batch.push(Some(resolve));
                batch.extend(lists.iter().cloned());
                // SAFETY: closed lists of the queue's type; the resolve
                // list's previous use completed (`record`).
                unsafe { queue.ExecuteCommandLists(&batch) };
                batch.clear();
                st.batch = batch;
                st.carriers.push(seq, seq - 1);
                st.resolved_frame = frame;
            }
            // SAFETY: closed lists of the queue's type.
            None => unsafe { queue.ExecuteCommandLists(lists) },
        }
        // This execute's work waits for the next resolve, behind it on the queue.
        if let Some(range) = taken.range {
            st.parts = Some(widen(st.parts, range));
        }
        st.blocks.append(&mut st.fresh);
        // SAFETY: a live queue and fence.
        if unsafe { queue.Signal(&self.fence, seq) }.is_err() {
            enginehook_telemetry::once! { tracing::warn!(lane = ?self.lane, "gpu timer signal refused"); }
        }
        st.next = seq;
    }

    /// Records the resolve of the parts and blocks executed so far into a
    /// free resolver; `None` (the work waits) before the prime list
    /// completed, with every resolver in flight, or when the host refuses.
    fn record(&self, st: &mut State, completed: u64, seq: u64) -> Option<ID3D12CommandList> {
        if !primed() {
            return None;
        }
        let at = st.in_flight.iter().position(|&carrier| carrier <= completed)?;
        let r = &self.resolvers[at];
        let _doing = enginehook_telemetry::doing::enter(enginehook_telemetry::doing::Doing::CommandTimers);
        // SAFETY: the allocator's previous list completed (`in_flight`).
        unsafe { r.allocator.Reset() }.ok()?;
        // SAFETY: a closed list and its reset allocator.
        unsafe { r.list.Reset(&r.allocator, None) }.ok()?;
        if let (Some((lo, hi)), Some(ring)) = (st.parts.take(), RINGS.get().map(|r| &r[self.ring])) {
            for (first, count) in part_ranges(lo, hi).into_iter().flatten() {
                // SAFETY: an open list, the live ring heap and readback; the
                // range is inside both and every query in it was written.
                unsafe { r.list.ResolveQueryData(&ring.queries.heap, D3D12_QUERY_TYPE_TIMESTAMP, first, count, &ring.queries.readback, 8 * u64::from(first)) };
            }
        }
        super::program_on::resolve(&r.list, &mut st.blocks, &mut st.keys, &mut st.ranges);
        // SAFETY: the open list.
        if unsafe { r.list.Close() }.is_err() {
            enginehook_telemetry::once! { tracing::warn!(lane = ?self.lane, "gpu resolve list close refused: its values are lost"); }
            return None;
        }
        st.in_flight[at] = seq;
        r.plain.clone()
    }

    /// Accounts the executes whose resolve completed, in order.
    fn read(&self, st: &mut State, completed: u64) {
        let readable = st.carriers.advance(completed);
        while let Some(e) = st.execs.front().copied().filter(|e| e.seq <= readable) {
            st.execs.pop_front();
            self.read_lists(st, &e);
            match e.parts {
                Some((open, close)) => {
                    let pair = (stamp(self.ring, open, false), stamp(self.ring, close, true));
                    account(self.lane, self.frequency, &mut st.last_end, pair, e.submitted, e.waited);
                    report_busy(self.lane, (self.frequency, self.cpu_frequency), st.calibration, pair);
                    frame_fold(self.lane, self.frequency, &mut st.span, e.frame, Some(pair));
                    let span = self.cpu_span(st.calibration, pair);
                    super::executes_on::timed(e.frame, self.waits, e.seq, span);
                    if self.lane == Lane::Direct {
                        super::exposed_on::direct(e.frame, span);
                    }
                }
                // An untimed execute sits between its neighbours: no gap across it.
                None => {
                    st.last_end = 0;
                    frame_fold(self.lane, self.frequency, &mut st.span, e.frame, None);
                    if self.lane == Lane::Direct {
                        super::exposed_on::direct(e.frame, None);
                    }
                }
            }
        }
        super::program_on::stretches(self.lane == Lane::Compute, &mut st.stretches);
    }

    /// An ordered timestamp pair of this queue on the CPU's clock.
    fn cpu_span(&self, calibration: (u64, u64), (begin, end): (u64, u64)) -> Option<(u64, u64)> {
        interval(begin, end)?;
        let at = |ticks| super::exposed::to_cpu_ns(ticks, calibration, self.frequency, self.cpu_frequency);
        at(begin).zip(at(end))
    }

    /// The lists of the read execute `e`: the heads no marker write ended
    /// and the gaps between parts, as stretches; the other parts' open
    /// timestamps become readable for the program scan.
    fn read_lists(&self, st: &mut State, e: &Exec) {
        let Some(ring) = RINGS.get().map(|r| &r[self.ring]) else { return };
        let mut gaps = Gaps::default();
        let calibration = st.calibration;
        let mut last_close = None;
        for Listed { id, head, accel } in st.lists.drain(..e.lists as usize) {
            if id == 0 {
                if self.lane == Lane::Compute {
                    super::exposed_on::compute(e.frame, None);
                }
                gaps.next(None);
                continue;
            }
            ring.read[(id % RING) as usize].store(id, Ordering::Release);
            let (open, close) = (stamp(self.ring, id, false), stamp(self.ring, id, true));
            let ticks = interval(open, close);
            if self.lane == Lane::Compute {
                let span = self.cpu_span(calibration, (open, close));
                super::exposed_on::compute(e.frame, span.map(|(begin, end)| Part { frame: e.frame, begin, end, accel }));
            }
            gaps.next(ticks.map(|_| (open, close)));
            let gap = last_close.and_then(|from| Some((from, open, interval(from, open)?)));
            last_close = ticks.map(|_| close);
            for (gap, (from, to, ticks)) in [(true, gap), (false, ticks.map(|t| (open, close, t)))].into_iter().filter_map(|(gap, p)| Some((gap, p?))) {
                let ns = ticks_to_ns(ticks, self.frequency);
                if super::stops::long(ns) {
                    super::stops::note(self.lane, e.frame, gap, ns, self.cpu_span(calibration, (from, to)));
                }
            }
            if let (Some(head), Some(ticks)) = (head, ticks) {
                let ns = ticks_to_ns(ticks, self.frequency);
                st.stretches.push(Stretch { what: What::Head(head), ns, n: 1, max_ns: ns, frame: e.presented });
            }
        }
        for (what, (ticks, n, max)) in [What::ListGap, What::ForeignLists].into_iter().zip(gaps.sums) {
            if n > 0 {
                let (ns, max_ns) = (ticks_to_ns(ticks, self.frequency), ticks_to_ns(max, self.frequency));
                st.stretches.push(Stretch { what, ns, n, max_ns, frame: e.presented });
            }
        }
    }
}
