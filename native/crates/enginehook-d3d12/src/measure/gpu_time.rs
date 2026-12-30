//! GPU time of the measuring build: D3D12 timestamp queries around every
//! `ExecuteCommandLists` of a timed queue, and around the work the backend
//! injects into engine lists (the acceleration decode and builds).
//!
//! Compiled in only with the crate's `telemetry` feature (the app's
//! `telemetry` turns it on). Without it every function here is an empty
//! inline call, no query heap exists and [`Span`] is zero-sized.
//!
//! Two tiers. The partial `telemetry` keeps the queues, the spans, the
//! engine passes (one timestamp per marker write) and their statistics
//! queries (sampled frames), and per list part the kinds of work before its
//! first marker (one load and test per command, two of each per pipeline bind):
//! no timestamp per draw, dispatch or bind, no command list added to an execute and no query resolved inside a title list
//! ([`stamps`]). `telemetry-full`
//! adds the pass spans, the program runs and the mesh runs, whose hooks sit
//! on the draw, dispatch, execute and bind slots. A timestamp between two
//! draws makes the GPU wait for the first, so even the full tier places
//! them per run or per pass, never per call: program runs and pass spans
//! only in one presented frame of [`program::DETAIL_EVERY`] (scaled and
//! labelled `sampled_frames=` in their reports), mesh runs per stretch of
//! consecutive mesh executes.
//!
//! - **Queues** ([`Queue::time_gpu`](crate::queue::Queue::time_gpu)): in
//!   the partial tier the direct and compute queues are timed by the
//!   timestamps their own list parts carry, resolved once per presented
//!   frame ([`stamps`]); the busy time, gaps and counters below are the
//!   same. Otherwise (full tier, other queues) each
//!   timed queue owns one timestamp heap, one persistently mapped readback
//!   buffer and [`SLOTS`] pre-recorded list pairs. An execute runs
//!   `[begin, lists.., end]` in one `ExecuteCommandLists` (the end list
//!   resolves its pair into the readback slot) and signals the timer's own
//!   fence at the execute's sequence number. A slot is reused only once the
//!   fence passed its previous use; when the GPU is that far behind the
//!   execute goes untimed (`gpu/untimed`), never waited for. Finished slots
//!   are read on the next execute of the same queue: no CPU wait, no
//!   per-draw cost. GPU nanoseconds go to the lane's counter as units
//!   (`gpu/direct`, `gpu/compute`, `gpu/other`), so the
//!   per-second line shows busy GPU milliseconds per queue kind (begin to
//!   end of each execute; the queue `Wait`s before it are not inside).
//! - **Spans** ([`span_begin`]/[`Span::end`]): two `EndQuery` and one
//!   `ResolveQueryData` recorded into the engine's own list around injected
//!   work. The CPU clears the readback slot when it arms the span; a slot
//!   whose two values arrived is read on a later [`span_begin`]. Spans
//!   overlap the engine's surrounding work, so they are the GPU interval
//!   between the two points, not exclusive cost.
//!
//! - **Passes** ([`pass`], full tier, sampled frames): timestamps at the
//!   pass boundaries inside the console lists (render-target binds,
//!   work-kind changes, dispatch pipeline changes), one block per list
//!   generation resolved once at its close; every 5 s the `gpu-pass` report
//!   ranks the spans by GPU ms/s.
//!
//! - **Programs** ([`program`], full tier, sampled frames): a run of draws,
//!   dispatches or indirect executes with the same bound pipeline is
//!   bracketed by two timestamps (one per pipeline or work-kind change,
//!   never per call), one block per
//!   list generation resolved once at its close; every 5 s the
//!   `gpu-program` report ranks the programs (compute: the stage id;
//!   graphics: the stage ids of the pipeline) by GPU ms/s and appends the
//!   same table to `gpu-programs.tsv` when [`set_programs_file`] named it.
//!   `gpu-program-passes.tsv` beside it has every program, by queue and
//!   title pass or render phase ([`places`]).
//!
//! - **Engine passes** ([`marker`]): the stretch of a list between two of
//!   the title's own pass-marker writes (`Write32BitValueBottomOfPipeX`),
//!   bracketed by the program blocks' timestamps (one more per marker
//!   write); every second one `gpu-engine-pass` line ranks the marker values
//!   by GPU ms/frame with their draw/dispatch counts, and `gpu-passes.tsv`
//!   gets the table when [`set_passes_file`] named it. The full tier
//!   resolves a block at its list's close; the partial tier resolves the
//!   executed blocks once per frame in the queue's resolve list.
//!
//! - **Unmarked work** ([`unmarked`], partial tier): the parts of the lists
//!   outside every marker, the gaps between lists and the far side of a label
//!   cut (summed under the pass it continues), read from the two timestamps
//!   each list part has anyway. `gpu-passes.tsv` names them `phase:<n>` (all
//!   recorded inside one render phase of the title), `unmarked/..`,
//!   `list-gap` and `foreign-lists`; its `rest` and `unexplained` rows close
//!   the sum to each queue's busy time.
//!
//! - **Mesh records** ([`mesh`], full tier): two timestamps per run of
//!   consecutive mesh `ExecuteIndirect`s in the same program blocks while a
//!   block has room; every second one `gpu-mesh-indirect` line gives runs,
//!   executes per run and run GPU time per frame and the top argument
//!   buffers, and `gpu-mesh.tsv` gets the table when [`set_mesh_file`]
//!   named it.
//!
//! - **Work versus wait** ([`work`]): one `PIPELINE_STATISTICS1` query per
//!   engine pass of a direct list, the group count of each sampled mesh
//!   execute and the title's barriers into indirect-argument access per
//!   argument buffer (both full tier), the queue shape (executes, lists, gaps, direct/compute overlap)
//!   and the OS engine utilisation; every second one `gpu-work` and one
//!   `gpu-mesh-shape` line, and `gpu-work.tsv` / `gpu-mesh-shape.tsv` when
//!   [`set_work_files`] named them.
//!
//! - **Culling** ([`cull`]): in one presented frame of [`cull::EVERY`], the
//!   title's own meshlet-culling counts copied to a readback buffer behind
//!   its barriers, with the candidates its CPU counted; `gpu-cull.tsv` when
//!   [`set_cull_file`] named it.
//!
//! - **List split** ([`lists`], full tier, sampled frames): four timestamps
//!   at the boundaries of each native list of a detail generation (open,
//!   first call, close, end) and the executes that carried them; every 5 s
//!   one `gpu-lists` line per queue splits the busy time outside the passes
//!   into list prologues by what they recorded, passless lists, the close
//!   tail, the gaps between lists and the timer lists' lead-in and lead-out,
//!   and `gpu-lists.tsv` gets the table when [`set_lists_file`] named it.
//!
//! - **Cross-queue timeline** ([`timeline`], full tier, every 120th frame):
//!   each queue's `GetClockCalibration` (taken at its first timed execute
//!   and every 10 s) maps the part and execute timestamps of the list split
//!   onto one QPC axis; `gpu-timeline.tsv` lists them and `gpu-overlap.tsv`
//!   gives the frame's direct busy, compute busy, overlap and exposed
//!   compute. No timestamp is added: it reads the list split's values.
//!
//! - **Mesh executes** ([`tally`], statistics frames): per engine pass and per
//!   unmarked list part of a direct list the mesh executes, the pipeline
//!   changes between them, root-signature changes and quad-mask variant
//!   binds, counted on the CPU; an unmarked part with a mesh execute has a
//!   statistics query of its own. Last columns of `gpu-work.tsv`.
//!
//! - **Exposed compute** ([`exposed`], partial tier): per presented frame the
//!   time compute lists ran while the direct queue was idle, each
//!   acceleration-structure list named by its work, in `gpu-exposed.tsv`.
//!   It reads the parts' own timestamps: none is added.
//!
//! - **Per frame** ([`frame_span`]): the direct and compute timers fold the
//!   executes they read back per frame index into the span from the first
//!   list's begin to the last list's end and the busy time inside it, and
//!   send one record per queue and frame to `frame-times.tsv`
//!   (`enginehook_telemetry::frame_times`). No timestamp is added.
//!
//! Instrumentation only: nothing reads these values to decide anything.

