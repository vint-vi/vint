//! The measuring build's work-versus-wait report (module doc of
//! `gpu_time::work`): the statistics heap and the group-count readback,
//! both laid out by program block, the argument-buffer barrier registry, the
//! queue interval collector and the once-per-second `gpu-work` line with
//! `gpu-work.tsv`.
//!
//! Per pass the hot path records one `BeginQuery`/`EndQuery` pair (the
//! partial tier only in one presented frame of `work::STATS_EVERY`); in the
//! full tier only, per sampled mesh execute one 4-byte `CopyBufferRegion`
//! and per mesh execute and per title buffer barrier into
//! indirect-argument access a scan of a small fixed table of atomics.
//! Nothing allocates or formats per call.

use std::io::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use windows::Win32::Graphics::Direct3D12::{
    ID3D12Device, ID3D12GraphicsCommandList, ID3D12QueryHeap, ID3D12Resource, D3D12_HEAP_FLAG_NONE,
    D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_READBACK, D3D12_QUERY_HEAP_DESC, D3D12_QUERY_HEAP_TYPE_PIPELINE_STATISTICS1,
    D3D12_QUERY_TYPE_PIPELINE_STATISTICS1, D3D12_RANGE, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER,
    D3D12_RESOURCE_STATE_COPY_DEST, D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

use super::marker::PassRow;
use super::program::StatsOp;
use super::program_on::BLOCKS;
use super::work::{
    bucket, counted, covered, from_class, intersect, merge, tsv_row, work_line, ArgBuffer, Queues, Stats, BUCKETS, SAMPLES_PER_BLOCK,
    STATS_FIELDS, STATS_PER_BLOCK, TSV_HEADER,
};
use super::Lane;

/// A mapped readback buffer of `bytes`.
pub(super) fn readback(device: &ID3D12Device, bytes: u64) -> windows::core::Result<(ID3D12Resource, *mut u8)> {
    let _doing = enginehook_telemetry::doing::enter(enginehook_telemetry::doing::Doing::Measuring);
    let mut resource: Option<ID3D12Resource> = None;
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
            &mut resource,
        )
    }?;
    let resource = resource.ok_or_else(windows::core::Error::empty)?;
    #[cfg(feature = "diagnostics")]
    crate::measure::debug_name::set(&resource, format_args!("gpu time readback bytes={bytes}"));
    let mut mapped = std::ptr::null_mut();
    let range = D3D12_RANGE { Begin: 0, End: bytes as usize };
    // SAFETY: a live readback buffer, mapped once for the process.
    unsafe { resource.Map(0, Some(&range), Some(&mut mapped)) }?;
    Ok((resource, mapped.cast()))
}

/// The statistics heap: [`STATS_PER_BLOCK`] queries per program block.
struct StatsHeap {
    heap: ID3D12QueryHeap,
    readback: ID3D12Resource,
    mapped: *mut u64,
}

/// The group-count readback: [`SAMPLES_PER_BLOCK`] words per program block.
struct Samples {
    readback: ID3D12Resource,
    mapped: *mut u32,
}

// SAFETY: a block's values are touched by the CPU only while the block is
// reserved (clearing) or read by the program scan under its lock; telemetry
// tolerates a torn read. The COM objects are free-threaded.
unsafe impl Send for StatsHeap {}
// SAFETY: as above.
unsafe impl Sync for StatsHeap {}
// SAFETY: as above.
unsafe impl Send for Samples {}
// SAFETY: as above.
unsafe impl Sync for Samples {}

static STATS: OnceLock<StatsHeap> = OnceLock::new();
static SAMPLES: OnceLock<Samples> = OnceLock::new();
/// The run's `gpu-work.tsv`, once the app named it.
static FILE: OnceLock<PathBuf> = OnceLock::new();

