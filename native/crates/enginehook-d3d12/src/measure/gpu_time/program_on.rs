//! The measuring build's program blocks (module doc of `gpu_time::program`):
//! the one program heap and its blocks, as the recording and submitting
//! threads use them. The partial tier uses the same blocks for the engine
//! passes only.
//!
//! The heap holds [`BLOCKS`] blocks of [`PER_BLOCK`] timestamps and one
//! persistently mapped readback buffer. A list generation reserves a free
//! block at its first call, stamps run boundaries with `EndQuery` and
//! resolves the used range once at its close. A generation that finds no free
//! block runs untimed and is counted (`untimed`). Nothing here allocates,
//! locks or formats per call: the hot path is the list's own cursor and one
//! `EndQuery` per pass, mesh run or (detail generations only) program run
//! boundary.
//!
//! The same blocks carry the engine passes (`gpu_time::marker`): a closed
//! block keeps its passes next to its runs.
//!
//! **Reading** the blocks, the sums and the reports are the reader thread's
//! (`gpu_time::reader_on`). The lock here ([`Heap::inner`]) is shared by
//! every recording thread and the submitting one, so what it covers is a few
//! moves: no read of values, no sum, no driver call, no log line, no file.
//!
//! The partial tier resolves nothing at the close: the closed block waits,
//! keyed by its closing list, for the execute that carries the list
//! ([`executed`]); the queue's frame timer resolves the executed blocks once
//! per presented frame in its own small list, adjacent full blocks as one range
//! ([`resolve`], `gpu_time::stamps`). The full tier resolves at the close.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::Instant;

#[cfg(not(feature = "telemetry-full"))]
use std::collections::HashMap;
#[cfg(not(feature = "telemetry-full"))]
use std::sync::atomic::AtomicUsize;

#[cfg(not(feature = "telemetry-full"))]
use windows::core::Interface;
#[cfg(not(feature = "telemetry-full"))]
use windows::Win32::Graphics::Direct3D12::ID3D12CommandList;
use windows::Win32::Graphics::Direct3D12::{ID3D12Device, ID3D12GraphicsCommandList, D3D12_QUERY_TYPE_TIMESTAMP};

use super::blocks::Blocks;
use super::marker::PassSpan;
use super::marker_on;
use super::mesh::{MeshRun, MeshSpan};
use super::on::Queries;
use super::program::{detail_frame, Cursor, Run, PER_BLOCK, TSV_HEADER};
use super::reader_on;
use super::tally::Done;
use super::unmarked::MarkedHead;

/// Blocks in the program heap (262144 timestamps, 2 MiB of readback).
pub const BLOCKS: u32 = 512;

/// What a generation closed with, for the reader.
pub(super) struct Closed {
    /// Timestamps used in the block.
    pub used: u16,
    pub runs: Vec<Run>,
    pub passes: Vec<PassSpan>,
    /// The presented frame it closed in.
    pub frame: u64,
    /// Its mesh executes and runs (`gpu_time::mesh`).
    pub mesh: Vec<MeshSpan>,
    pub mesh_runs: Vec<MeshRun>,
    /// The heads its first timestamps end (`gpu_time::unmarked`).
    pub heads: Vec<MarkedHead>,
    /// What its stretches counted (`gpu_time::tally`).
    pub done: Done,
}

/// What the closes and the frame timers count for the report without a
/// block. The reader swaps it with an empty one, so both keep their room.
#[derive(Default)]
pub(super) struct Left {
    /// A list closed since the last round.
    pub closed: bool,
    pub overflow: u64,
    pub untimed: u64,
    pub untimed_heap: u64,
    pub pass_overflow: u64,
    /// Of generations whose block was given up while they recorded.
    pub lost_runs: u64,
    pub lost_passes: u64,
    pub lost_mesh_runs: u64,
    /// Mesh executes recorded with no timestamps.
    pub mesh: Vec<MeshSpan>,
    /// Stretches from the list parts' own timestamps, and whether each is of
    /// a compute list (partial tier).
    #[cfg(not(feature = "telemetry-full"))]
    pub stretches: Vec<(bool, super::unmarked::Stretch)>,
}

impl Left {
    fn add(&mut self, cursor: &Cursor) {
        self.closed = true;
        self.overflow += u64::from(cursor.overflow);
        *(if cursor.no_heap { &mut self.untimed_heap } else { &mut self.untimed }) += u64::from(cursor.untimed);
        self.pass_overflow += u64::from(cursor.pass_overflow);
    }

