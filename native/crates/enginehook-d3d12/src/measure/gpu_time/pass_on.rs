//! The measuring build's per-pass timestamps (module doc of `gpu_time::pass`):
//! the one pass heap, its blocks, the view and pipeline names, and the
//! periodic `gpu-pass` report.
//!
//! The heap holds [`BLOCKS`] blocks of [`PER_BLOCK`] timestamps and one
//! persistently mapped readback buffer. A list generation reserves a free
//! block at its first event (the CPU zeroes the block's values), stamps its
//! boundaries with `EndQuery` and resolves the used range once at its close.
//! The block is read when its first and last values arrived, at a later
//! close, at most every [`SCAN`]: never a wait. A block not read within
//! [`STALE`] (a generation never executed) is freed and counted as lost.
//!
//! Full measuring tier only, and only for the sampled generations (module
//! doc of `gpu_time::pass`): any other generation records no span.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{ID3D12Device, ID3D12GraphicsCommandList, D3D12_QUERY_TYPE_TIMESTAMP};

use super::on::Queries;
use super::marker_on::presented;
use super::pass::{block_ready, pass_line, total_line, Cursor, PassSpan, Ranking, Target, Targets, PER_BLOCK, TARGETS};
use super::program::{detail_frame, detail_frames, DETAIL_EVERY};
use super::{interval, ticks_to_ns};

/// Blocks in the pass heap (65536 timestamps, 512 KiB of readback).
pub const BLOCKS: u32 = 256;
/// How often a close reads the finished blocks.
const SCAN: Duration = Duration::from_millis(100);
/// How often the report is logged.
const REPORT: Duration = Duration::from_secs(5);
/// The age at which an unread block is given up.
const STALE: Duration = Duration::from_secs(5);
/// Keys per report.
const TOP: usize = 15;

enum State {
    Free,
    /// Reserved by a recording generation at the instant.
    Armed(Instant),
    /// Resolved by the generation's close: its timestamps used and spans.
    Closed(Instant, u16, Vec<PassSpan>),
}

struct Block {
    ticket: u64,
    state: State,
}

struct Inner {
    blocks: Vec<Block>,
    next: usize,
    tickets: u64,
    ranking: Ranking,
    scanned: Instant,
    since: Instant,
    /// Presented frames when the period began.
    frames_at: u64,
}

struct Heap {
    queries: Queries,
    frequency: u64,
    inner: Mutex<Inner>,
}

// SAFETY: the mapped values of a block are touched by the CPU only while the
// block is reserved (zeroing) or read under `inner`; the COM objects are
// free-threaded.
unsafe impl Send for Heap {}
// SAFETY: as above.
unsafe impl Sync for Heap {}

static HEAP: OnceLock<Heap> = OnceLock::new();

/// Creates the pass heap (once; a later call is ignored). Full tier only.
#[cfg_attr(not(feature = "telemetry-full"), allow(dead_code))]
pub(super) fn init(device: &ID3D12Device, frequency: u64) {
    if HEAP.get().is_some() {
        return;
    }
    match Queries::create(device, BLOCKS * u32::from(PER_BLOCK)) {
        Ok(queries) => {
            let now = Instant::now();
            let inner = Inner {
                blocks: (0..BLOCKS).map(|_| Block { ticket: 0, state: State::Free }).collect(),
                next: 0,
                tickets: 0,
                ranking: Ranking::default(),
                scanned: now,
                since: now,
                frames_at: presented(),
            };
            let _ = HEAP.set(Heap { queries, frequency, inner: Mutex::new(inner) });
        }
        Err(e) => tracing::warn!(error = %e, "gpu pass heap not created: passes run untimed"),
    }
}

fn base(block: u32) -> u32 {
    block * u32::from(PER_BLOCK)
}