/// Creates the statistics heap and the group-count readback (once).
pub(super) fn init(device: &ID3D12Device) {
    if STATS.get().is_none() {
        let queries = BLOCKS * u32::from(STATS_PER_BLOCK);
        let desc = D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_PIPELINE_STATISTICS1, Count: queries, NodeMask: 0 };
        let mut heap: Option<ID3D12QueryHeap> = None;
        // SAFETY: a live device, a plain descriptor and a live out pointer.
        let made = unsafe { device.CreateQueryHeap(&desc, &mut heap) }
            .and_then(|()| heap.ok_or_else(windows::core::Error::empty))
            .and_then(|heap| {
                let (readback, mapped) = readback(device, u64::from(queries) * STATS_FIELDS as u64 * 8)?;
                Ok(StatsHeap { heap, readback, mapped: mapped.cast() })
            });
        match made {
            Ok(stats) => {
                let _ = STATS.set(stats);
            }
            Err(e) => tracing::warn!(error = %e, "gpu pipeline-statistics heap not created: passes run without statistics"),
        }
    }
    if SAMPLES.get().is_none() {
        match readback(device, u64::from(BLOCKS) * u64::from(SAMPLES_PER_BLOCK) * 4) {
            Ok((readback, mapped)) => {
                let _ = SAMPLES.set(Samples { readback, mapped: mapped.cast() });
            }
            Err(e) => tracing::warn!(error = %e, "gpu mesh group readback not created: group counts unsampled"),
        }
    }
    super::os_util::start();
}

/// Whether passes can carry statistics queries.
pub(super) fn has_stats() -> bool {
    STATS.get().is_some()
}

fn stats_base(block: u32) -> u32 {
    block * u32::from(STATS_PER_BLOCK)
}

fn sample_base(block: u32) -> usize {
    block as usize * usize::from(SAMPLES_PER_BLOCK)
}

/// A reserved block: marks its statistics and samples as not arrived.
pub(super) fn clear_block(block: u32) {
    if let Some(s) = STATS.get() {
        for i in 0..u32::from(STATS_PER_BLOCK) {
            // SAFETY: the slot is inside the mapped buffer; the block is
            // reserved, so no list of its previous use still writes it.
            unsafe { s.mapped.add((stats_base(block) + i) as usize * STATS_FIELDS).write_volatile(u64::MAX) };
        }
    }
    if let Some(s) = SAMPLES.get() {
        for i in 0..usize::from(SAMPLES_PER_BLOCK) {
            // SAFETY: as above.
            unsafe { s.mapped.add(sample_base(block) + i).write_volatile(u32::MAX) };
        }
    }
}

/// Records the cursor's pending statistics operations into `list`.
pub(super) fn record(list: &ID3D12GraphicsCommandList, block: u32, ops: [StatsOp; 2]) {
    let Some(s) = STATS.get() else { return };
    for op in ops {
        // SAFETY: an open list and the live heap; the index is inside it.
        unsafe {
            match op {
                StatsOp::None => {}
                StatsOp::Begin(at) => list.BeginQuery(&s.heap, D3D12_QUERY_TYPE_PIPELINE_STATISTICS1, stats_base(block) + u32::from(at)),
                StatsOp::End(at) => list.EndQuery(&s.heap, D3D12_QUERY_TYPE_PIPELINE_STATISTICS1, stats_base(block) + u32::from(at)),
            }
        }
    }
}

/// Resolves the block's first `used` statistics into its readback range.
pub(super) fn resolve(list: &ID3D12GraphicsCommandList, block: u32, used: u16) {
    let Some(s) = STATS.get() else { return };
    if used == 0 {
        return;
    }
    let start = stats_base(block);
    // SAFETY: an open list, the live heap and readback; the range is inside
    // both and every query in it was begun and ended on this generation.
    unsafe {
        list.ResolveQueryData(
            &s.heap,
            D3D12_QUERY_TYPE_PIPELINE_STATISTICS1,
            start,
            u32::from(used),
            &s.readback,
            u64::from(start) * STATS_FIELDS as u64 * 8,
        )
    };
}

/// Resolves the statistics query ranges (first query, count) into their
/// readback (the partial tier's frame resolve). Every query in them was
/// begun and ended: by an executed generation or by the prime list.
#[cfg(not(feature = "telemetry-full"))]
pub(super) fn resolve_ranges(list: &ID3D12GraphicsCommandList, ranges: &[(u32, u32)]) {
    let Some(s) = STATS.get() else { return };
    for &(first, count) in ranges {
        // SAFETY: an open list, the live heap and readback; the range is
        // inside both (doc above).
        unsafe {
            list.ResolveQueryData(&s.heap, D3D12_QUERY_TYPE_PIPELINE_STATISTICS1, first, count, &s.readback, u64::from(first) * STATS_FIELDS as u64 * 8)
        };
    }
}

