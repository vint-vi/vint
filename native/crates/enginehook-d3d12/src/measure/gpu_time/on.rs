//! The measuring build's timestamp queries (module doc of `gpu_time`).

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU8, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use enginehook_telemetry::count;
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D12::{
    ID3D12CommandAllocator, ID3D12CommandList, ID3D12CommandQueue, ID3D12Device, ID3D12Fence,
    ID3D12GraphicsCommandList, ID3D12QueryHeap, ID3D12Resource, D3D12_COMMAND_LIST_TYPE,
    D3D12_FENCE_FLAG_NONE, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_READBACK,
    D3D12_QUERY_HEAP_DESC, D3D12_QUERY_HEAP_TYPE_TIMESTAMP, D3D12_QUERY_TYPE_TIMESTAMP, D3D12_RANGE,
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

use super::{
    classify_gap, cpu_to_gpu, gap, interval, slot_free, ticks_to_ns, GapKind, Lane, SpanKind,
    GPU_DIRECT_GAP_BOUNDARY, GPU_DIRECT_GAP_CPU_LATE, GPU_DIRECT_GAP_WAIT, GPU_ACCEL_BLAS, GPU_ACCEL_DECODE, GPU_ACCEL_REFIT, GPU_ACCEL_REHYDRATE, GPU_ACCEL_TLAS,
    GPU_COMPANION_COPY, GPU_COMPUTE, GPU_COMPUTE_SUBMITS, GPU_DIRECT_SUBMITS, GPU_COMPUTE_GAP, GPU_DIRECT, GPU_DIRECT_GAP, GPU_OTHER, GPU_READBACK_COPY,
    GPU_SPAN_LOST, GPU_UNTIMED, SLOTS, SPAN_SLOTS,
};

/// A timestamp heap of `count` queries and a mapped readback buffer for them.
pub(super) struct Queries {
    /// Diagnostics build: the readback's range, named for the address report.
    #[cfg(feature = "diagnostics")]
    _named: crate::measure::va_check::NamedRange,
    pub(super) heap: ID3D12QueryHeap,
    pub(super) readback: ID3D12Resource,
    mapped: *mut u64,
}

impl Queries {
    pub(super) fn create(device: &ID3D12Device, count: u32) -> windows::core::Result<Self> {
        let desc = D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: count, NodeMask: 0 };
        let _doing = enginehook_telemetry::doing::enter(enginehook_telemetry::doing::Doing::Measuring);
        let mut heap: Option<ID3D12QueryHeap> = None;
        // SAFETY: a live device, a plain descriptor and a live out pointer.
        unsafe { device.CreateQueryHeap(&desc, &mut heap) }?;
        let heap = heap.ok_or_else(windows::core::Error::empty)?;
        let bytes = u64::from(count) * 8;
        let mut readback: Option<ID3D12Resource> = None;
        // SAFETY: plain descriptors and a live out pointer.
        unsafe {
            device.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: bytes,
                    Height: 1,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    ..Default::default()
                },
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut readback,
            )
        }?;
        let readback = readback.ok_or_else(windows::core::Error::empty)?;
        #[cfg(feature = "diagnostics")]
        crate::measure::debug_name::set(&readback, format_args!("gpu time timestamps bytes={bytes}"));
        let mut mapped = std::ptr::null_mut();
        let range = D3D12_RANGE { Begin: 0, End: bytes as usize };
        // SAFETY: a live readback buffer, mapped once for the process.
        unsafe { readback.Map(0, Some(&range), Some(&mut mapped)) }?;
        Ok(Self {
            #[cfg(feature = "diagnostics")]
            _named: crate::measure::va_check::named(&readback, "gpu-time-readback"),
            heap,
            readback,
            mapped: mapped.cast(),
        })
    }

    /// The resolved pair at query `2 * slot`.
    fn pair(&self, slot: usize) -> (u64, u64) {
        // SAFETY: `slot` is inside the mapped buffer; the GPU wrote it (or
        // writes it concurrently: telemetry tolerates a torn read).
        unsafe { (self.mapped.add(2 * slot).read_volatile(), self.mapped.add(2 * slot + 1).read_volatile()) }
    }

    /// The resolved value `at`.
    #[cfg_attr(feature = "telemetry-full", allow(dead_code))]
    pub(super) fn value(&self, at: usize) -> u64 {
        // SAFETY: as `pair`; `at` is inside the mapped buffer.
        unsafe { self.mapped.add(at).read_volatile() }
    }

    /// Zeroes `count` values from value `first`.
    pub(super) fn clear_range(&self, first: usize, count: usize) {
        for at in first..first + count {
            // SAFETY: as `pair`; the range is inside the mapped buffer.
            unsafe { self.mapped.add(at).write_volatile(0) };
        }
    }

    /// Copies `count` values from value `first`.
    pub(super) fn values(&self, first: usize, count: usize) -> Vec<u64> {
        // SAFETY: as `pair`; the range is inside the mapped buffer.
        (first..first + count).map(|at| unsafe { self.mapped.add(at).read_volatile() }).collect()
    }

    fn clear(&self, slot: usize) {
        // SAFETY: as `pair`; the CPU may write a mapped readback buffer.
        unsafe {
            self.mapped.add(2 * slot).write_volatile(0);
            self.mapped.add(2 * slot + 1).write_volatile(0);
        }
    }

    /// Records the end of pair `slot`: its second timestamp and the resolve.
    fn record_end(&self, list: &ID3D12GraphicsCommandList, slot: u32) {
        // SAFETY: an open list, a live heap and buffer; the indices are
        // inside both.
        unsafe {
            list.EndQuery(&self.heap, D3D12_QUERY_TYPE_TIMESTAMP, 2 * slot + 1);
            list.ResolveQueryData(&self.heap, D3D12_QUERY_TYPE_TIMESTAMP, 2 * slot, 2, &self.readback, 16 * u64::from(slot));
        }
    }

    fn record_begin(&self, list: &ID3D12GraphicsCommandList, slot: u32) {
        // SAFETY: an open list and a live heap; the index is inside it.
        unsafe { list.EndQuery(&self.heap, D3D12_QUERY_TYPE_TIMESTAMP, 2 * slot) };
    }
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn QueryPerformanceCounter(count: *mut i64) -> i32;
    fn QueryPerformanceFrequency(frequency: *mut i64) -> i32;
}

