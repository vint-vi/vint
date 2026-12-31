//! The parallel detile: one large console-image decode cut into jobs and run
//! on the host's one worker pool ([`crate::workers`]) together with the
//! thread that asked for it (the texture create's uploading thread, or a
//! DirectStorage queue worker landing a streamed upgrade).
//!
//! A decode of at least [`PARALLEL_BYTES`] of output is cut into jobs of
//! about [`JOB_BYTES`] ([`split_jobs`]: row bands of a large mip, groups of
//! small mips, faces and slices). The caller posts the batch at waited
//! priority (ahead of any background work), then claims jobs itself like any
//! worker: it never waits on a starved pool thread for more than the job
//! that thread is running. It returns only after every job finished, so the
//! staging bytes are complete before anything records the copy (ordering,
//! locks and the first-content decision are unchanged). Smaller decodes run
//! inline, the same walk.
//!
//! Each job writes one window of the output no other job touches
//! ([`Layout::placed_range`] proves the placements ascending and disjoint),
//! front to back, and never reads it back: a write-combined upload page sees
//! one sequential stream per job.
//!
//! No per-decode thread or heap allocation: the batch lives on the caller's
//! stack, the job list in a per-thread buffer that keeps its capacity.

use std::cell::RefCell;

use enginehook_contract::refusal::Refusal;
use enginehook_contract::texture::{DetileJob, Layout, Placement, Subresource, job_window, split_jobs};
use enginehook_telemetry::{count, timed};

/// The worker pool could not be started.
pub const POOL_SPAWN_FAILED: Refusal = Refusal::new("texture-detile-pool-spawn-failed");
/// A job unwound (a defect in the walk): the staging is not complete.
pub const JOB_PANICKED: Refusal = Refusal::new("texture-detile-panicked");

/// Output bytes of one job. Measured (`detile_parallel_throughput`, 16
/// logical, 5 helpers, write-combined output): 128 KiB to 1 MiB jobs all
/// reach about 31 GB/s on a 16-21 MiB decode (serial about 17 GB/s, the walk
/// is bound by the write stream); 256 KiB balances best on small decodes.
pub const JOB_BYTES: usize = 256 << 10;
/// Smallest decode cut into jobs; smaller ones run inline. A 1.3 MiB decode
/// gains 20 us split, a 0.3 MiB one nothing: waking the pool is not worth it.
pub const PARALLEL_BYTES: usize = 2 << 20;

/// The worker pool, started on the first call; answers its thread count. A
/// spawn failure is answered by name on every call.
pub fn pool_started() -> Result<usize, Refusal> {
    crate::workers::shared().map(crate::workers::Pool::workers).map_err(|_| POOL_SPAWN_FAILED)
}

/// Runs `run(0..jobs)` on the pool and the calling thread; answers when every
/// job finished, with the first refusal a job answered.
fn run_batch<F: Fn(usize) -> Result<(), Refusal> + Sync>(jobs: usize, run: &F) -> Result<(), Refusal> {
    let pool = crate::workers::shared().map_err(|_| POOL_SPAWN_FAILED)?;
    // VINT, 2026-12-31. A Direct worker already occupies one bounded
    // texture slot. Do all its tiles here, without recruiting more cores.
    if crate::storage::direct_enabled() && crate::workers::worker_index().is_some() {
        return (0..jobs).try_for_each(run);
    }
    let _helped = pool.run_batch(jobs, run, JOB_PANICKED)?;
    count!(super::TEXTURE_DETILE_HELPED, _helped);
    Ok(())
}

thread_local! {
    /// The calling thread's job list (capacity kept between decodes).
    static JOBS: RefCell<Vec<DetileJob>> = const { RefCell::new(Vec::new()) };
}

/// Output pointer shared by the jobs; each derives only its own window.
#[derive(Clone, Copy)]
struct Out(*mut u8);
// SAFETY: jobs write disjoint windows (`Layout::placed_range`).
unsafe impl Sync for Out {}
unsafe impl Send for Out {}

impl Out {
    /// The job's own window of the output.
    ///
    /// # Safety
    /// `window` lies inside the output and overlaps no other live window.
    unsafe fn window<'a>(self, window: std::ops::Range<usize>) -> &'a mut [u8] {
        // SAFETY: the caller's contract.
        unsafe { std::slice::from_raw_parts_mut(self.0.add(window.start), window.len()) }
    }
}

/// Decodes subresources `first..first + count` of the console image `tiled`
/// (every subresource, or mips of one host slice) into `out` at
/// `placements`: inline below [`PARALLEL_BYTES`] of output, else split on the
/// pool. The bytes written are the serial walk's.
pub fn detile_placed(
    layout: &Layout,
    tiled: &[u8],
    first: u32,
    count: u32,
    out: &mut [u8],
    placements: &[Placement],
) -> Result<(), Refusal> {
    detile_split(layout, tiled, first, count, out, placements, JOB_BYTES, PARALLEL_BYTES)
}