/// Begins and ends every statistics query once into `list` (the prime list,
/// a direct list; partial tier).
#[cfg(not(feature = "telemetry-full"))]
pub(super) fn prime(list: &ID3D12GraphicsCommandList) {
    let Some(s) = STATS.get() else { return };
    for at in 0..BLOCKS * u32::from(STATS_PER_BLOCK) {
        // SAFETY: an open direct list and the live heap; the index is inside it.
        unsafe {
            list.BeginQuery(&s.heap, D3D12_QUERY_TYPE_PIPELINE_STATISTICS1, at);
            list.EndQuery(&s.heap, D3D12_QUERY_TYPE_PIPELINE_STATISTICS1, at);
        }
    }
}

/// The statistics of query `at` of `block`, once arrived.
pub(super) fn stats(block: u32, at: u16) -> Option<Stats> {
    let s = STATS.get()?;
    let base = (stats_base(block) + u32::from(at)) as usize * STATS_FIELDS;
    let mut raw = [0u64; STATS_FIELDS];
    for (i, v) in raw.iter_mut().enumerate() {
        // SAFETY: inside the mapped buffer (telemetry tolerates a torn read).
        *v = unsafe { s.mapped.add(base + i).read_volatile() };
    }
    (raw[0] != u64::MAX).then(|| Stats::from_raw(&raw))
}

/// Copies the group count (the record's first word) of a sampled mesh
/// execute into the block's readback; `arguments` is in copy-source access.
pub(super) fn sample_copy(list: &ID3D12GraphicsCommandList, block: u32, at: u16, arguments: &ID3D12Resource, offset: u64) {
    let Some(s) = SAMPLES.get() else { return };
    let dst = (sample_base(block) + usize::from(at)) as u64 * 4;
    // SAFETY: an open list; the readback is a copy destination for its whole
    // life; both ranges are inside their buffers (the record was checked).
    unsafe { list.CopyBufferRegion(&s.readback, dst, arguments, offset, 4) };
}

/// The sampled group count `at` of `block`, once arrived.
pub(super) fn sample(block: u32, at: u16) -> Option<u32> {
    let s = SAMPLES.get()?;
    // SAFETY: inside the mapped buffer.
    let v = unsafe { s.mapped.add(sample_base(block) + usize::from(at)).read_volatile() };
    (v != u32::MAX).then_some(v)
}

// ---- the frame's list ordinals ------------------------------------------

static FRAME_LISTS: AtomicU32 = AtomicU32::new(0);

/// The next list ordinal of this frame (1-based, saturating at 255).
pub(super) fn next_ordinal() -> u8 {
    (FRAME_LISTS.fetch_add(1, Ordering::Relaxed) + 1).min(255) as u8
}

/// One presented frame: ordinals start again.
pub(super) fn frame() {
    FRAME_LISTS.store(0, Ordering::Relaxed);
}

// ---- argument-buffer barriers --------------------------------------------

/// Argument buffers the registry tells apart.
const ARGS: usize = 64;

struct Arg {
    key: AtomicUsize,
    executes: AtomicU64,
    since: AtomicU64,
    barriers: AtomicU64,
    from: [AtomicU64; 7],
    runs: [AtomicU64; BUCKETS],
    max_run: AtomicU64,
}

#[allow(clippy::declare_interior_mutable_const)]
const ARG: Arg = Arg {
    key: AtomicUsize::new(0),
    executes: AtomicU64::new(0),
    since: AtomicU64::new(0),
    barriers: AtomicU64::new(0),
    from: [const { AtomicU64::new(0) }; 7],
    runs: [const { AtomicU64::new(0) }; BUCKETS],
    max_run: AtomicU64::new(0),
};
static REGISTRY: [Arg; ARGS] = [ARG; ARGS];
/// Events on buffers past [`ARGS`].
static ARG_OVERFLOW: AtomicU64 = AtomicU64::new(0);

fn entry(key: usize) -> Option<&'static Arg> {
    for arg in &REGISTRY {
        let at = arg.key.load(Ordering::Acquire);
        if at == key {
            return Some(arg);
        }
        if at == 0 {
            match arg.key.compare_exchange(0, key, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return Some(arg),
                Err(other) if other == key => return Some(arg),
                Err(_) => {}
            }
        }
    }
    ARG_OVERFLOW.fetch_add(1, Ordering::Relaxed);
    None
}

