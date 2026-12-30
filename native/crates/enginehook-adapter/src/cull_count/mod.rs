//! Measuring build only: what the title's own meshlet culling keeps.
//!
//! The hooks sit on calls the title makes anyway and run the engine's
//! function with its arguments; they change nothing the title reads:
//!
//! - the close of a batch-cull flush (five calls): before it runs, the flush's block
//!   holds the batches and candidate meshlets the CPU counted;
//! - the depth-pyramid build (three calls): the render phase and whether it is the
//!   variant with CPU occluders.
//!
//! The rows also name three globals that are only read: the batch-cull ring,
//! the compute-culling totals and the LOD scale. The engine's buffer records
//! are resolved here to their native resources; the backend
//! (`enginehook_d3d12::measure::gpu_time::cull_on`) copies those behind the title's own
//! barriers.

mod install;
#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_d3d12::measure::gpu_time::cull::{Flush, Place};

use enginehook_seam::title_tls;

pub use install::{audit, install, install_table};

/// Seam of the culling counts.
pub const SEAM: &str = "measure/cull-count";

/// Title TLS: render phase, flush index of the phase, the two flush blocks
/// (32 bytes each) and the current viewport.
const TLS_PHASE: usize = 0x950;
const TLS_FLUSH: usize = 0x8A4;
const TLS_BLOCKS: usize = 0x8B0;
const TLS_VIEWPORT: usize = 0x12B8;
/// Flush block: argument records, batches, candidate meshlets, closed.
const BLOCK_BYTES: usize = 0x20;
const BLOCK_BATCHES: usize = 0x10;
const BLOCK_MESHLETS: usize = 0x14;
const BLOCK_CLOSED: usize = 0x18;
/// Viewport: vertical field of view in degrees, perspective flag.
const VIEWPORT_FOV: usize = 0x6D8;
const VIEWPORT_PERSPECTIVE: usize = 0x714;
/// Engine buffer record: the native resource.
const RECORD_RESOURCE: usize = 0x20;
/// Distance between two views' totals slots.
const TOTALS_STRIDE: usize = 0x10;
/// The phase whose viewport is the camera's: visible meshlets.
const CAMERA_PHASE: u32 = 67;

/// The engine functions and globals (absolute), set by `install`.
static CLOSE: AtomicUsize = AtomicUsize::new(0);
static PYRAMID: AtomicUsize = AtomicUsize::new(0);
static RING: AtomicUsize = AtomicUsize::new(0);
static TOTALS: AtomicUsize = AtomicUsize::new(0);
static LOD_SCALE: AtomicUsize = AtomicUsize::new(0);

/// Reads a field of the title's memory.
///
/// # Safety
/// `base + offset` is a live, aligned `T`.
unsafe fn field<T: Copy>(base: usize, offset: usize) -> T {
    // SAFETY: by contract.
    unsafe { ((base + offset) as *const T).read_volatile() }
}

/// The recording place in the title TLS at `tls`.
///
/// # Safety
/// `tls` is a live title TLS block.
unsafe fn place_in(tls: usize) -> Place {
    // SAFETY: by contract.
    unsafe { Place { phase: field(tls, TLS_PHASE), flush: field(tls, TLS_FLUSH) } }
}

/// The recording place of this thread; the backend's reader.
fn place() -> Place {
    match title_tls::block() {
        0 => Place { phase: 0, flush: 0 },
        // SAFETY: a title thread's TLS block.
        tls => unsafe { place_in(tls) },
    }
}