use enginehook_telemetry::counters;

counters! {
    // GPU nanoseconds between the begin and end timestamp of each timed
    // `ExecuteCommandLists`; events are the timed executes.
    pub GPU_DIRECT = "gpu/direct";
    pub GPU_COMPUTE = "gpu/compute";
    pub GPU_OTHER = "gpu/other";
    // Executes not timed because their slot's previous use was not finished.
    pub GPU_UNTIMED = "gpu/untimed";
    // List parts and gaps between parts of 4 ms or more, units their
    // nanoseconds (partial tier, `stops`).
    pub GPU_LONG_PARTS = "gpu/long-parts";
    // GPU nanoseconds inside injected spans (decode compute + builds).
    // A build batch holds one level: its decode, then its builds with the
    // barrier after them. A bottom-level batch counts as a refit when every
    // entry updates in place, as a build when at least one is built whole. A
    // rehydrate's decode and builds are one span.
    pub GPU_ACCEL_DECODE = "gpu/accel-decode";
    pub GPU_ACCEL_BLAS = "gpu/accel-blas";
    pub GPU_ACCEL_REFIT = "gpu/accel-refit";
    pub GPU_ACCEL_TLAS = "gpu/accel-tlas";
    pub GPU_ACCEL_REHYDRATE = "gpu/accel-rehydrate";
    // GPU nanoseconds of the copies the backend adds at the title's barriers:
    // depth UAV companion loads/stores and texture readback children.
    pub GPU_COMPANION_COPY = "gpu/companion-copy";
    pub GPU_READBACK_COPY = "gpu/readback-copy";
    // GPU nanoseconds a timed queue sat between two timed executes (end of
    // one to begin of the next): `ExecuteCommandLists` boundaries, queue
    // `Wait`s and CPU starvation. Events are the measured gaps.
    pub GPU_DIRECT_GAP = "gpu/direct-gap";
    pub GPU_COMPUTE_GAP = "gpu/compute-gap";
    // The direct gaps split by cause ([`classify_gap`]); units are GPU
    // nanoseconds, events the gaps. Their sum is `gpu/direct-gap` minus the
    // gaps measured before the first clock calibration.
    pub GPU_DIRECT_GAP_BOUNDARY = "gpu/direct-gap-boundary";
    pub GPU_DIRECT_GAP_WAIT = "gpu/direct-gap-wait";
    pub GPU_DIRECT_GAP_CPU_LATE = "gpu/direct-gap-cpu-late";
    // Spans whose slot was re-armed before its values arrived.
    pub GPU_SPAN_LOST = "gpu/span-lost";
    // `ExecuteCommandLists` calls of a timed queue, timed or not (events),
    // and the lists they carried (units).
    pub GPU_DIRECT_SUBMITS = "gpu/direct-submits";
    pub GPU_COMPUTE_SUBMITS = "gpu/compute-submits";
}

