//! The detour of the engine's graphics PSO decision.

use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::refusal::stop;
use enginehook_telemetry::count;

use super::decode::{PIPELINE_SHADER_SET, SET_PIXEL_SHADER, SHADER_FORCE_BYTE, force_of};
use super::{NO_SHADER_SET, NOT_INSTALLED, SEAM};

/// The engine's own decision (the displaced entry), set by the detour.
pub static ORIGINAL_DECISION: AtomicUsize = AtomicUsize::new(0);

/// Reads the pixel shader object's force flag and runs the engine's decision
/// inside the pixel-shader scope, so the `0x2B0` create it calls translates
/// the pixel stage with the flag.
///
/// One argument: the callee writes `rdx` and `r8`/`r9` before reading them,
/// and its first calls come before either path reads them; the callers set
/// only `rcx` and ignore `rax`.
pub extern "system" fn pso_decision(pipeline: *mut u8) -> u64 {
    count!(super::DECISIONS);
    // SAFETY: the title's pipeline record, whose key the decision reads.
    unsafe { crate::interface_requests::check(pipeline) };
    // SAFETY: the engine's decision record; the engine itself reads
    // `[pipeline+8]` and dereferences it unconditionally (`+0x68`).
    let set = unsafe { pipeline.add(PIPELINE_SHADER_SET).cast::<*const u8>().read_unaligned() };
    if set.is_null() {
        stop(SEAM, NO_SHADER_SET);
    }
    // SAFETY: the shader set's pixel shader slot, null for a depth-only set.
    let pixel = unsafe { set.add(SET_PIXEL_SHADER).cast::<*const u8>().read_unaligned() };
    // SAFETY: a live shader object built by the pipeline-book loader; byte
    // `+0x55` is inside its copied 0x90-byte stage record (`+0x48..+0xD8`).
    let byte = (!pixel.is_null()).then(|| unsafe { pixel.add(SHADER_FORCE_BYTE).read() });
    if byte.is_none() {
        count!(super::NO_PIXEL);
    }
    let force = force_of(byte);
    if force {
        count!(super::FORCED);
    }
    let original = ORIGINAL_DECISION.load(Ordering::Acquire);
    if original == 0 {
        stop(SEAM, NOT_INSTALLED);
    }
    // SAFETY: the detour stored the displaced entry plus the rest of the
    // function: the engine's own decision, same signature.
    let engine: extern "system" fn(*mut u8) -> u64 = unsafe { std::mem::transmute(original) };
    let create = || enginehook_d3d12::pipeline::with_pixel_shader(force, || engine(pipeline));
    let decide = || crate::pipeline_deferred::decide(pipeline.expose_provenance(), create);
    // The measuring build files the create under the set, the title's program.
    #[cfg(feature = "telemetry")]
    return enginehook_d3d12::pipeline::measure::first_use::program(set as usize, decide);
    #[cfg(not(feature = "telemetry"))]
    decide()
}