/// One mesh execute reading argument buffer `key`.
pub fn note_execute(key: usize) {
    if key == 0 {
        return;
    }
    if let Some(arg) = entry(key) {
        arg.executes.fetch_add(1, Ordering::Relaxed);
        arg.since.fetch_add(1, Ordering::Relaxed);
    }
}

/// `D3D12_BARRIER_ACCESS_INDIRECT_ARGUMENT`.
const ACCESS_INDIRECT: u32 = 0x200;

/// One title buffer barrier on `resource` with accesses `access`
/// (before, after); counted when it moves into indirect-argument access.
#[inline]
pub fn note_buffer_barrier(resource: usize, access: [u32; 2]) {
    if resource == 0 || access[1] & ACCESS_INDIRECT == 0 || access[0] & ACCESS_INDIRECT != 0 {
        return;
    }
    let Some(arg) = entry(resource) else { return };
    arg.barriers.fetch_add(1, Ordering::Relaxed);
    arg.from[from_class(access[0])].fetch_add(1, Ordering::Relaxed);
    let run = arg.since.swap(0, Ordering::Relaxed);
    arg.runs[bucket(run)].fetch_add(1, Ordering::Relaxed);
    arg.max_run.fetch_max(run, Ordering::Relaxed);
}

/// The period's argument buffers (and resets their counts; keys stay).
pub(super) fn take_args() -> Vec<ArgBuffer> {
    let mut out = Vec::new();
    for arg in &REGISTRY {
        let key = arg.key.load(Ordering::Acquire);
        if key == 0 {
            break;
        }
        let mut a = ArgBuffer {
            key,
            barriers: arg.barriers.swap(0, Ordering::Relaxed),
            executes: arg.executes.swap(0, Ordering::Relaxed),
            max_run: arg.max_run.swap(0, Ordering::Relaxed),
            ..Default::default()
        };
        for (i, n) in arg.from.iter().enumerate() {
            a.from[i] = n.swap(0, Ordering::Relaxed);
        }
        for (i, n) in arg.runs.iter().enumerate() {
            a.runs[i] = n.swap(0, Ordering::Relaxed);
        }
        if a.barriers > 0 || a.executes > 0 {
            out.push(a);
        }
    }
    out
}

// ---- queue intervals -------------------------------------------------------

/// Timed executes kept per queue kind and period.
const INTERVALS: usize = 16_384;

struct Intervals {
    direct: Vec<(u64, u64)>,
    compute: Vec<(u64, u64)>,
    /// The timestamp frequency of each kind (0: none seen).
    frequency: [u64; 2],
    dropped: u64,
}

static INTERVALS_NOW: Mutex<Intervals> =
    Mutex::new(Intervals { direct: Vec::new(), compute: Vec::new(), frequency: [0; 2], dropped: 0 });

/// One timed execute of `lane` from `begin` to `end` (queue ticks).
pub(super) fn note_interval(lane: Lane, frequency: u64, begin: u64, end: u64) {
    let index = match lane {
        Lane::Direct => 0,
        Lane::Compute => 1,
        Lane::Other => return,
    };
    let mut i = INTERVALS_NOW.lock().unwrap_or_else(PoisonError::into_inner);
    i.frequency[index] = frequency;
    let list = if index == 0 { &mut i.direct } else { &mut i.compute };
    if list.capacity() == 0 {
        list.reserve_exact(INTERVALS);
    }
    if list.len() < INTERVALS {
        list.push((begin, end));
    } else {
        i.dropped += 1;
    }
}

/// The period's (direct union, compute union, both busy) in nanoseconds,
/// and clears the collector. `None` when the two clocks differ.
fn take_overlap() -> Option<(u64, u64, u64)> {
    // Swapped out: the queues' executes add to the other pair of lists while
    // this one is merged.
    static SPARE: Mutex<(Vec<(u64, u64)>, Vec<(u64, u64)>)> = Mutex::new((Vec::new(), Vec::new()));
    let mut spare = SPARE.lock().unwrap_or_else(PoisonError::into_inner);
    let (direct, compute) = &mut *spare;
    let frequency = {
        let mut i = INTERVALS_NOW.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::swap(&mut i.direct, direct);
        std::mem::swap(&mut i.compute, compute);
        i.frequency
    };
    let result = if direct.is_empty() || (frequency[1] != 0 && frequency[0] != frequency[1]) {
        None
    } else {
        let d = merge(direct);
        let c = merge(compute);
        let ns = |t: u64| super::ticks_to_ns(t, frequency[0]);
        Some((ns(covered(&direct[..d])), ns(covered(&compute[..c])), ns(intersect(&direct[..d], &compute[..c]))))
    };
    direct.clear();
    compute.clear();
    result
}

