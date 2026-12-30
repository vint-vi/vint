//! Device slots whose console request has no PC host operation and whose
//! answer the title's own call site handles. Declared from `dispatch.rs`.
//!
//! - The return value is dead: the next instruction starts the staging
//!   `XMemVirtualAlloc` and nothing reads `eax`. A console driver hint has no
//!   D3D12 host operation, so the documented call is a counted no-op that
//!   answers `S_OK`; any other feature/value is `driver-hint-shape`.
//! - **`0x1C8`** (graphics) and **`0x218`** (compute): the request names an
//!   engine cache node that carries a console-compiled pipeline blob. A PC
//!   device cannot load a console GPU blob, so the slot declines with
//!   `E_NOTIMPL` and a null `*out`. The title handles that answer by its own
//!   branch, proved at both sites. Every pipeline is then the native create
//!   from the engine's description (with the pipeline lane's own disk cache),
//!   never a console blob.

use super::super::{count_applied, count_refused, stop, PIPELINE_IID};
use crate::object::{self, HRESULT, Iid, This};

/// The one driver-hint feature the title asks (`mov edx, 11Fh`).
pub const DRIVER_HINT_FEATURE: u32 = 0x11F;
/// The one driver-hint value the title asks (`mov r8d, 1`).
pub const DRIVER_HINT_VALUE: u32 = 1;
/// A driver hint other than the documented `(0x11F, 1)`.
pub const DRIVER_HINT_SHAPE: &str = "driver-hint-shape";
/// The cache request named no cache node.
pub const CACHED_RECORD_MISSING: &str = "cached-record-missing";
/// The cache request named no out slot to null.
pub const CACHED_OUT: &str = "cached-pipeline-out";
/// The reason both cache slots decline (logged once, never a stop).
pub const CACHED_DECLINED: &str = "cached-pipeline-console-blob";

/// Whether a driver hint is the documented one. Device-free.
pub fn driver_hint_shape(feature: u32, value: u32) -> Result<(), &'static str> {
    if feature == DRIVER_HINT_FEATURE && value == DRIVER_HINT_VALUE {
        Ok(())
    } else {
        Err(DRIVER_HINT_SHAPE)
    }
}

/// `SetDriverHintX(feature, value)`.
pub(crate) extern "system" fn driver_hint(_this: This, feature: u32, value: u32) -> HRESULT {
    driver_hint_body(feature, value)
}

/// [`driver_hint`]'s body in safe Rust: no host operation, one applied count.
pub(super) fn driver_hint_body(feature: u32, value: u32) -> HRESULT {
    if driver_hint_shape(feature, value).is_err() {
        count_refused();
        stop(DRIVER_HINT_SHAPE);
    }
    count_applied();
    object::S_OK
}

/// The graphics pipeline-cache request (`0x1C8`): `(device, node + 0x40,
/// &IID_ID3D12PipelineState, &out)`.
pub(crate) extern "system" fn create_cached_graphics(
    _this: This,
    record: *const u8,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    cached_body(record, iid, out)
}

/// The compute pipeline-cache request (`0x218`): `(device, node + 0x18,
/// &IID_ID3D12PipelineState, &out)`.
pub(crate) extern "system" fn create_cached_compute(
    _this: This,
    record: *const u8,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    cached_body(record, iid, out)
}

/// One cache request, declined: the arguments the call sites always pass are
/// checked by name, `*out` is nulled and the answer is `E_NOTIMPL`, which the
/// title's own branch turns into the description create. The record is not
/// read. Counted as a refused request (the tolerated one), as `0x288` is.
pub(super) fn cached_body(record: *const u8, iid: *const Iid, out: *mut This) -> HRESULT {
    if record.is_null() {
        count_refused();
        stop(CACHED_RECORD_MISSING);
    }
    if !object::is(iid, &[PIPELINE_IID]) {
        count_refused();
        stop("pipeline-iid");
    }
    if out.is_null() {
        count_refused();
        stop(CACHED_OUT);
    }
    // SAFETY: `out` is the caller's stack slot, checked non-null.
    unsafe { out.write(std::ptr::null()) };
    count_refused();
    enginehook_telemetry::once! {
        tracing::info!(
            seam = "console/device",
            shape = CACHED_DECLINED,
            "console device: cached console pipelines declined; the title creates from the description"
        );
    }
    object::E_NOTIMPL
}

#[cfg(test)]
#[path = "tests_declined_slot.rs"]
mod tests;