/// The CPU clock `GetClockCalibration` pairs with the GPU timestamp.
pub(super) fn qpc() -> u64 {
    let mut now = 0i64;
    // SAFETY: a live out pointer; the call cannot fail on Windows XP and later.
    unsafe { QueryPerformanceCounter(&mut now) };
    now.max(0) as u64
}

pub(super) fn qpc_frequency() -> u64 {
    let mut frequency = 0i64;
    // SAFETY: as `qpc`.
    unsafe { QueryPerformanceFrequency(&mut frequency) };
    frequency.max(0) as u64
}

/// Executes between two `GetClockCalibration`s (drift between them is far
/// below the gaps measured).
pub(super) const CALIBRATE_EVERY: u64 = 256;

/// Queues whose timed executes classify their gaps; a queue `Wait` names its
/// queue here ([`note_wait`]).
const WAIT_QUEUES: usize = 8;
static WAIT_QUEUE: [AtomicUsize; WAIT_QUEUES] = [const { AtomicUsize::new(0) }; WAIT_QUEUES];
static WAIT_LANE: [std::sync::OnceLock<Lane>; WAIT_QUEUES] = [const { std::sync::OnceLock::new() }; WAIT_QUEUES];
static WAIT_OPEN: [AtomicBool; WAIT_QUEUES] = [const { AtomicBool::new(false) }; WAIT_QUEUES];

/// A queue `Wait(fence, value)` just issued on `queue`: when the fence has
/// not reached `value` yet, the queue's next timed execute counts as waiting
/// (`gpu/direct-gap-wait`). A queue without a timer is ignored. `label`
/// names a label's fence.
pub fn note_wait(queue: &ID3D12CommandQueue, fence: &ID3D12Fence, value: u64, label: Option<u8>) {
    let raw = queue.as_raw() as usize;
    let Some(index) = WAIT_QUEUE.iter().position(|q| q.load(Ordering::Relaxed) == raw) else {
        return;
    };
    // SAFETY: a live fence.
    let completed = unsafe { fence.GetCompletedValue() };
    #[cfg(not(feature = "telemetry-full"))]
    super::executes_on::op(index, match (label.is_some(), completed < value) {
        (true, true) => 'W',
        (true, false) => 'w',
        (false, true) => 'O',
        (false, false) => 'o',
    }, label);
    #[cfg(feature = "telemetry-full")]
    let _ = label;
    if completed < value {
        WAIT_OPEN[index].store(true, Ordering::Release);
        enginehook_telemetry::hitch::queue_wait(lane_name(queue), fence.as_raw() as usize, value);
    }
}

