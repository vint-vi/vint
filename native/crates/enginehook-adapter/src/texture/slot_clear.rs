//! Mode 0 of the pair writer: the render-target clear of the five-slot pair
//! textures the CPU reads through their CPU address.
//!
//! With the view's mode byte clear it does not Dispatch: it calls an engine
//! function for the slot's `object_a` holder and `object_b` holder. That call
//! binds the texture as the render target and clears it. No barrier leaves
//! `RENDER_TARGET` before the slot is promoted readable, so the barrier path
//! records no copy and the gate stopped as `texture-readback-write-unended`.
//!
//! **The layout at the clear.** The pair textures are created with bind 0xA8;
//! the engine starts their state at code 5, host layout `UNORDERED_ACCESS`, the
//! plan's creation layout. With the context's state tracking on
//! (`[ctx + 0x1220C] == 1`) the clear asks state 0x11D (`RENDER_TARGET`) for
//! the bound target:
//! - the context already named the texture in this epoch
//!   (`[record + 8*ctx + 0x88] == [ctx + 0x12194]`): an immediate transition,
//!   flushed before the clear;
//! - first use in the context: a first-use record, no barrier now; the
//!   submission resolves it on the fixup context into the barrier from the
//!   texture's state at the end of the previous lists, and submits that list
//!   before this one.
//! Either way the texture is in `RENDER_TARGET` at the clear in GPU order, but
//! in the second case the barrier is recorded after this call, so the barriers
//! recorded so far cannot show it. The hook states `RENDER_TARGET` from that
//! contract, gated on the tracking byte (`context_tracking`); with tracking off
//! the engine records no transition and the hook stops by name.
//!
//! - **Decision** ([`slot_clear_end`], the two calls of mode 0, same arguments,
//!   `rcx` the render-thread device context `[TLS + 0x12A8]`): the engine's own
//!   call, then the copy of the cleared texture into its readback child on the
//!   same list (`record_clear_end_copy`: `RENDER_TARGET -> COPY_SOURCE`, the
//!   copy, back to `RENDER_TARGET`). `rcx` is the device context itself (kind
//!   byte 1 or 2: a graphics context; the clear is a direct-list command). The
//!   clear value is the texture's own, kept in the engine's record of it
//!   (written once by the create), so two clears leave the same bytes: when the
//!   child already holds one and nothing wrote the texture since, the copy is
//!   left out (`readback::holds_clear`). It would cost the card more than the
//!   copy: the next clear waits until the rows crossed the bus.
//! - **Completion**: the copy is noted on the list and stamped at its
//!   submission; the promotion gate (`readback::readiness_gate`) waits that
//!   value, as for a Dispatch-ended write.
//! - **Failure**: a context kind that is not a graphics one, state tracking
//!   off, a null list or no child stop by name.

use std::sync::OnceLock;

use enginehook_contract::refusal::{Refusal, Value};
use enginehook_telemetry::count;

use super::NOT_INSTALLED;
use super::readback::object_resource;
use super::slot_readback::NO_LIST;

enginehook_telemetry::counters! {
    // Mode-0 render-target clears of a pair texture copied into its child.
    pub CLEAR_COPIES = "create/texture/slot-clear-copies";
    // Those left out: the child already holds a clear of the texture.
    pub CLEAR_COPIES_HELD = "create/texture/slot-clear-copies-held";
}

/// The device context's kind byte is not a graphics context (1 or 2).
pub const CONTEXT_KIND: Refusal = Refusal::new("texture-slot-clear-context-kind");
/// The context's state tracking was off for the clear: the engine recorded
/// no transition to `RENDER_TARGET`, so the clear's layout is not proven.
pub const UNTRACKED: Refusal = Refusal::new("texture-slot-clear-untracked");

