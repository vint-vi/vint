//! Seam `policy/loading-screens`: the engine's loading-screen context
//! (none, boot intro, legal, load game/level, map change) has one setter;
//! this seam observes it and tells the present pacer whether loading screens
//! are active, so their presents are held to at most 30 fps.
//!
//! While the context is not none the main loop runs only the loading-screen
//! loop (installed by the init) and no game update. The four `call rel32` to
//! the setter are its every caller; each is redirected here. The hook runs the
//! engine's own setter (the target decoded from the rows, never a literal),
//! then publishes `context != 0`.

mod install;
#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::refusal::{Refusal, stop};

pub use install::{audit, install, install_table};

/// Seam of the loading-screen context setter.
pub const SEAM: &str = "policy/loading-screens";

enginehook_telemetry::counters! {
    pub HOOK_CALLS = "loading-screens/context-sets";
}

const SETTER_UNRESOLVED: Refusal = Refusal::new("loading-screens-setter-unresolved");

/// Address of the engine's context setter, set by `install` from the rows
/// before any byte is patched.
static SETTER: AtomicUsize = AtomicUsize::new(0);

pub(super) fn set_setter(address: usize) {
    SETTER.store(address, Ordering::Release);
}

/// Loading screens are active for every context but none (0).
pub const fn active(context: u32) -> bool {
    context != 0
}

/// The hook: runs the engine's own setter, then publishes the state.
pub extern "system" fn set_context(context: u32) -> u64 {
    enginehook_telemetry::count!(HOOK_CALLS);
    let setter = SETTER.load(Ordering::Acquire);
    if setter == 0 {
        stop(SEAM, SETTER_UNRESOLVED);
    }
    // SAFETY: the engine's setter inside the mapped image, decoded from the
    // verified call instructions; `u64(u32)` (the callers ignore the result).
    let original: extern "system" fn(u32) -> u64 =
        unsafe { std::mem::transmute::<usize, extern "system" fn(u32) -> u64>(setter) };
    let result = original(context);
    enginehook_d3d12::present::pacer::set_loading_screens(active(context));
    // The chunk probe's forced load starts at gameplay (diagnostic build).
    #[cfg(feature = "chunk-probe-all")]
    crate::streamed_chunks::probe_all_loading_context(context);
    tracing::debug!(context, "loading-screens: context set");
    result
}