/// A label `Signal` just issued on `queue`, for the sampled execute timeline
/// (`gpu_time::executes_on`).
pub fn note_signal(queue: &ID3D12CommandQueue, label: u8) {
    #[cfg(not(feature = "telemetry-full"))]
    {
        let raw = queue.as_raw() as usize;
        if let Some(index) = WAIT_QUEUE.iter().position(|q| q.load(Ordering::Relaxed) == raw) {
            super::executes_on::op(index, 's', Some(label));
        }
    }
    #[cfg(feature = "telemetry-full")]
    let _ = (queue, label);
}

/// The lane of a timed queue for the hitch report (`""`: not a timed one).
pub fn lane_name(queue: &ID3D12CommandQueue) -> &'static str {
    let raw = queue.as_raw() as usize;
    let index = WAIT_QUEUE.iter().position(|q| q.load(Ordering::Relaxed) == raw);
    index.and_then(|i| WAIT_LANE[i].get()).map_or("", |lane| name_of(*lane))
}

fn name_of(lane: Lane) -> &'static str {
    match lane {
        Lane::Direct => "direct",
        Lane::Compute => "compute",
        Lane::Other => "other",
    }
}

/// Gives the hitch report the GPU time of one execute of `lane` on the CPU's
/// clock, from the frequencies and the calibration `(gpu, cpu)`.
pub(super) fn report_busy(lane: Lane, (gpu_rate, cpu_rate): (u64, u64), (gpu, cpu): (u64, u64), (begin, end): (u64, u64)) {
    if gpu == 0 || gpu_rate == 0 || interval(begin, end).is_none() {
        return;
    }
    let at = |t: u64| {
        let past = (i128::from(t) - i128::from(gpu)) * i128::from(cpu_rate) / i128::from(gpu_rate);
        u64::try_from(i128::from(cpu) + past).unwrap_or(0)
    };
    enginehook_telemetry::hitch::gpu(name_of(lane), at(begin), at(end));
}

/// Registers `queue` for [`note_wait`]; `None` when every entry is taken.
pub(super) fn register_waits(queue: &ID3D12CommandQueue, lane: Lane) -> Option<usize> {
    let raw = queue.as_raw() as usize;
    let at = WAIT_QUEUE.iter().position(|q| q.compare_exchange(0, raw, Ordering::AcqRel, Ordering::Acquire).is_ok() || q.load(Ordering::Acquire) == raw)?;
    let _ = WAIT_LANE[at].set(lane);
    Some(at)
}

/// Whether an open queue `Wait` preceded this execute of the queue at
/// registry entry `waits` (and closes it).
pub(super) fn take_wait(waits: Option<usize>) -> bool {
    waits.is_some_and(|i| WAIT_OPEN[i].swap(false, Ordering::AcqRel))
}

/// An untimed execute owns the wait before it: the next timed one starts clean.
pub(super) fn drop_wait(waits: Option<usize>) {
    if let Some(i) = waits {
        WAIT_OPEN[i].store(false, Ordering::Release);
    }
}

/// One read execute of `lane`, submitted for `frame`, folded into its
/// per-frame span; a finished frame goes to `frame-times.tsv`. Only the
/// direct and compute queues have per-frame rows.
pub(super) fn frame_fold(lane: Lane, frequency: u64, span: &mut super::frame_span::FrameSpan, frame: u64, pair: Option<(u64, u64)>) {
    use enginehook_telemetry::frame_times::{gpu, GpuFrame, GpuLane};
    let lane = match lane {
        Lane::Direct => GpuLane::Direct,
        Lane::Compute => GpuLane::Compute,
        Lane::Other => return,
    };
    if let Some(done) = span.fold(frame, pair) {
        gpu(GpuFrame {
            lane,
            frame: done.frame,
            span_ns: done.span.map(|ticks| ticks_to_ns(ticks, frequency)),
            busy_ns: ticks_to_ns(done.busy, frequency),
            untimed: done.untimed,
        });
    }
}