    pub(super) fn clear(&mut self) {
        let mut mesh = std::mem::take(&mut self.mesh);
        mesh.clear();
        #[cfg(not(feature = "telemetry-full"))]
        let stretches = {
            let mut s = std::mem::take(&mut self.stretches);
            s.clear();
            s
        };
        *self = Self {
            mesh,
            #[cfg(not(feature = "telemetry-full"))]
            stretches,
            ..Self::default()
        };
    }
}

/// A closed block waiting for its list's execute, then for the frame
/// timer's resolve (partial tier): its timestamps and statistics used.
#[cfg(not(feature = "telemetry-full"))]
#[derive(Clone, Copy, Debug)]
pub(super) struct Pending {
    pub block: u32,
    pub ticket: u64,
    pub used: u16,
    pub stats_used: u16,
}

pub(super) struct Inner {
    /// Closed blocks by their closing native list (partial tier).
    #[cfg(not(feature = "telemetry-full"))]
    waiting: HashMap<usize, Pending>,
    pub blocks: Blocks<Closed>,
    pub left: Left,
}

pub(super) struct Heap {
    pub queries: Queries,
    pub frequency: u64,
    inner: Mutex<Inner>,
}

// SAFETY: the mapped values of a block are touched by the CPU only by the
// generation that holds it (zeroing) or by the reader that took it; the COM
// objects are free-threaded.
unsafe impl Send for Heap {}
// SAFETY: as above.
unsafe impl Sync for Heap {}