/// What a timed queue's executes count as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lane {
    /// The frame's direct queue.
    Direct,
    /// An async compute queue.
    Compute,
    /// Any other timed queue.
    Other,
}

/// What a span brackets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SpanKind {
    /// The decode compute in front of a bottom-level build batch.
    AccelDecode,
    /// A bottom-level batch with at least one full build.
    AccelBlas,
    /// A bottom-level batch of in-place updates only.
    AccelRefit,
    /// The builds of a top-level batch.
    AccelTlas,
    /// A rehydrate: decode and bottom-level builds.
    AccelRehydrate,
    /// The copies of a depth UAV companion enter/leave.
    CompanionCopy,
    /// The copy into a texture's readback child.
    ReadbackCopy,
}

/// The work a pass span records (`pass`); `None` before its first item
/// (clears, copies, barriers only).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Work {
    None,
    Draw,
    Dispatch,
    Indirect,
}

/// Pre-recorded begin/end pairs per timed queue.
pub const SLOTS: u64 = 256;
/// Span slots in the one span heap.
pub const SPAN_SLOTS: u32 = 1024;

/// GPU ticks to nanoseconds at `frequency` ticks per second.
pub fn ticks_to_ns(ticks: u64, frequency: u64) -> u64 {
    if frequency == 0 {
        return 0;
    }
    ((ticks as u128 * 1_000_000_000) / frequency as u128) as u64
}

