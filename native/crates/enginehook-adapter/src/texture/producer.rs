//! - **UAV writer** ([`writer_end`]). It binds the views `views[0..3]` as UAVs
//!   (state 5, vtable `+0x1F0`), Dispatches (`+0x160`), then asks state 1 for
//!   each of them (`+0x1F0`). The encoder defers that request into the
//!   context's barrier batch, flushed at the next draw, Dispatch or `Close`:
//!   that barrier (`UNORDERED_ACCESS -> SHADER_RESOURCE`) ends the write and
//!   records the copy (`console::list::barrier_readback`). After the engine
//!   call the hook opens the write of every view's texture that has a produced
//!   child (`readback::writer_opened`); a view without one is no texture the
//!   CPU reads (counted).
//! - **Group Dispatch** ([`group_dispatch_end`], the slot's group views when
//!   the flags byte has bit 8). Nothing asks a read state after it. The hook
//!   runs the engine call, then records the copy of the view's texture on the
//!   render context's current list (`record_produced_copy`): the direct list,
//!   or the async compute list when async compute is on (the one the slot write
//!   ends use: `slot_readback::render_list`). The copy is stamped with that
//!   list's own queue clock and the gate waits that queue's fence.
//! - The group's clear arm and mode 0 of an engine function are render-target
//!   clears: `slot_clear::slot_clear_end`.
//!
//! **Failure**: a view whose record or resource is null, a null or foreign
//! list, or a texture without a produced child at the Dispatch copy stop by
//! name.

use std::sync::OnceLock;

use enginehook_contract::refusal::{Refusal, Value};
use enginehook_d3d12::texture::readback as host;
use enginehook_telemetry::count;

use super::NOT_INSTALLED;
use super::slot_readback::{NO_LIST, render_list};

enginehook_telemetry::counters! {
    // UAV writer views whose write was opened / that have no produced child.
    pub WRITER_OPENS = "create/texture/producer-writer-opens";
    pub WRITER_UNREAD = "create/texture/producer-writer-unread";
    // Group Dispatches copied / whose view is null or has no produced child.
    pub GROUP_COPIES = "create/texture/producer-group-copies";
    pub GROUP_UNREAD = "create/texture/producer-group-unread";
}

/// A UAV view whose texture record or native resource is null.
pub const VIEW: Refusal = Refusal::new("texture-producer-view");

/// The callees of the producer rows (absolute once published).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct ProducerFacts {
    pub writer: usize,
    pub group_dispatch: usize,
}

static FACTS: OnceLock<ProducerFacts> = OnceLock::new();

/// Publishes the callees (absolute) before the rows are patched.
pub(super) fn set_facts(image_base: usize, facts: ProducerFacts) {
    let _ = FACTS.set(ProducerFacts { writer: image_base + facts.writer, group_dispatch: image_base + facts.group_dispatch });
}

#[cold]
#[inline(never)]
fn stop(refusal: Refusal, view: u64, value: u64) -> ! {
    super::call_sites::stop_located(refusal, &[("view", Value::Hex(view)), ("value", Value::Hex(value))])
}

/// The native resource of the engine texture view `view`:
/// `[[view + 8] + 0x20]` (the view's texture record, its resource).
///
/// # Safety
/// `view` is a live engine texture view.
pub(super) unsafe fn view_resource(view: usize) -> Result<usize, Refusal> {
    // SAFETY: by this function's contract; each pointer checked before use.
    unsafe {
        let record = ((view + 8) as *const usize).read();
        if record == 0 {
            return Err(VIEW);
        }
        match ((record + 0x20) as *const usize).read() {
            0 => Err(VIEW),
            resource => Ok(resource),
        }
    }
}

type Writer = extern "system" fn(u64, u64, u64, u64, u64, u64) -> u64;

/// Replaces the engine's call of the UAV writer: the
/// engine's own binds, Dispatch and read-state requests, then the write of
/// each view's produced child is open until that request's barrier.
pub extern "system" fn writer_end(obj: u64, context: u64, views: u64, inputs: u64, a5: u64, a6: u64) -> u64 {
    let Some(facts) = FACTS.get() else { stop(NOT_INSTALLED, 0, views) };
    // SAFETY: the engine's function, verified against the rows' rel32; six
    // arguments, the last two on the stack, passed through.
    let engine: Writer = unsafe { std::mem::transmute::<usize, Writer>(facts.writer) };
    let answer = host::producing(|| engine(obj, context, views, inputs, a5, a6));
    if views == 0 {
        stop(VIEW, 0, 0);
    }
    for i in 0..3 {
        // SAFETY: the caller's three view pointers (`views[0..3]`, each
        // null or a live view), read after the call that used them.
        let view = unsafe { ((views as usize + 8 * i) as *const usize).read() };
        if view == 0 {
            continue;
        }
        // SAFETY: a view the engine just bound and dispatched with.
        let resource = unsafe { view_resource(view) }.unwrap_or_else(|refusal| stop(refusal, view as u64, i as u64));
        match host::writer_opened(resource as *mut _) {
            Some(_) => count!(WRITER_OPENS),
            None => count!(WRITER_UNREAD),
        }
    }
    answer
}