/// The facts of the two rows (`sites/texture.toml`, form `slot-clear-end`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct ClearFacts {
    pub callee: usize,
    /// The device context's kind byte and its current list (kinds 1, 2).
    pub context_kind: usize,
    pub context_list: usize,
    /// The context's state-tracking byte (1: on).
    pub context_tracking: usize,
}

static FACTS: OnceLock<ClearFacts> = OnceLock::new();

/// Publishes the facts with an absolute callee before the rows are patched.
pub(super) fn set_facts(image_base: usize, facts: ClearFacts) {
    let _ = FACTS.set(ClearFacts { callee: image_base + facts.callee, ..facts });
}

/// Whether the engine's state tracking byte `tracking` states the clear's
/// transition to `RENDER_TARGET` (module note). Pure.
pub(super) fn tracked(tracking: u8) -> bool {
    tracking == 1
}

/// Whether a device context of kind byte `kind` is a graphics context (the
/// clear's list is its direct list). Pure.
pub(super) fn graphics_kind(kind: u8) -> bool {
    matches!(kind, 1 | 2)
}

type Bind = extern "system" fn(u64, u64, u64, u64, u64, u64, u64) -> u64;

#[cold]
#[inline(never)]
fn stop(refusal: Refusal, holder: u64, value: u64) -> ! {
    super::call_sites::stop_located(refusal, &[("holder", Value::Hex(holder)), ("value", Value::Hex(value))])
}

/// Replaces mode 0's call: the engine's own bind and clear, then the copy of
/// the cleared texture.
pub extern "system" fn slot_clear_end(ctx: u64, has: u64, holder: u64, a4: u64, a5: u64, a6: u64, a7: u64) -> u64 {
    let Some(facts) = FACTS.get() else { stop(NOT_INSTALLED, holder, 0) };
    // SAFETY: the engine's function, verified against the rows' rel32; its
    // seven-argument signature (the last three bytes on the stack, passed through
    // as they are).
    let engine: Bind = unsafe { std::mem::transmute::<usize, Bind>(facts.callee) };
    let answer = enginehook_d3d12::texture::readback::producing(|| engine(ctx, has, holder, a4, a5, a6, a7));
    // `has` is `holder != 0` (`setnz dl`); with no holder the call unbinds
    // and clears nothing.
    // SAFETY: `holder` is the address of the engine's stack slot holding the
    // texture holder.
    if has as u32 == 0 || holder == 0 || unsafe { (holder as *const usize).read() } == 0 {
        return answer;
    }
    // SAFETY: the stack slot holds the holder: `object_resource` follows
    // `[[[slot]] + 8] + 0x20` with a null check at each step.
    let resource = unsafe { object_resource(holder as usize) }.unwrap_or_else(|refusal| stop(refusal, holder, 0));
    // SAFETY: `ctx` is the engine's live device context (`rcx` of the call).
    let (kind, list, tracking) = unsafe {
        let at = ctx as usize;
        (
            ((at + facts.context_kind) as *const u8).read(),
            ((at + facts.context_list) as *const usize).read(),
            ((at + facts.context_tracking) as *const u8).read(),
        )
    };
    if !graphics_kind(kind) {
        stop(CONTEXT_KIND, holder, u64::from(kind));
    }
    if !tracked(tracking) {
        stop(UNTRACKED, holder, u64::from(tracking));
    }
    if list == 0 {
        stop(NO_LIST, holder, ctx);
    }
    // SAFETY: the context's current list (checked against the console table
    // inside) and the holder's live texture, just cleared as a render target
    // with tracking on (module note).
    match unsafe { enginehook_d3d12::console::list::record_clear_end_copy(list as *mut _, resource as *mut _) } {
        Ok(true) => count!(CLEAR_COPIES),
        Ok(false) => count!(CLEAR_COPIES_HELD),
        Err(refusal) => super::call_sites::stop_located(
            refusal,
            &[("holder", Value::Hex(holder)), ("resource", Value::Hex(resource as u64)), ("list", Value::Hex(list as u64))],
        ),
    }
    answer
}