/// [`detile_placed`] at a job size and threshold (the benches vary them).
#[allow(clippy::too_many_arguments)]
pub(super) fn detile_split(
    layout: &Layout,
    tiled: &[u8],
    first: u32,
    count: u32,
    out: &mut [u8],
    placements: &[Placement],
    job_bytes: usize,
    parallel_bytes: usize,
) -> Result<(), Refusal> {
    let subresources = layout.placed_range(tiled.len(), first, count, out.len(), placements).map_err(|why| why.refusal())?;
    let bytes: usize = subresources.iter().map(Subresource::bytes).sum();
    if bytes < parallel_bytes {
        return run_inline(layout, tiled, &subresources, placements, out);
    }
    timed!(super::TEXTURE_DETILE_PARALLEL);
    JOBS.with(|jobs| {
        let mut jobs = jobs.borrow_mut();
        split_jobs(&subresources, job_bytes, layout.block[1], &mut jobs);
        let jobs = &jobs[..];
        let base = Out(out.as_mut_ptr());
        let run = |index: usize| -> Result<(), Refusal> {
            let job = jobs[index];
            let window = job_window(&subresources, placements, job).map_err(|why| why.refusal())?;
            // SAFETY: `window` lies inside `out` (checked by `placed_range`)
            // and no other job's window overlaps it; `out` is borrowed
            // mutably for the whole batch.
            let window = unsafe { base.window(window) };
            layout.detile_job(tiled, &subresources, placements, job, window).map_err(|why| why.refusal())
        };
        run_batch(jobs.len(), &run)
    })
}

/// `Decode::None`: tight source rows (`tight[i]`: its offset in `bytes`, row
/// bytes, rows and depth) copied into `out` at `placements`, split on the
/// pool like a decode above [`PARALLEL_BYTES`]. The placements must ascend
/// without overlap inside `out` and the sources lie inside `bytes`, or the
/// copy is `texture-detile-footprint`.
pub fn pack_placed(bytes: &[u8], tight: &[Subresource], out: &mut [u8], placements: &[Placement]) -> Result<(), Refusal> {
    const FOOTPRINT: Refusal = enginehook_contract::texture::DetileRefusal::Footprint.refusal();
    if tight.len() != placements.len() {
        return Err(FOOTPRINT);
    }
    let mut free = 0usize;
    let mut total = 0usize;
    for (s, p) in tight.iter().zip(placements) {
        // Before the subtractions below: an empty subresource is the refusal,
        // not an underflow.
        if s.height == 0 || s.depth == 0 {
            return Err(FOOTPRINT);
        }
        let end = (s.depth as usize - 1) * p.depth_pitch + (s.height as usize - 1) * p.row_pitch + s.row_pitch;
        if p.row_pitch < s.row_pitch || p.depth_pitch < p.row_pitch * s.height as usize
            || p.offset < free || p.offset + end > out.len() || s.offset + s.bytes() > bytes.len()
        {
            return Err(FOOTPRINT);
        }
        free = p.offset + end;
        total += s.bytes();
    }
    let copy = |job: DetileJob, window: &mut [u8]| {
        let start = job_window(tight, placements, job).map_err(|why| why.refusal())?.start;
        let (y0, y1) = job.band.unwrap_or((0, 0));
        for (s, p) in tight[job.first as usize..(job.first + job.count) as usize].iter().zip(&placements[job.first as usize..]) {
            let (from, to) = if job.band.is_some() { (y0, y1) } else { (0, s.height) };
            for z in 0..s.depth as usize {
                for y in from as usize..to as usize {
                    let src = s.offset + z * s.depth_pitch + y * s.row_pitch;
                    let dst = p.offset + z * p.depth_pitch + y * p.row_pitch - start;
                    window[dst..dst + s.row_pitch].copy_from_slice(&bytes[src..src + s.row_pitch]);
                }
            }
        }
        Ok(())
    };
    if total < PARALLEL_BYTES {
        let job = DetileJob { first: 0, count: tight.len() as u32, band: None };
        let window = job_window(tight, placements, job).map_err(|why| why.refusal())?;
        return copy(job, &mut out[window]);
    }
    timed!(super::TEXTURE_DETILE_PARALLEL);
    JOBS.with(|jobs| {
        let mut jobs = jobs.borrow_mut();
        split_jobs(tight, JOB_BYTES, 1, &mut jobs);
        let jobs = &jobs[..];
        let base = Out(out.as_mut_ptr());
        let run = |index: usize| -> Result<(), Refusal> {
            let job = jobs[index];
            let window = job_window(tight, placements, job).map_err(|why| why.refusal())?;
            // SAFETY: as in `detile_placed`: checked above, disjoint windows.
            let window = unsafe { base.window(window) };
            copy(job, window)
        };
        run_batch(jobs.len(), &run)
    })
}

/// The whole range on the calling thread, one job per subresource group.
fn run_inline(layout: &Layout, tiled: &[u8], subresources: &[Subresource], placements: &[Placement], out: &mut [u8]) -> Result<(), Refusal> {
    let job = DetileJob { first: 0, count: subresources.len() as u32, band: None };
    let window = job_window(subresources, placements, job).map_err(|why| why.refusal())?;
    layout.detile_job(tiled, subresources, placements, job, &mut out[window]).map_err(|why| why.refusal())
}