/// Whether execute `seq` (1-based) may use its slot: the slot's previous use
/// (`seq - slots`) completed on the timer fence.
pub fn slot_free(seq: u64, completed: u64, slots: u64) -> bool {
    seq <= slots || completed >= seq - slots
}

/// The interval of a resolved pair, if both values arrived and are ordered.
pub fn interval(begin: u64, end: u64) -> Option<u64> {
    (begin != 0 && end >= begin).then(|| end - begin)
}

/// The idle interval between the previous execute's `end` and the next
/// execute's `begin` on one queue, if both are known and ordered. A torn or
/// missing value (0) gives nothing.
pub fn gap(previous_end: u64, begin: u64) -> Option<u64> {
    (previous_end != 0 && begin != 0 && begin >= previous_end).then(|| begin - previous_end)
}

/// Why a timed queue sat idle between two executes (`gpu/direct-gap-*`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GapKind {
    /// The next execute was already submitted when the previous one ended:
    /// the `ExecuteCommandLists` boundary itself (OS/driver scheduling).
    Boundary,
    /// Submitted in time, but a queue `Wait` on another queue's (or the
    /// uploader's) fence was still open when the CPU issued it.
    CrossQueueWait,
    /// The CPU submitted the next execute after the previous one ended: no
    /// work was queued.
    CpuLate,
}

/// The cause of the idle interval that ends an execute's `begin`:
/// `submitted` is the CPU submission time of that execute on the GPU
/// timestamp scale (0: no calibration yet), `previous_end` the previous
/// execute's end timestamp, `waited` whether an open queue `Wait` was issued
/// before it. `None` when the submission time is unknown.
pub fn classify_gap(previous_end: u64, submitted: u64, waited: bool) -> Option<GapKind> {
    if submitted == 0 {
        return None;
    }
    Some(if submitted >= previous_end {
        GapKind::CpuLate
    } else if waited {
        GapKind::CrossQueueWait
    } else {
        GapKind::Boundary
    })
}

/// A CPU `QueryPerformanceCounter` reading `cpu` on the GPU timestamp scale,
/// from one `GetClockCalibration` pair (`gpu_at`, `cpu_at`) and the two
/// frequencies. `None` without a calibration or a frequency, or before the
/// GPU clock's zero.
pub fn cpu_to_gpu(cpu: u64, (gpu_at, cpu_at): (u64, u64), gpu_frequency: u64, cpu_frequency: u64) -> Option<u64> {
    if gpu_at == 0 || cpu_at == 0 || gpu_frequency == 0 || cpu_frequency == 0 {
        return None;
    }
    let delta = (i128::from(cpu) - i128::from(cpu_at)) * i128::from(gpu_frequency) / i128::from(cpu_frequency);
    u64::try_from(i128::from(gpu_at) + delta).ok().filter(|&t| t != 0)
}