/// Counts one `ExecuteCommandLists` of `lane` carrying `lists` lists.
pub(super) fn count_submits(lane: Lane, lists: usize) {
    match lane {
        Lane::Direct => count!(GPU_DIRECT_SUBMITS, lists as u64),
        Lane::Compute => count!(GPU_COMPUTE_SUBMITS, lists as u64),
        Lane::Other => {}
    }
}

/// One read execute of `lane` from `begin` to `end` (queue ticks): its busy
/// time, its interval for the overlap, and the gap since `last_end` (0: no
/// gap is measured into it) classified by its CPU submission time
/// `submitted` and its `waited` flag. Moves `last_end` to its end.
pub(super) fn account(lane: Lane, frequency: u64, last_end: &mut u64, (begin, end): (u64, u64), submitted: u64, waited: bool) {
    if let Some(ticks) = interval(begin, end) {
        lane_count(lane, ticks_to_ns(ticks, frequency));
        super::work_on::note_interval(lane, frequency, begin, end);
    }
    if let Some(ticks) = gap(*last_end, begin) {
        let ns = ticks_to_ns(ticks, frequency);
        gap_count(lane, ns);
        if let Some(kind) = classify_gap(*last_end, submitted, waited) {
            gap_kind_count(lane, kind, ns);
        }
    }
    *last_end = if end >= begin { end } else { 0 };
}

fn gap_kind_count(lane: Lane, kind: GapKind, ns: u64) {
    if lane != Lane::Direct {
        return;
    }
    match kind {
        GapKind::Boundary => count!(GPU_DIRECT_GAP_BOUNDARY, ns),
        GapKind::CrossQueueWait => count!(GPU_DIRECT_GAP_WAIT, ns),
        GapKind::CpuLate => count!(GPU_DIRECT_GAP_CPU_LATE, ns),
    }
}

fn gap_count(lane: Lane, ns: u64) {
    match lane {
        Lane::Direct => count!(GPU_DIRECT_GAP, ns),
        Lane::Compute => count!(GPU_COMPUTE_GAP, ns),
        Lane::Other => {}
    }
}

fn lane_count(lane: Lane, ns: u64) {
    match lane {
        Lane::Direct => count!(GPU_DIRECT, ns),
        Lane::Compute => count!(GPU_COMPUTE, ns),
        Lane::Other => count!(GPU_OTHER, ns),
    }
}

struct State {
    /// The newest sequence number executed (and signalled on the fence).
    next: u64,
    /// The newest sequence number read.
    read: u64,
    /// The end timestamp of execute `read` (0: unknown), where the next gap
    /// starts.
    last_end: u64,
    /// An untimed execute ran since the last timed one.
    untimed_since: bool,
    /// Per slot: an untimed execute ran right before this slot's execute, so
    /// no gap is measured into it.
    after_untimed: Vec<bool>,
    /// The execute's list array, reused.
    lists: Vec<Option<ID3D12CommandList>>,
    /// Per slot: the CPU submission time on the GPU scale (0: unknown).
    submitted: Vec<u64>,
    /// Per slot: an open queue `Wait` was issued before the execute.
    waited: Vec<bool>,
    /// The newest `GetClockCalibration` (GPU, QPC), 0 before the first.
    calibration: (u64, u64),
    /// Per slot: the frame index the execute was submitted for.
    frames: Vec<u64>,
    /// The frame the read executes fold into (`frame-times.tsv`).
    span: super::frame_span::FrameSpan,
}

/// One timed queue (module doc of `gpu_time`, "Queues"): the frame timer of
/// the partial tier's direct and compute queues (`frame_on`), the bracket
/// timer otherwise.
pub(crate) enum QueueTimer {
    Bracket(BracketTimer),
    #[cfg(not(feature = "telemetry-full"))]
    Frame(super::frame_on::FrameTimer),
}

impl QueueTimer {
    /// The timer for `queue` (lists of `kind`), or `None` (logged once) when
    /// the host refuses a piece of it: the queue then runs untimed.
    pub(crate) fn create(device: &ID3D12Device, queue: &ID3D12CommandQueue, kind: D3D12_COMMAND_LIST_TYPE, lane: Lane) -> Option<Self> {
        #[cfg(not(feature = "telemetry-full"))]
        if matches!(lane, Lane::Direct | Lane::Compute) {
            return super::frame_on::FrameTimer::create(device, queue, kind, lane)
                .inspect_err(|e| tracing::warn!(lane = ?lane, error = %e, "gpu timer not created: the queue runs untimed"))
                .ok()
                .map(Self::Frame);
        }
        BracketTimer::try_create(device, queue, kind, lane)
            .inspect_err(|e| tracing::warn!(lane = ?lane, error = %e, "gpu timer not created: the queue runs untimed"))
            .ok()
            .map(Self::Bracket)
    }