/// Reserves a block for `cursor` (or marks its generation untimed); a
/// generation outside the sampled frames records nothing.
pub fn reserve(cursor: &mut Cursor) {
    if !detail_frame(presented()) {
        cursor.refused = true;
        cursor.sampled_out = true;
        return;
    }
    let Some(heap) = HEAP.get() else {
        cursor.refused = true;
        return;
    };
    let mut inner = heap.inner.lock().unwrap_or_else(PoisonError::into_inner);
    let count = inner.blocks.len();
    for step in 0..count {
        let at = (inner.next + step) % count;
        if matches!(inner.blocks[at].state, State::Free) {
            inner.tickets += 1;
            let ticket = inner.tickets;
            inner.blocks[at] = Block { ticket, state: State::Armed(Instant::now()) };
            inner.next = (at + 1) % count;
            heap.queries.clear_range(base(at as u32) as usize, usize::from(PER_BLOCK));
            cursor.block = Some((at as u32, ticket));
            return;
        }
    }
    cursor.refused = true;
    inner.ranking.untimed += 1;
}

/// Records timestamp `index` of the cursor's block into `list`.
pub fn stamp(list: &ID3D12GraphicsCommandList, cursor: &Cursor, index: u16) {
    if let (Some(heap), Some((block, _))) = (HEAP.get(), cursor.block) {
        // SAFETY: an open list and the live heap; the index is inside it.
        unsafe { list.EndQuery(&heap.queries.heap, D3D12_QUERY_TYPE_TIMESTAMP, base(block) + u32::from(index)) };
    }
}

/// The list's close: resolves the block's used range into `list`, hands the
/// spans to the block and resets the cursor. Reads finished blocks at most
/// every [`SCAN`] and logs the report every [`REPORT`].
pub fn close(list: &ID3D12GraphicsCommandList, cursor: &mut Cursor) {
    let Some(heap) = HEAP.get() else {
        cursor.reset();
        return;
    };
    if let Some(index) = cursor.end() {
        stamp(list, cursor, index);
    }
    let mut inner = heap.inner.lock().unwrap_or_else(PoisonError::into_inner);
    inner.ranking.merged += u64::from(cursor.merged);
    if !cursor.sampled_out {
        inner.ranking.untimed += u64::from(cursor.untimed);
    }
    if let Some((block, ticket)) = cursor.block {
        let used = cursor.used();
        let slot = &mut inner.blocks[block as usize];
        if slot.ticket == ticket && matches!(slot.state, State::Armed(_)) {
            if used == 0 || cursor.spans.is_empty() {
                slot.state = State::Free;
            } else {
                let start = base(block);
                // SAFETY: an open list, the live heap and readback buffer;
                // the range is inside both.
                unsafe {
                    list.ResolveQueryData(
                        &heap.queries.heap,
                        D3D12_QUERY_TYPE_TIMESTAMP,
                        start,
                        u32::from(used),
                        &heap.queries.readback,
                        8 * u64::from(start),
                    )
                };
                let spans = std::mem::take(&mut cursor.spans);
                slot.state = State::Closed(Instant::now(), used, spans);
            }
        } else {
            inner.ranking.lost += cursor.spans.len() as u64;
        }
    }
    cursor.reset();
    let now = Instant::now();
    if now.duration_since(inner.scanned) >= SCAN {
        inner.scanned = now;
        scan(heap, &mut inner, now);
    }
    if now.duration_since(inner.since) >= REPORT {
        let elapsed = now.duration_since(inner.since).as_nanos() as u64;
        inner.since = now;
        let frames = presented();
        let detail = detail_frames(inner.frames_at, frames);
        let period_frames = frames.wrapping_sub(inner.frames_at);
        inner.ranking.scale(period_frames, detail);
        inner.frames_at = frames;
        report(&inner.ranking, elapsed, detail);
        inner.ranking.clear();
    }
}