#[cfg(feature = "telemetry")]
mod on;
#[cfg(any(test, feature = "telemetry"))]
pub mod marker;
#[cfg(feature = "telemetry")]
mod marker_on;
#[cfg(any(test, feature = "telemetry"))]
pub mod mesh;
#[cfg(feature = "telemetry")]
mod mesh_on;
#[cfg(any(test, feature = "telemetry"))]
pub mod pass;
#[cfg(feature = "telemetry")]
pub mod pass_on;
#[cfg(any(test, feature = "telemetry"))]
pub mod program;
#[cfg(any(test, feature = "telemetry"))]
pub mod blocks;
#[cfg(feature = "telemetry")]
pub mod program_on;
#[cfg(feature = "telemetry")]
mod reader_on;
#[cfg(any(test, feature = "telemetry-full"))]
pub mod places;
#[cfg(any(test, feature = "telemetry"))]
pub mod work;
#[cfg(any(test, feature = "telemetry"))]
pub mod unmarked;
#[cfg(any(test, feature = "telemetry"))]
pub mod tally;
#[cfg(any(test, all(feature = "telemetry", not(feature = "telemetry-full"))))]
pub mod exposed;
#[cfg(all(feature = "telemetry", not(feature = "telemetry-full")))]
mod exposed_on;
#[cfg(all(feature = "telemetry", not(feature = "telemetry-full")))]
mod executes_on;
#[cfg(all(feature = "telemetry", not(feature = "telemetry-full")))]
pub mod stops;
#[cfg(any(test, feature = "telemetry"))]
pub mod barriers;
#[cfg(all(feature = "telemetry", not(feature = "telemetry-full")))]
pub(crate) mod barriers_on;
#[cfg(any(test, feature = "telemetry-full"))]
pub mod lists;
#[cfg(feature = "telemetry-full")]
pub mod lists_on;
#[cfg(any(test, feature = "telemetry-full"))]
pub mod timeline;
#[cfg(feature = "telemetry-full")]
mod timeline_on;
#[cfg(feature = "telemetry-full")]
pub mod indirect_groups;
#[cfg(feature = "telemetry")]
#[cfg_attr(not(feature = "telemetry-full"), allow(dead_code))]
mod work_on;
#[cfg(any(test, feature = "telemetry"))]
pub mod cull;
#[cfg(feature = "telemetry")]
pub mod cull_on;
#[cfg(feature = "telemetry")]
mod os_util;
#[cfg(any(test, feature = "telemetry"))]
pub mod stamps;
#[cfg(any(test, feature = "telemetry"))]
pub mod frame_span;
#[cfg(all(feature = "telemetry", not(feature = "telemetry-full")))]
pub mod frame_on;
#[cfg(feature = "telemetry")]
pub(crate) use on::QueueTimer;
#[cfg(feature = "telemetry-full")]
pub use work_on::{note_buffer_barrier, note_execute};

/// A title buffer barrier with accesses (before, after): counted per
/// argument buffer when it moves into indirect-argument access. Nothing
/// below the full tier (a per-barrier path).
#[cfg(not(feature = "telemetry-full"))]
#[inline(always)]
pub fn note_buffer_barrier(_resource: usize, _access: [u32; 2]) {}

/// One mesh execute on argument buffer `key`: nothing below the full tier.
#[cfg(not(feature = "telemetry-full"))]
#[inline(always)]
pub fn note_execute(_key: usize) {}

/// Names the run's `gpu-work.tsv`, `gpu-mesh-shape.tsv` and (partial tier)
/// `gpu-exposed.tsv`, `gpu-executes.tsv`, `gpu-stops.tsv` and `gpu-barriers.tsv`
/// in `dir` (once).
#[cfg(feature = "telemetry")]
pub fn set_work_files(dir: &std::path::Path) {
    work_on::set_file(dir.join("gpu-work.tsv"));
    mesh_on::set_shape_file(dir.join("gpu-mesh-shape.tsv"));
    #[cfg(not(feature = "telemetry-full"))]
    {
        exposed_on::set_file(dir.join("gpu-exposed.tsv"));
        executes_on::set_file(dir.join("gpu-executes.tsv"));
        stops::set_file(dir.join("gpu-stops.tsv"));
        barriers_on::set_file(dir.join("gpu-barriers.tsv"));
    }
}

/// Names the run's work files: nothing without telemetry.
#[cfg(not(feature = "telemetry"))]
#[inline(always)]
pub fn set_work_files(_dir: &std::path::Path) {}
#[cfg(feature = "telemetry")]
pub use on::{init, lane_name, note_signal, note_wait, span_begin, Span};

/// A queue `Wait(fence, value)` just issued on `queue`: the measuring build
/// marks the queue's next timed execute as waiting when the fence had not
/// reached `value` yet; `label` names a label's fence. Nothing without
/// telemetry.
#[cfg(not(feature = "telemetry"))]
#[inline(always)]
pub fn note_wait(
    _queue: &windows::Win32::Graphics::Direct3D12::ID3D12CommandQueue,
    _fence: &windows::Win32::Graphics::Direct3D12::ID3D12Fence,
    _value: u64,
    _label: Option<u8>,
) {
}