    /// Executes `lists` on `queue`, timed; never waits.
    pub(crate) fn execute(&self, queue: &ID3D12CommandQueue, lists: &[Option<ID3D12CommandList>]) {
        match self {
            Self::Bracket(timer) => timer.execute(queue, lists),
            #[cfg(not(feature = "telemetry-full"))]
            Self::Frame(timer) => timer.execute(queue, lists),
        }
    }
}

/// A queue timed by pre-recorded begin and end lists around every execute.
pub(crate) struct BracketTimer {
    lane: Lane,
    frequency: u64,
    queries: Queries,
    fence: ID3D12Fence,
    /// Per slot the closed begin and end lists, executed again and again.
    pairs: Vec<[Option<ID3D12CommandList>; 2]>,
    _allocator: ID3D12CommandAllocator,
    state: Mutex<State>,
    /// QPC ticks per second.
    cpu_frequency: u64,
    /// This queue's entry in the wait registry ([`note_wait`]).
    waits: Option<usize>,
    /// The QPC tick the cross-queue timeline calibrates this queue again at
    /// (0: not yet).
    #[cfg(feature = "telemetry-full")]
    timeline_due: std::sync::atomic::AtomicU64,
}

// SAFETY: the mapped pointer is read/written only under `state` (queues) and
// the COM objects are free-threaded.
unsafe impl Send for BracketTimer {}
// SAFETY: as above.
unsafe impl Sync for BracketTimer {}