/// The flush the next close ends: the engine advances the index `f` and closes
/// block `(f + 1) & 1`, `f` as it stands before. No batches when the block
/// holds none or is closed already.
///
/// # Safety
/// `tls` is a live title TLS block.
unsafe fn closing(tls: usize) -> Flush {
    // SAFETY: by contract; the blocks lie inside the TLS block.
    unsafe {
        let at = place_in(tls);
        let block = tls + TLS_BLOCKS + BLOCK_BYTES * (at.flush.wrapping_add(1) & 1) as usize;
        let open = field::<usize>(block, 0) != 0 && field::<u8>(block, BLOCK_CLOSED) == 0;
        if !open {
            return Flush { phase: at.phase, ..Flush::default() };
        }
        Flush { phase: at.phase, batches: field(block, BLOCK_BATCHES), meshlets: field(block, BLOCK_MESHLETS) }
    }
}

/// The camera's vertical field of view, from a perspective viewport.
///
/// # Safety
/// `tls` is a live title TLS block.
unsafe fn camera_fov(tls: usize) -> Option<f32> {
    // SAFETY: by contract; the viewport the title set for this phase is live.
    unsafe {
        let viewport = field::<usize>(tls, TLS_VIEWPORT);
        (viewport != 0 && field::<u8>(viewport, VIEWPORT_PERSPECTIVE) != 0).then(|| field(viewport, VIEWPORT_FOV))
    }
}

/// The native resource of the engine buffer record in the global `slot`.
///
/// # Safety
/// `slot` is a pointer-sized global holding null or a live buffer record.
unsafe fn native(slot: usize) -> usize {
    // SAFETY: by contract.
    match unsafe { field::<usize>(slot, 0) } {
        0 => 0,
        // SAFETY: as above.
        record => unsafe { field(record, RECORD_RESOURCE) },
    }
}

/// Tells the backend which buffers and values the title uses now.
fn publish(tls: usize, phase: u32) {
    let (ring, totals) = (RING.load(Ordering::Relaxed), TOTALS.load(Ordering::Relaxed));
    // SAFETY: the rows' verified globals of the loaded image.
    let watch = unsafe {
        enginehook_d3d12::measure::gpu_time::cull_on::Watch {
            ring: std::array::from_fn(|i| native(ring + 8 * i)),
            totals: std::array::from_fn(|v| native(totals + TOTALS_STRIDE * v)),
        }
    };
    enginehook_d3d12::measure::gpu_time::cull_on::watch(&watch);
    if phase == CAMERA_PHASE {
        // SAFETY: a title thread's TLS block and the row's verified global.
        if let Some(fov) = unsafe { camera_fov(tls) } {
            // SAFETY: `field` reads the same verified global of the loaded image.
            enginehook_d3d12::measure::gpu_time::cull_on::lod(unsafe { field(LOD_SCALE.load(Ordering::Relaxed), 0) }, fov);
        }
    }
}

type Pass = extern "system" fn(usize, usize, usize, usize) -> u64;

/// Runs the engine function in `target` with the title's own arguments.
fn original(target: &AtomicUsize, args: [usize; 4]) -> u64 {
    // SAFETY: `install` stored the verified call's target before it patched
    // the call; at most two integer arguments are used, all are passed on.
    let run = unsafe { std::mem::transmute::<usize, Pass>(target.load(Ordering::Acquire)) };
    run(args[0], args[1], args[2], args[3])
}

/// The hook at the calls that close a batch-cull flush.
extern "system" fn close_flush(a1: usize, a2: usize, a3: usize, a4: usize) -> u64 {
    let tls = title_tls::block();
    if tls != 0 {
        // SAFETY: a title thread's TLS block.
        let flush = unsafe { closing(tls) };
        enginehook_d3d12::measure::gpu_time::cull_on::flushed(flush);
        publish(tls, flush.phase);
    }
    original(&CLOSE, [a1, a2, a3, a4])
}

/// The hook at the calls that build a depth pyramid; `occluders` (`cl`)
/// selects the variant with CPU occluders.
extern "system" fn build_pyramid(occluders: usize, a2: usize, a3: usize, a4: usize) -> u64 {
    enginehook_d3d12::measure::gpu_time::cull_on::pyramid(place().phase, occluders & 0xFF != 0);
    original(&PYRAMID, [occluders, a2, a3, a4])
}