impl Heap {
    /// The recording threads' lock (module doc, "Reading").
    pub(super) fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

static HEAP: OnceLock<Heap> = OnceLock::new();
/// Presented frames since the last program report.
pub(super) static FRAMES: AtomicU64 = AtomicU64::new(0);
/// The run's `gpu-programs.tsv`, once the app named it.
pub(super) static FILE: OnceLock<PathBuf> = OnceLock::new();
/// Entries of `waiting` (the execute hook's fast test).
#[cfg(not(feature = "telemetry-full"))]
static WAITING: AtomicUsize = AtomicUsize::new(0);

/// Creates the program heap (once; a later call is ignored).
pub(super) fn init(device: &ID3D12Device, frequency: u64) {
    if HEAP.get().is_some() {
        return;
    }
    match Queries::create(device, BLOCKS * u32::from(PER_BLOCK)) {
        Ok(queries) => {
            let inner = Inner {
                #[cfg(not(feature = "telemetry-full"))]
                waiting: HashMap::with_capacity(BLOCKS as usize),
                blocks: Blocks::new(BLOCKS),
                left: Left::default(),
            };
            let _ = HEAP.set(Heap { queries, frequency, inner: Mutex::new(inner) });
            if let Some(heap) = HEAP.get() {
                reader_on::start(heap);
            }
        }
        Err(e) => tracing::warn!(error = %e, "gpu program heap not created: programs run untimed"),
    }
}

/// Names the file the report appends to (`gpu-programs.tsv` in the run's
/// directory); once, a later call is ignored. The file is truncated and gets
/// its header here, so it holds this run only.
pub fn set_file(path: PathBuf) {
    if FILE.set(path.clone()).is_ok() {
        let _ = std::fs::write(&path, TSV_HEADER);
        #[cfg(feature = "telemetry-full")]
        let _ = std::fs::write(reader_on::places_file(&path), super::places::HEADER);
    }
}

/// One presented frame (the report's per-frame divisor).
pub fn frame() {
    FRAMES.fetch_add(1, Ordering::Relaxed);
    marker_on::frame();
    super::work_on::frame();
    #[cfg(feature = "telemetry-full")]
    super::lists_on::tick();
    #[cfg(feature = "telemetry-full")]
    super::indirect_groups::frame();
}

pub(super) fn base(block: u32) -> u32 {
    block * u32::from(PER_BLOCK)
}

/// Reserves a block for `cursor` (or marks its generation untimed), and
/// decides whether the generation is a detail one (full tier only).
pub fn reserve(cursor: &mut Cursor) {
    cursor.detail = cfg!(feature = "telemetry-full") && detail_frame(marker_on::presented());
    let Some(heap) = HEAP.get() else {
        cursor.refused = true;
        cursor.no_heap = true;
        return;
    };
    let now = Instant::now();
    let (taken, low) = {
        let mut inner = heap.inner();
        (inner.blocks.take(now), inner.blocks.low())
    };
    if low {
        // Most blocks are in use: the reader gives back the finished ones
        // before its period ends.
        reader_on::wake();
    }
    let Some((block, ticket)) = taken else {
        cursor.refused = true;
        return;
    };
    heap.queries.clear_range(base(block) as usize, usize::from(PER_BLOCK));
    super::work_on::clear_block(block);
    cursor.block = Some((block, ticket));
    cursor.stats_on = cursor.counting && super::work_on::has_stats();
    cursor.ordinal = super::work_on::next_ordinal();
}

/// Records the cursor's pending statistics queries into `list`.
pub fn stats_ops(list: &ID3D12GraphicsCommandList, cursor: &mut Cursor) {
    let ops = cursor.take_stats();
    if let Some((block, _)) = cursor.block {
        super::work_on::record(list, block, ops);
    }
}

/// Copies the group count of the cursor's newest mesh execute, if sampled
/// (`arguments` in copy-source access at `offset`).
pub fn mesh_sample(list: &ID3D12GraphicsCommandList, cursor: &Cursor, arguments: &windows::Win32::Graphics::Direct3D12::ID3D12Resource, offset: u64) {
    if let (Some((block, _)), Some(at)) = (cursor.block, cursor.mesh.last().and_then(|m| m.sample)) {
        super::work_on::sample_copy(list, block, at, arguments, offset);
    }
}

/// Records timestamp `index` of the cursor's block into `list`.
pub fn stamp(list: &ID3D12GraphicsCommandList, cursor: &Cursor, index: u16) {
    if let (Some(heap), Some((block, _))) = (HEAP.get(), cursor.block) {
        // SAFETY: an open list and the live heap; the index is inside it.
        unsafe { list.EndQuery(&heap.queries.heap, D3D12_QUERY_TYPE_TIMESTAMP, base(block) + u32::from(index)) };
    }
}

/// The list's close: resolves the block's used range into `list`, hands the
/// runs to the block and resets the cursor.
pub fn close(list: &ID3D12GraphicsCommandList, cursor: &mut Cursor) {
    let Some(heap) = HEAP.get() else {
        cursor.reset();
        return;
    };
    if let Some(index) = cursor.end() {
        stamp(list, cursor, index);
    }
    stats_ops(list, cursor);
    #[cfg(not(feature = "telemetry-full"))]
    let key = list.cast::<ID3D12CommandList>().map(|l| l.as_raw() as usize).unwrap_or(0);
    let used = cursor.used();
    let untimed = used == 0 || (cursor.runs.is_empty() && cursor.passes.is_empty() && cursor.mesh_runs.is_empty());
    // A list without a marker can still hold a counted head.
    let keep = !untimed || !cursor.tally.done.segments.is_empty();
    #[cfg(feature = "telemetry-full")]
    if let Some((block, ticket)) = cursor.block.filter(|_| keep)
        && heap.inner().blocks.armed(block, ticket)
    {
        resolve_at_close(heap, list, block, used, cursor.stats_used);
    }
    let now = Instant::now();
    let mut inner = heap.inner();
    let Inner { blocks, left, .. } = &mut *inner;
    left.add(cursor);
    match cursor.block {
        Some((block, ticket)) if keep => {
            let closed = Closed {
                used,
                runs: std::mem::take(&mut cursor.runs),
                passes: std::mem::take(&mut cursor.passes),
                frame: marker_on::presented(),
                mesh: std::mem::take(&mut cursor.mesh),
                mesh_runs: std::mem::take(&mut cursor.mesh_runs),
                heads: std::mem::take(&mut cursor.heads),
                done: std::mem::take(&mut cursor.tally.done),
            };
            match blocks.close(block, ticket, now, closed) {
                Ok(()) => {
                    #[cfg(not(feature = "telemetry-full"))]
                    if key != 0 {
                        inner.waiting.insert(key, Pending { block, ticket, used, stats_used: cursor.stats_used });
                        WAITING.store(inner.waiting.len(), Ordering::Relaxed);
                    }
                }
                Err(gone) => {
                    left.lost_runs += gone.runs.len() as u64;
                    left.lost_passes += gone.passes.len() as u64;
                    left.lost_mesh_runs += gone.mesh_runs.len() as u64;
                    left.mesh.extend_from_slice(&gone.mesh);
                }
            }
        }
        Some((block, ticket)) => {
            left.mesh.extend_from_slice(&cursor.mesh);
            if blocks.armed(block, ticket) {
                blocks.free(block);
            }
        }
        None => left.mesh.extend_from_slice(&cursor.mesh),
    }
    drop(inner);
    cursor.reset();
}

/// The full tier's close: resolves the block's used range into `list`.
#[cfg(feature = "telemetry-full")]
fn resolve_at_close(heap: &Heap, list: &ID3D12GraphicsCommandList, block: u32, used: u16, stats_used: u16) {
    super::work_on::resolve(list, block, stats_used);
    let start = base(block);
    // SAFETY: an open list, the live heap and readback buffer; the range is
    // inside both.
    unsafe {
        list.ResolveQueryData(&heap.queries.heap, D3D12_QUERY_TYPE_TIMESTAMP, start, u32::from(used), &heap.queries.readback, 8 * u64::from(start))
    };
}

/// The closed blocks whose closing lists `lists` carries: moved from the
/// waiting map to `out` (partial tier). One atomic load while none waits.
#[cfg(not(feature = "telemetry-full"))]
pub(super) fn executed(lists: &[Option<ID3D12CommandList>], out: &mut Vec<Pending>) {
    if WAITING.load(Ordering::Relaxed) == 0 {
        return;
    }
    let Some(heap) = HEAP.get() else { return };
    let mut inner = heap.inner();
    for list in lists.iter().flatten() {
        if let Some(pending) = inner.waiting.remove(&(list.as_raw() as usize)) {
            out.push(pending);
        }
    }
    WAITING.store(inner.waiting.len(), Ordering::Relaxed);
}

/// Records into `list` the resolves of the executed blocks `pending` that
/// are still closed (timestamps and statistics, adjacent full blocks as one
/// range) and empties it; `keys` and `ranges` are reused scratch. Every
/// query a range covers was written: by its block's generation below its
/// used count, else by an earlier one or the prime list ([`prime`]).
#[cfg(not(feature = "telemetry-full"))]
pub(super) fn resolve(list: &ID3D12GraphicsCommandList, pending: &mut Vec<Pending>, keys: &mut Vec<(u32, u16)>, ranges: &mut Vec<(u32, u32)>) {
    let Some(heap) = HEAP.get() else {
        pending.clear();
        return;
    };
    {
        let inner = heap.inner();
        pending.retain(|p| inner.blocks.live(p.block, p.ticket));
    }
    pending.sort_unstable_by_key(|p| p.block);
    pending.dedup_by_key(|p| p.block);
    keys.clear();
    keys.extend(pending.iter().map(|p| (p.block, p.used)));
    ranges.clear();
    super::stamps::block_runs(keys, u32::from(PER_BLOCK), super::stamps::TIME_GAP, ranges);
    for &(first, count) in ranges.iter() {
        // SAFETY: an open list, the live heap and readback; the range is
        // inside both and every query in it was written (doc above).
        unsafe { list.ResolveQueryData(&heap.queries.heap, D3D12_QUERY_TYPE_TIMESTAMP, first, count, &heap.queries.readback, 8 * u64::from(first)) };
    }
    keys.clear();
    keys.extend(pending.iter().map(|p| (p.block, p.stats_used)));
    ranges.clear();
    super::stamps::block_runs(keys, u32::from(super::work::STATS_PER_BLOCK), super::stamps::STATS_GAP, ranges);
    super::work_on::resolve_ranges(list, ranges);
    pending.clear();
}

/// Writes every timestamp of the program heap once into `list` (the prime
/// list, partial tier), so a merged range never resolves an unwritten one.
#[cfg(not(feature = "telemetry-full"))]
pub(super) fn prime(list: &ID3D12GraphicsCommandList) {
    let Some(heap) = HEAP.get() else { return };
    for at in 0..BLOCKS * u32::from(PER_BLOCK) {
        // SAFETY: an open list and the live heap; the index is inside it.
        unsafe { list.EndQuery(&heap.queries.heap, D3D12_QUERY_TYPE_TIMESTAMP, at) };
    }
}

/// Hands the stretches the frame timer read to the reader and empties them
/// (partial tier).
#[cfg(not(feature = "telemetry-full"))]
pub(super) fn stretches(compute_list: bool, read: &mut Vec<super::unmarked::Stretch>) {
    if let Some(heap) = HEAP.get().filter(|_| !read.is_empty()) {
        heap.inner().left.stretches.extend(read.iter().map(|&s| (compute_list, s)));
    }
    read.clear();
}

/// Unmarked stretches of the open period on direct lists.
#[cfg(all(test, not(feature = "telemetry-full")))]
pub(super) fn unmarked_direct() -> u64 {
    HEAP.get().map_or(0, reader_on::unmarked_direct)
}

/// The blocks `gone` (block, given up) are free again; one given up no longer
/// waits for its list's execute.
pub(super) fn give_back(heap: &Heap, gone: &[(u32, bool)]) {
    let mut inner = heap.inner();
    for &(block, _) in gone {
        inner.blocks.free(block);
    }
    #[cfg(not(feature = "telemetry-full"))]
    if gone.iter().any(|&(_, lost)| lost) {
        let Inner { waiting, blocks, .. } = &mut *inner;
        waiting.retain(|_, p| blocks.live(p.block, p.ticket));
        WAITING.store(waiting.len(), Ordering::Relaxed);
    }
}