impl BracketTimer {
    fn try_create(device: &ID3D12Device, queue: &ID3D12CommandQueue, kind: D3D12_COMMAND_LIST_TYPE, lane: Lane) -> windows::core::Result<Self> {
        let _doing = enginehook_telemetry::doing::enter(enginehook_telemetry::doing::Doing::CommandTimers);
        // SAFETY: a live queue.
        let frequency = unsafe { queue.GetTimestampFrequency() }?;
        let queries = Queries::create(device, 2 * SLOTS as u32)?;
        // SAFETY: a live device.
        let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }?;
        // SAFETY: a live device.
        let allocator: ID3D12CommandAllocator = unsafe { device.CreateCommandAllocator(kind) }?;
        crate::machine::memory::shared_ledger::object(crate::machine::memory::shared_ledger::Item::OtherAllocators, &allocator, 0);
        let mut pairs = Vec::with_capacity(SLOTS as usize);
        for slot in 0..SLOTS as u32 {
            // One allocator records every list once; none is ever reset.
            // SAFETY: a live device and allocator; each list is closed
            // before the next is created.
            let begin: ID3D12GraphicsCommandList = unsafe { device.CreateCommandList(0, kind, &allocator, None) }?;
            queries.record_begin(&begin, slot);
            // SAFETY: the open list.
            unsafe { begin.Close() }?;
            // SAFETY: as above.
            let end: ID3D12GraphicsCommandList = unsafe { device.CreateCommandList(0, kind, &allocator, None) }?;
            queries.record_end(&end, slot);
            // SAFETY: the open list.
            unsafe { end.Close() }?;
            pairs.push([Some(begin.cast()?), Some(end.cast()?)]);
        }
        let state = Mutex::new(State {
            next: 0,
            read: 0,
            last_end: 0,
            untimed_since: false,
            after_untimed: vec![false; SLOTS as usize],
            lists: Vec::new(),
            submitted: vec![0; SLOTS as usize],
            waited: vec![false; SLOTS as usize],
            calibration: (0, 0),
            frames: vec![0; SLOTS as usize],
            span: super::frame_span::FrameSpan::default(),
        });
        let waits = register_waits(queue, lane);
        Ok(Self { lane, frequency, queries, fence, pairs, _allocator: allocator, state, cpu_frequency: qpc_frequency(),
            waits,
            #[cfg(feature = "telemetry-full")]
            timeline_due: std::sync::atomic::AtomicU64::new(0),
        })
    }

    /// Executes `lists` on `queue` between the slot's begin and end lists
    /// and signals the timer fence; reads the slots finished so far first.
    /// A slot still in use runs the lists untimed. Never waits.
    pub(crate) fn execute(&self, queue: &ID3D12CommandQueue, lists: &[Option<ID3D12CommandList>]) {
        count_submits(self.lane, lists.len());
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        // SAFETY: a live fence.
        let completed = unsafe { self.fence.GetCompletedValue() };
        let seq = state.next + 1;
        if completed == u64::MAX || !slot_free(seq, completed, SLOTS) {
            count!(GPU_UNTIMED);
            // An untimed execute sits between the neighbours: no gap across it.
            state.untimed_since = true;
            drop_wait(self.waits);
            // SAFETY: closed lists of the queue's type (the caller's contract).
            unsafe { queue.ExecuteCommandLists(lists) };
            return;
        }
        self.read_upto(&mut state, completed);
        let slot = ((seq - 1) % SLOTS) as usize;
        state.after_untimed[slot] = std::mem::take(&mut state.untimed_since);
        if seq % CALIBRATE_EVERY == 1 {
            let (mut gpu, mut cpu) = (0u64, 0u64);
            // SAFETY: a live queue and two live out pointers.
            if unsafe { queue.GetClockCalibration(&mut gpu, &mut cpu) }.is_ok() {
                state.calibration = (gpu, cpu);
            }
        }
        state.waited[slot] = take_wait(self.waits);
        state.frames[slot] = enginehook_telemetry::frame_times::frame_index();
        state.submitted[slot] = cpu_to_gpu(qpc(), state.calibration, self.frequency, self.cpu_frequency).unwrap_or(0);
        let pair = &self.pairs[slot];
        let mut batch = std::mem::take(&mut state.lists);
        batch.push(pair[0].clone());
        batch.extend(lists.iter().cloned());
        batch.push(pair[1].clone());
        // SAFETY: closed lists of the queue's type; the pair's previous use
        // completed (`slot_free`).
        unsafe { queue.ExecuteCommandLists(&batch) };
        #[cfg(feature = "telemetry-full")]
        if matches!(self.lane, Lane::Direct | Lane::Compute) {
            super::lists_on::note_execute(self as *const Self as usize, seq, self.lane == Lane::Compute, lists);
            self.calibrate_timeline(queue);
        }
        batch.clear();
        state.lists = batch;
        // SAFETY: a live queue and fence.
        if unsafe { queue.Signal(&self.fence, seq) }.is_err() {
            enginehook_telemetry::once! { tracing::warn!(lane = ?self.lane, "gpu timer signal refused"); }
        }
        state.next = seq;
    }

    /// The cross-queue timeline's calibration of this queue: at the first
    /// timed execute and every `RECALIBRATE_SECS`; one QPC read otherwise.
    #[cfg(feature = "telemetry-full")]
    fn calibrate_timeline(&self, queue: &ID3D12CommandQueue) {
        let now = super::timeline_on::now();
        if now >= self.timeline_due.load(Ordering::Relaxed)
            && super::timeline_on::calibrate(self as *const Self as usize, self.lane == Lane::Compute, queue, self.frequency)
        {
            self.timeline_due.store(super::timeline_on::due_after(now), Ordering::Relaxed);
        }
    }

    fn read_upto(&self, state: &mut State, completed: u64) {
        let last = completed.min(state.next);
        while state.read < last {
            state.read += 1;
            let slot = ((state.read - 1) % SLOTS) as usize;
            let (begin, end) = self.queries.pair(slot);
            #[cfg(feature = "telemetry-full")]
            if interval(begin, end).is_some() {
                super::lists_on::timer_read(self as *const Self as usize, state.read, begin, end);
            }
            report_busy(self.lane, (self.frequency, self.cpu_frequency), state.calibration, (begin, end));
            if state.after_untimed[slot] {
                state.last_end = 0;
            }
            account(self.lane, self.frequency, &mut state.last_end, (begin, end), state.submitted[slot], state.waited[slot]);
            let frame = state.frames[slot];
            frame_fold(self.lane, self.frequency, &mut state.span, frame, Some((begin, end)));
        }
    }
}

/// The span heap (module doc of `gpu_time`, "Spans").
struct Spans {
    queries: Queries,
    frequency: u64,
    /// Per slot: 0 free, else the armed [`SpanKind`] code.
    armed: Vec<AtomicU8>,
    next: AtomicU32,
}

// SAFETY: the mapped pointer's slots are claimed through `armed`; telemetry
// tolerates a torn read. The COM objects are free-threaded.
unsafe impl Send for Spans {}
// SAFETY: as above.
unsafe impl Sync for Spans {}

