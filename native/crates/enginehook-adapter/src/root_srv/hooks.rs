//! The function the node-producer call site reaches.

use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::refusal::{Value, stop_with};
use enginehook_d3d12::descriptor::arena;
use enginehook_telemetry::count;

use super::{NODE_CALLEE_MISSING, NODE_OUTSIDE_ARENA, SEAM};

/// The engine's root-SRV setter (row field `callee_rva`), stored by the
/// installer before it patches the call.
pub static CALLEE: AtomicUsize = AtomicUsize::new(0);

type Setter = extern "system" fn(*mut u8, u64, u64) -> u64;

/// Replaces the call. The 0x64-byte node's GPU VA in the native arena buffer
/// the regions seam published. Inside the registered arena it goes to the
/// engine's setter unchanged; otherwise a named stop with the fields. `size`
/// is the full `r8` (the caller's `mov r8d, 0x64` zero-extends; the setter
/// stores all 64 bits at `ctx+0xDA60`).
pub extern "system" fn node_producer(ctx: *mut u8, address: u64, size: u64) -> u64 {
    count!(super::NODE_REQUESTS);
    if !arena::contains(address, size) {
        count!(super::NODE_REFUSED);
        stop_with(
            SEAM,
            NODE_OUTSIDE_ARENA,
            &[
                ("ctx", Value::Hex(ctx as u64)),
                ("address", Value::Hex(address)),
                ("size", Value::Hex(size)),
                ("arena_va", Value::Hex(arena::gpu_va().unwrap_or(0))),
            ],
        )
    }
    let callee = CALLEE.load(Ordering::Acquire);
    if callee == 0 {
        count!(super::NODE_REFUSED);
        stop_with(SEAM, NODE_CALLEE_MISSING, &[("address", Value::Hex(address))])
    }
    count!(super::NODE_APPLIED);
    // SAFETY: the setter's address, measured from the verified call bytes of
    // the same image; it takes (ctx, address, size) in rcx, rdx, r8.
    let setter: Setter = unsafe { std::mem::transmute::<usize, Setter>(callee) };
    setter(ctx, address, size)
}