fn scan(heap: &Heap, inner: &mut Inner, now: Instant) {
    let Inner { blocks, ranking, .. } = inner;
    for (at, block) in blocks.iter_mut().enumerate() {
        match &mut block.state {
            State::Free => {}
            State::Armed(since) => {
                if now.duration_since(*since) >= STALE {
                    block.state = State::Free;
                }
            }
            State::Closed(since, used, spans) => {
                let values = heap.queries.values(base(at as u32) as usize, usize::from(*used));
                if block_ready(&values) {
                    for span in spans.iter() {
                        match interval(values[usize::from(span.begin)], values[usize::from(span.end)]) {
                            Some(ticks) => ranking.add(span, ticks_to_ns(ticks, heap.frequency)),
                            None => ranking.lost += 1,
                        }
                    }
                    block.state = State::Free;
                } else if now.duration_since(*since) >= STALE {
                    ranking.lost += spans.len() as u64;
                    block.state = State::Free;
                }
            }
        }
    }
}

/// The pass report: the sampled generations of the period, scaled to all its
/// frames (`detail` of them were recorded with timestamps).
fn report(ranking: &Ranking, elapsed: u64, detail: u64) {
    enginehook_contract::elog!(perf, info, "{} sampled_frames={detail} sample_every={DETAIL_EVERY}", total_line(ranking, elapsed));
    let names = PIPELINES.get().map(|m| m.lock().unwrap_or_else(PoisonError::into_inner));
    for (rank, (key, totals)) in ranking.top(TOP).iter().enumerate() {
        let name = names
            .as_ref()
            .and_then(|m| m.get(&key.pipeline).cloned())
            .unwrap_or_else(|| if key.pipeline == 0 { "none".to_owned() } else { format!("pso:{:#x}", key.pipeline) });
        enginehook_contract::elog!(perf, info, "{}", pass_line(rank + 1, key, totals, elapsed, &name));
    }
}

/// Native view handle -> its target facts (every RTV/DSV create).
static VIEWS: OnceLock<Mutex<HashMap<usize, Target>>> = OnceLock::new();
/// Host pipeline -> `Stage:id ...` (every console pipeline create).
static PIPELINES: OnceLock<Mutex<HashMap<usize, String>>> = OnceLock::new();

/// Records the target a native RTV/DSV handle names.
pub fn note_view(handle: usize, target: Target) {
    VIEWS
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(handle, target);
}

/// The target facts a native RTV/DSV handle names.
pub fn view(handle: usize) -> Option<Target> {
    VIEWS.get()?.lock().unwrap_or_else(PoisonError::into_inner).get(&handle).copied()
}

/// Host pipelines named at most (telemetry memory bound); past it a
/// pipeline reads as `pso:<ptr>`. The boot creates over 150,000 pipelines
/// before the first scene, so the bound sits well above a whole run.
const PIPELINE_NAMES: usize = 1 << 20;

/// Records a host pipeline's stage names.
pub fn note_pipeline(host: usize, name: String) {
    let mut names = PIPELINES.get_or_init(Default::default).lock().unwrap_or_else(PoisonError::into_inner);
    if names.len() < PIPELINE_NAMES || names.contains_key(&host) {
        names.insert(host, name);
    }
}

/// The stage names of host pipeline `host` (`none` for 0). A pipeline no
/// create named is `pso:unnamed`, not its address, which means nothing in
/// another run: all of them are one program in the reports.
pub fn pipeline_name(host: usize) -> String {
    if let Some(pseudo) = super::program::pseudo_name(host) {
        return pseudo.to_owned();
    }
    if host == 0 {
        return "none".to_owned();
    }
    PIPELINES
        .get()
        .and_then(|m| m.lock().unwrap_or_else(PoisonError::into_inner).get(&host).cloned())
        .unwrap_or_else(|| "pso:unnamed".to_owned())
}

/// The [`Targets`] of a bind's native handles.
pub fn targets_of(colors: &[usize], depth: Option<usize>) -> Targets {
    let views = VIEWS.get_or_init(Default::default).lock().unwrap_or_else(PoisonError::into_inner);
    let missing = Target { width: 0, height: 0, format: -1 };
    let mut out = Targets { count: colors.len().min(TARGETS) as u8, ..Default::default() };
    for (slot, handle) in colors.iter().take(TARGETS).enumerate() {
        out.colors[slot] = views.get(handle).copied().unwrap_or(missing);
    }
    out.depth = depth.map(|handle| views.get(&handle).copied().unwrap_or(missing));
    out
}