static SPANS: OnceLock<Spans> = OnceLock::new();

fn code(kind: SpanKind) -> u8 {
    match kind {
        SpanKind::AccelBlas => 1,
        SpanKind::AccelRehydrate => 2,
        SpanKind::CompanionCopy => 3,
        SpanKind::ReadbackCopy => 4,
        SpanKind::AccelDecode => 5,
        SpanKind::AccelTlas => 6,
        SpanKind::AccelRefit => 7,
    }
}

impl Spans {
    /// Reads `slot` if its two values arrived; answers whether it is free.
    fn read(&self, slot: usize) -> bool {
        let kind = self.armed[slot].load(Ordering::Acquire);
        if kind == 0 {
            return true;
        }
        let (begin, end) = self.queries.pair(slot);
        let (Some(ticks), true) = (interval(begin, end), end != 0) else {
            return false;
        };
        if self.armed[slot].compare_exchange(kind, 0, Ordering::AcqRel, Ordering::Acquire).is_ok() {
            let ns = ticks_to_ns(ticks, self.frequency);
            match kind {
                1 => count!(GPU_ACCEL_BLAS, ns),
                2 => count!(GPU_ACCEL_REHYDRATE, ns),
                3 => count!(GPU_COMPANION_COPY, ns),
                5 => count!(GPU_ACCEL_DECODE, ns),
                6 => count!(GPU_ACCEL_TLAS, ns),
                7 => count!(GPU_ACCEL_REFIT, ns),
                _ => count!(GPU_READBACK_COPY, ns),
            }
        }
        true
    }
}

/// Creates the span heap on `device` with the timestamp frequency of
/// `queue` (the frame's direct queue); once, a later call is ignored.
pub fn init(device: &ID3D12Device, queue: &ID3D12CommandQueue) {
    if SPANS.get().is_some() {
        return;
    }
    // SAFETY: a live queue.
    let made = unsafe { queue.GetTimestampFrequency() }.and_then(|frequency| {
        Ok(Spans {
            queries: Queries::create(device, 2 * SPAN_SLOTS)?,
            frequency,
            armed: (0..SPAN_SLOTS).map(|_| AtomicU8::new(0)).collect(),
            next: AtomicU32::new(0),
        })
    });
    match made {
        Ok(spans) => {
            #[cfg(feature = "telemetry-full")]
            super::pass_on::init(device, spans.frequency);
            super::program_on::init(device, spans.frequency);
            #[cfg(feature = "telemetry-full")]
            super::lists_on::init(device, spans.frequency);
            super::work_on::init(device);
            super::cull_on::init(device);
            #[cfg(feature = "telemetry-full")]
            super::indirect_groups::init(device);
            #[cfg(not(feature = "telemetry-full"))]
            super::frame_on::init(device, queue);
            let _ = SPANS.set(spans);
        }
        Err(e) => tracing::warn!(error = %e, "gpu span heap not created: injected work runs untimed"),
    }
}

/// A span armed in a list ([`span_begin`]).
pub struct Span {
    slot: Option<u32>,
}

impl Span {
    /// Ends the span in `list` (the list [`span_begin`] armed it in).
    pub fn end(self, list: &ID3D12GraphicsCommandList) {
        if let (Some(slot), Some(spans)) = (self.slot, SPANS.get()) {
            spans.queries.record_end(list, slot);
        }
    }
}

/// Arms a span of `kind` in `list`: clears its readback slot and records the
/// first timestamp. Every 64th span reads the finished ones.
pub fn span_begin(list: &ID3D12GraphicsCommandList, kind: SpanKind) -> Span {
    let Some(spans) = SPANS.get() else { return Span { slot: None } };
    let slot = spans.next.fetch_add(1, Ordering::Relaxed) % SPAN_SLOTS;
    if slot % 64 == 0 {
        for other in 0..SPAN_SLOTS as usize {
            spans.read(other);
        }
    }
    if !spans.read(slot as usize) {
        count!(GPU_SPAN_LOST);
    }
    spans.queries.clear(slot as usize);
    spans.armed[slot as usize].store(code(kind), Ordering::Release);
    spans.queries.record_begin(list, slot);
    Span { slot: Some(slot) }
}

#[cfg(test)]
#[path = "tests_on.rs"]
mod tests;