/// A label `Signal` just issued on `queue`, for the sampled execute timeline
/// (`gpu_time::executes_on`). Nothing without telemetry.
#[cfg(not(feature = "telemetry"))]
#[inline(always)]
pub fn note_signal(_queue: &windows::Win32::Graphics::Direct3D12::ID3D12CommandQueue, _label: u8) {}

/// The lane of a timed queue for the hitch report. Nothing without telemetry.
#[cfg(not(feature = "telemetry"))]
#[inline(always)]
pub fn lane_name(_queue: &windows::Win32::Graphics::Direct3D12::ID3D12CommandQueue) -> &'static str {
    ""
}

/// Creates the span heap on `device` at the timestamp frequency of `queue`
/// (once; a later call is ignored).
#[cfg(not(feature = "telemetry"))]
#[inline(always)]
pub fn init(
    _device: &windows::Win32::Graphics::Direct3D12::ID3D12Device,
    _queue: &windows::Win32::Graphics::Direct3D12::ID3D12CommandQueue,
) {
}

/// Names the run's `gpu-programs.tsv` (once).
#[cfg(feature = "telemetry")]
pub fn set_programs_file(path: std::path::PathBuf) {
    program_on::set_file(path);
}

/// Names the run's `gpu-programs.tsv`: nothing without telemetry.
#[cfg(not(feature = "telemetry"))]
#[inline(always)]
pub fn set_programs_file(_path: std::path::PathBuf) {}

/// Names the run's `gpu-passes.tsv` (once).
#[cfg(feature = "telemetry")]
pub fn set_passes_file(path: std::path::PathBuf) {
    marker_on::set_file(path);
}

/// Names the run's `gpu-passes.tsv`: nothing without telemetry.
#[cfg(not(feature = "telemetry"))]
#[inline(always)]
pub fn set_passes_file(_path: std::path::PathBuf) {}

/// Names the run's `gpu-mesh.tsv` (once).
#[cfg(feature = "telemetry")]
pub fn set_mesh_file(path: std::path::PathBuf) {
    mesh_on::set_file(path);
}

/// Names the run's `gpu-mesh.tsv`: nothing without telemetry.
#[cfg(not(feature = "telemetry"))]
#[inline(always)]
pub fn set_mesh_file(_path: std::path::PathBuf) {}

/// Names the run's `gpu-cull.tsv` and starts its writer (once).
#[cfg(feature = "telemetry")]
pub fn set_cull_file(path: std::path::PathBuf) {
    cull_on::set_file(path);
}

/// Names the run's `gpu-cull.tsv`: nothing without telemetry.
#[cfg(not(feature = "telemetry"))]
#[inline(always)]
pub fn set_cull_file(_path: std::path::PathBuf) {}

/// Names the run's `gpu-lists.tsv` (once; full tier).
#[cfg(feature = "telemetry-full")]
pub fn set_lists_file(path: std::path::PathBuf) {
    lists_on::set_file(path);
}

/// Names the run's `gpu-lists.tsv`: nothing below the full tier.
#[cfg(not(feature = "telemetry-full"))]
#[inline(always)]
pub fn set_lists_file(_path: std::path::PathBuf) {}

/// Names the run's `gpu-timeline.tsv` and `gpu-overlap.tsv` in `dir` (once;
/// full tier).
#[cfg(feature = "telemetry-full")]
pub fn set_timeline_files(dir: &std::path::Path) {
    timeline_on::set_files(dir.join("gpu-timeline.tsv"), dir.join("gpu-overlap.tsv"));
}

/// Names the run's timeline files: nothing below the full tier.
#[cfg(not(feature = "telemetry-full"))]
#[inline(always)]
pub fn set_timeline_files(_dir: &std::path::Path) {}

