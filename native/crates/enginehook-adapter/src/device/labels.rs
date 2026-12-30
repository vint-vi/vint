//! Seam `create/label-array`: the engine's array of 128 GPU sync labels.
//!
//! The device create calls an engine function and stores the block. The hook runs the
//! engine's own allocation (the block stays the engine's, freed by its teardown) and
//! registers its base with the console layer ([`register_label_array`]). The label
//! memory is CPU-only from here on.

use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::refusal::{Refusal, stop};
use enginehook_d3d12::console::labels::register_label_array;
use enginehook_telemetry::count;

/// Seam of the label array allocation.
pub const SEAM_LABEL_ARRAY: &str = "create/label-array";
/// The request the engine makes (`ecx`, `edx`).
pub const ARRAY_RCX: usize = 0x80;
pub const ARRAY_RDX: usize = 0x400;

enginehook_telemetry::counters! {
    pub LABEL_ARRAYS = "device/label-array";
    pub LABEL_REFUSED = "device/label-array-refused";
}

const ARRAY_SHAPE: Refusal = Refusal::new("label-array-shape");
const CALL_MISSING: Refusal = Refusal::new("label-call-missing");

/// The engine's own function, the call's target, recorded by the installer
/// from the verified row before it patches.
static ALLOC: AtomicUsize = AtomicUsize::new(0);

/// Records the call the hook runs; `false` for a null target.
pub fn set_alloc(target: usize) -> bool {
    ALLOC.store(target, Ordering::Release);
    target != 0
}

/// The request's shape: exactly the engine's `(0x80, 0x400)`.
pub fn validate_array(rcx: usize, rdx: usize) -> Result<(), Refusal> {
    if rcx != ARRAY_RCX || rdx != ARRAY_RDX {
        return Err(ARRAY_SHAPE);
    }
    Ok(())
}

pub extern "system" fn label_array_alloc(rcx: usize, rdx: usize) -> *mut u8 {
    let target = ALLOC.load(Ordering::Acquire);
    let checked = if target == 0 { Err(CALL_MISSING) } else { validate_array(rcx, rdx) };
    if let Err(refusal) = checked {
        count!(LABEL_REFUSED);
        stop(SEAM_LABEL_ARRAY, refusal)
    }
    // SAFETY: the engine's own allocator entry with its two register
    // arguments, the verified target of the row's call.
    let alloc: extern "system" fn(usize, usize) -> *mut u8 = unsafe { std::mem::transmute(target) };
    let base = alloc(rcx, rdx);
    match register_label_array(base as u64).map_err(Refusal::new) {
        Ok(()) => {
            count!(LABEL_ARRAYS);
            base
        }
        Err(refusal) => {
            count!(LABEL_REFUSED);
            stop(SEAM_LABEL_ARRAY, refusal)
        }
    }
}