// ---- the report ------------------------------------------------------------

/// Names the file the report appends to; once. Truncated with its header.
pub fn set_file(path: PathBuf) {
    if FILE.set(path.clone()).is_ok() {
        let _ = std::fs::write(&path, TSV_HEADER);
    }
}

/// Counter totals the report takes deltas of.
#[derive(Clone, Copy, Default)]
struct Totals([u64; 19]);

fn totals() -> Totals {
    use crate::console::list as l;
    let t = |c: &enginehook_telemetry::Counter| c.totals();
    let (direct, gap, compute) = (t(&super::GPU_DIRECT), t(&super::GPU_DIRECT_GAP), t(&super::GPU_COMPUTE));
    let (ds, cs) = (t(&super::GPU_DIRECT_SUBMITS), t(&super::GPU_COMPUTE_SUBMITS));
    let mesh = t(&l::MESH_BARRIERS);
    Totals([
        direct.units,
        gap.units,
        gap.events,
        ds.events,
        ds.units,
        compute.units,
        cs.events,
        cs.units,
        t(&l::BARRIER_GROUP_CALLS).events,
        t(&l::BARRIERS).events,
        t(&l::BARRIER_BUFFERS).units,
        t(&l::BARRIER_TEXTURES).units,
        t(&l::BARRIER_GLOBALS).units,
        t(&l::BARRIER_SYNC_ALL).units,
        mesh.events,
        mesh.units,
        t(&l::LABEL_ORDERED_WAITS).events,
        t(&l::BARRIERS).units,
        0,
    ])
}

static PREVIOUS: Mutex<Option<Totals>> = Mutex::new(None);

/// Direct passes per `gpu-work` line.
const TOP: usize = 10;

/// The once-per-second report (`marker_on` calls it with its period's rows:
/// `marked` engine passes by time, then the unmarked ones). The line has the
/// marked passes; `gpu-work.tsv` has every direct row that counted work.
pub(super) fn report(rows: &[PassRow], marked: usize, period: u64, elapsed: u64, frames: u64, stats_frames: u64) {
    let now = totals();
    let before = PREVIOUS.lock().unwrap_or_else(PoisonError::into_inner).replace(now).unwrap_or(now);
    let d = |i: usize| now.0[i].wrapping_sub(before.0[i]);
    let q = Queues {
        frames,
        stats_frames,
        direct_busy_ns: d(0),
        direct_gap_ns: d(1),
        direct_gaps: d(2),
        direct_submits: d(3),
        direct_lists: d(4),
        compute_busy_ns: d(5),
        compute_submits: d(6),
        compute_lists: d(7),
        overlap: take_overlap(),
        title_calls: d(8) + d(9),
        title_buffers: d(10) + d(17),
        title_textures: d(11),
        title_globals: d(12),
        title_sync_all: d(13),
        own_mesh_calls: d(14),
        own_mesh_records: d(15),
        own_label: d(16),
        os: super::os_util::read(),
    };
    enginehook_contract::elog!(perf, info, "{}", work_line(&q, &rows[..marked], TOP, elapsed));
    let Some(path) = FILE.get() else { return };
    let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) else {
        return;
    };
    let name = |host| super::pass_on::pipeline_name(host);
    let mut text = String::new();
    let mut shown: Vec<&PassRow> = rows.iter().enumerate().filter(|(at, r)| !r.compute_list && (*at < marked || counted(r))).map(|(_, r)| r).collect();
    shown.sort_by_key(|r| std::cmp::Reverse(r.totals.ns));
    for (rank, row) in shown.into_iter().enumerate() {
        text.push_str(&tsv_row(period, rank + 1, row, frames, stats_frames, &name));
    }
    // A failed write loses a measurement, not the frame.
    let _ = file.write_all(text.as_bytes());
}
