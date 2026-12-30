//! Root arguments a draw or dispatch is about to run without (measuring
//! build).
//!
//! A title table reaches a stage as one root constant, its byte offset in the
//! view heap; a title buffer as a root address. D3D12 leaves an argument that
//! was never set undefined, so a stage that reads one takes a descriptor or an
//! address from an arbitrary place: a page fault at an address no resource
//! owns. The title's update binds only the tables its program names and a
//! signature may declare more, so what is missing is compared with what the
//! bound programs read (`pipeline/measure/reads.rs`): one a program reads is
//! named, once for each pipeline and parameter, before the native call; one
//! nobody reads is a count. Nothing is changed or stopped.
//!
//! Every draw, dispatch, mesh dispatch and indirect execute is checked. Not
//! seen: a root constant block set only in part.
//!
//! Cost per draw: the parameter mask against the signature's, a few loads and
//! one compare. The rest runs only when an argument is missing.

mod buffer_reads;

use super::recording::this_ref;
use super::This;

enginehook_telemetry::counters! {
    // Draws that lacked an argument, by what the bound programs do with it.
    pub UNSET_ROOT_ARGUMENTS = "console/list-root-arguments-unset";
    pub UNSET_ARGUMENTS_READ = "console/list-root-arguments-unset-read";
    pub UNSET_ARGUMENTS_UNKNOWN = "console/list-root-arguments-unset-unknown";
    pub OWN_COMPUTE_NEEDED = "console/list-own-compute-restore-needed";
}

/// The parameters below `declared` that `set` lacks, one bit each. The
/// parameters from `declared` on are this layer's own, set at their draws.
pub(super) const fn missing(declared: u32, set: u64) -> u64 {
    let all = if declared >= 64 { u64::MAX } else { (1u64 << declared) - 1 };
    all & !set
}

/// Checks the indirect work about to be recorded on `this`, on the bind point
/// of the bound pipeline.
#[inline]
pub(super) fn check_indirect(this: This) {
    let Some(list) = this_ref(this) else { return };
    check(this, list.draw.programs().is_compute());
}

/// Checks the work about to be recorded on `this`: every parameter of the
/// bound signature that the title or its translation declares holds an
/// argument, else the program and the parameters it reads are named once.
#[inline]
pub(super) fn check(this: This, compute: bool) {
    let Some(list) = this_ref(this) else { return };
    let bound = list.carry.get();
    if compute && bound.take_restored() {
        enginehook_telemetry::count!(OWN_COMPUTE_NEEDED);
    }
    let Some(signature) = bound.signature(compute) else { return };
    buffer_reads::check(&list.draw, bound, signature, compute);
    let declared = signature.mask_param();
    if declared == crate::pipeline::NO_MASK_PARAM {
        return;
    }
    let missing = missing(declared, bound.params(compute) | signature.placeholders);
    if missing != 0 {
        name(&list.draw, signature, compute, missing);
    }
}

#[cold]
#[inline(never)]
fn name(draw: &super::quad_mask::PixelDraw, signature: &crate::pipeline::RootSignatureObject, compute: bool, missing: u64) {
    enginehook_telemetry::count!(UNSET_ROOT_ARGUMENTS);
    let Some(reads) = draw.reads() else { return };
    let known = reads.params(signature.host());
    let read = missing & known.unwrap_or(u64::MAX);
    if read == 0 {
        return;
    }
    if known.is_some() {
        enginehook_telemetry::count!(UNSET_ARGUMENTS_READ);
    } else {
        enginehook_telemetry::count!(UNSET_ARGUMENTS_UNKNOWN);
    }
    let first = reads.first(read);
    if first == 0 {
        return;
    }
    let programs = draw.programs();
    let (front, pixel) = (format!("{:016x}", programs.front), format!("{:016x}", programs.pixel));
    let parameters = format!("{first:#x}");
    if known.is_some() {
        tracing::error!(seam = "console/list", front, pixel, compute, parameters, "a program reads root arguments never set");
    } else {
        tracing::warn!(
            seam = "console/list",
            front,
            pixel,
            compute,
            parameters,
            "root arguments never set; what the program reads is not known"
        );
    }
}