/// Whether a list that begins recording now is a statistics generation
/// ([`work::stats_frame`]).
#[cfg(feature = "telemetry")]
pub(crate) fn stats_generation() -> bool {
    work::stats_frame(marker_on::presented())
}

/// One presented frame (the program report's per-frame divisor).
#[cfg(feature = "telemetry")]
pub fn frame_presented() {
    program_on::frame();
}

/// One presented frame: nothing without telemetry.
#[cfg(not(feature = "telemetry"))]
#[inline(always)]
pub fn frame_presented() {}

/// A span armed in a list; zero-sized without the `telemetry` feature.
#[cfg(not(feature = "telemetry"))]
pub struct Span;

#[cfg(not(feature = "telemetry"))]
impl Span {
    /// Ends the span in `list`.
    #[inline(always)]
    pub fn end(self, _list: &windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList) {}
}

/// Arms a span of `kind` in `list` (the first timestamp).
#[cfg(not(feature = "telemetry"))]
#[inline(always)]
pub fn span_begin(_list: &windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList, _kind: SpanKind) -> Span {
    Span
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticks_become_nanoseconds_at_the_queue_frequency() {
        assert_eq!(ticks_to_ns(10_000_000, 10_000_000), 1_000_000_000);
        assert_eq!(ticks_to_ns(25, 25_000_000), 1_000);
        assert_eq!(ticks_to_ns(5, 0), 0);
        // No overflow on a long interval at a high frequency.
        assert_eq!(ticks_to_ns(u64::MAX / 2, u64::MAX / 2), 1_000_000_000);
    }

    #[test]
    fn a_slot_is_reused_only_after_its_previous_use_completed() {
        assert!(slot_free(1, 0, 4));
        assert!(slot_free(4, 0, 4));
        assert!(!slot_free(5, 0, 4));
        assert!(slot_free(5, 1, 4));
        assert!(!slot_free(9, 4, 4));
        assert!(slot_free(9, 5, 4));
    }

    #[test]
    fn a_gap_needs_both_ends_in_order() {
        assert_eq!(gap(0, 10), None);
        assert_eq!(gap(10, 0), None);
        assert_eq!(gap(10, 5), None);
        assert_eq!(gap(10, 10), Some(0));
        assert_eq!(gap(10, 42), Some(32));
    }

    #[test]
    fn a_gap_is_cpu_late_when_the_submission_came_after_the_previous_end() {
        assert_eq!(classify_gap(100, 0, true), None);
        assert_eq!(classify_gap(100, 100, false), Some(GapKind::CpuLate));
        assert_eq!(classify_gap(100, 150, true), Some(GapKind::CpuLate));
        assert_eq!(classify_gap(100, 99, true), Some(GapKind::CrossQueueWait));
        assert_eq!(classify_gap(100, 50, false), Some(GapKind::Boundary));
    }

    #[test]
    fn a_cpu_reading_moves_onto_the_gpu_scale() {
        // GPU 25 MHz, QPC 10 MHz: 10 QPC ticks are 25 GPU ticks.
        assert_eq!(cpu_to_gpu(1_010, (5_000, 1_000), 25_000_000, 10_000_000), Some(5_025));
        assert_eq!(cpu_to_gpu(990, (5_000, 1_000), 25_000_000, 10_000_000), Some(4_975));
        assert_eq!(cpu_to_gpu(1_010, (0, 1_000), 25_000_000, 10_000_000), None);
        assert_eq!(cpu_to_gpu(1_010, (5_000, 1_000), 0, 10_000_000), None);
        assert_eq!(cpu_to_gpu(0, (5, 1_000_000), 1, 1), None);
    }

    #[test]
    fn an_interval_needs_both_values_in_order() {
        assert_eq!(interval(0, 10), None);
        assert_eq!(interval(10, 5), None);
        assert_eq!(interval(10, 10), Some(0));
        assert_eq!(interval(10, 35), Some(25));
    }
}

#[cfg(test)]
#[path = "gpu_time/tests_timeline.rs"]
mod tests_timeline;

#[cfg(test)]
#[path = "gpu_time/tests_bench.rs"]
mod tests_bench;
