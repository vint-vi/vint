//! Seam `frame/fence-wait`: the engine's CPU wait on a queue fence value.
//!
//! The one call of that function. The console wait reads the fence's `+0x60`
//! completed-value address and polls it with `monitorx`/`mwaitx`. The hook
//! replaces that call: the native fence's completed value, or one blocking
//! native wait.

use std::ffi::c_void;

use enginehook_contract::refusal::{Refusal, Value, hex, hresult, stop_with};
use enginehook_d3d12::console::fence::{WaitStop, Waited, wait_cpu};
use enginehook_telemetry::{count, timed};

/// Seam of the wait call.
pub const SEAM_FENCE_WAIT: &str = "frame/fence-wait";

// `device/fence-wait` counts every request with its time (the CPU time spent
// on the GPU): requests = complete + blocked + refused.
enginehook_telemetry::counters! {
    pub FENCE_WAITS = "device/fence-wait";
    pub FENCE_WAIT_COMPLETE = "device/fence-wait-complete";
    pub FENCE_WAIT_BLOCKED = "device/fence-wait-blocked";
    pub FENCE_WAIT_REFUSED = "device/fence-wait-refused";
}

/// A callback pair with a context: the engine always writes context 0; any
/// other pair is not this call's shape.
const CALLBACKS: Refusal = Refusal::new("fence-wait-callbacks");

/// The pair the engine builds: `[context, comparator]`.
#[repr(C)]
pub struct Callbacks {
    pub context: usize,
    pub comparator: usize,
}

/// `flag` only selects whether the console wait calls the comparator or
/// compares inline; with the default comparator both are the same 56-bit
/// compare, so it does not change the result.
pub extern "system" fn fence_wait(
    fence: *const c_void,
    value: u64,
    callbacks: *const Callbacks,
    _flag: u32,
) {
    wait(fence, value, callbacks)
}

/// The hook's body: decode the call once, then wait or stop by name.
pub fn wait(fence: *const c_void, value: u64, callbacks: *const Callbacks) {
    timed!(FENCE_WAITS);
    enginehook_telemetry::by_role!(FenceWait);
    // SAFETY: the engine's stack pair, live for the call; null is refused.
    let context = unsafe { callbacks.as_ref() }.map(|pair| pair.context);
    if context != Some(0) {
        count!(FENCE_WAIT_REFUSED);
        stop_with(
            SEAM_FENCE_WAIT,
            CALLBACKS,
            &[("callbacks", hex(callbacks as u64)), ("context", hex(context.unwrap_or(0) as u64))],
        )
    }
    let outcome = wait_cpu(fence.cast(), value);
    match outcome {
        Ok(Waited::Complete) => count!(FENCE_WAIT_COMPLETE),
        Ok(Waited::Blocked) => count!(FENCE_WAIT_BLOCKED),
        Err(why) => refused(fence, value, why),
    }
}

#[cold]
#[inline(never)]
fn refused(fence: *const c_void, value: u64, why: WaitStop) -> ! {
    count!(FENCE_WAIT_REFUSED);
    let detail: (&'static str, Value<'static>) = match why {
        WaitStop::Removed { reason } => ("reason", hresult(reason)),
        WaitStop::Event { hr } => ("hr", hresult(hr)),
        WaitStop::Early { completed } => ("completed", hex(completed)),
        WaitStop::Foreign => ("completed", Value::Name("none")),
    };
    stop_with(
        SEAM_FENCE_WAIT,
        Refusal::new(why.name()),
        &[("fence", hex(fence as u64)), ("value", hex(value)), detail],
    )
}