type GroupDispatch = extern "system" fn(u64, u64, u64, u64, u64) -> u64;

/// Replaces the engine's call of the group Dispatch: the engine's own bind and Dispatch of the group view, then the
/// copy of its texture on the render context's current list.
pub extern "system" fn group_dispatch_end(block: u64, context: u64, a3: u64, a4: u64, view: u64) -> u64 {
    let Some(facts) = FACTS.get() else { stop(NOT_INSTALLED, view, 0) };
    // SAFETY: the engine's function, verified against the row's rel32; five
    // arguments (the view on the stack), passed through.
    let engine: GroupDispatch = unsafe { std::mem::transmute::<usize, GroupDispatch>(facts.group_dispatch) };
    let answer = host::producing(|| engine(block, context, a3, a4, view));
    if view == 0 {
        // The engine then binds the block's own textures, no group view.
        count!(GROUP_UNREAD);
        return answer;
    }
    // SAFETY: the view the engine just bound and dispatched with.
    let resource = unsafe { view_resource(view as usize) }.unwrap_or_else(|refusal| stop(refusal, view, 0));
    if host::produced(resource as *mut _).is_none() {
        count!(GROUP_UNREAD);
        return answer;
    }
    // SAFETY: the engine's live render context wrapper (`rdx` of the call).
    let list = unsafe { render_list(context as usize) }.unwrap_or_else(|refusal| stop(refusal, view, context));
    if list == 0 {
        stop(NO_LIST, view, context);
    }
    // SAFETY: the context's current list (checked against the console table
    // inside) and the view's live texture, just written as a UAV there.
    if let Err(refusal) = unsafe { enginehook_d3d12::console::list::record_produced_copy(list as *mut _, resource as *mut _) } {
        super::call_sites::stop_located(
            refusal,
            &[("view", Value::Hex(view)), ("resource", Value::Hex(resource as u64)), ("list", Value::Hex(list as u64))],
        );
    }
    count!(GROUP_COPIES);
    answer
}

/// The known non-writers of the diagnostics cross-check (rows
/// `non-writer-scope`, patched in diagnostics builds only): their engine
/// call runs inside `readback::non_writer`, so the barriers they record on
/// a produced child are counted by kind, not reported as write candidates.
static FIRST_USE_RESOLVE: OnceLock<usize> = OnceLock::new();
static SECTION_END: OnceLock<usize> = OnceLock::new();

/// Publishes a non-writer row's absolute callee before it is patched.
#[cfg(feature = "diagnostics")]
pub(super) fn set_non_writer(image_base: usize, which: host::NonWriter, callee_rva: usize) {
    let cell = match which {
        host::NonWriter::FirstUseResolve => &FIRST_USE_RESOLVE,
        host::NonWriter::AsyncSectionEnd => &SECTION_END,
    };
    let _ = cell.set(image_base + callee_rva);
}

type OneArg = extern "system" fn(u64) -> u64;
type TwoArgs = extern "system" fn(u64, u64) -> u64;

/// Replaces the submission's call: the engine's first-use resolve, as a known
/// non-writer.
pub extern "system" fn first_use_resolve_scope(records: u64) -> u64 {
    let Some(&callee) = FIRST_USE_RESOLVE.get() else { stop(NOT_INSTALLED, 0, records) };
    // SAFETY: the engine's function, verified against the row's rel32; one
    // argument.
    let engine: OneArg = unsafe { std::mem::transmute::<usize, OneArg>(callee) };
    host::non_writer(host::NonWriter::FirstUseResolve, || engine(records))
}

/// Replaces one more call of the engine: the async compute section end's barrier flush, as a
/// known non-writer.
pub extern "system" fn section_end_scope(context: u64, entry: u64) -> u64 {
    let Some(&callee) = SECTION_END.get() else { stop(NOT_INSTALLED, 0, context) };
    // SAFETY: the engine's function, verified against the row's rel32; two
    // arguments.
    let engine: TwoArgs = unsafe { std::mem::transmute::<usize, TwoArgs>(callee) };
    host::non_writer(host::NonWriter::AsyncSectionEnd, || engine(context, entry))
}
