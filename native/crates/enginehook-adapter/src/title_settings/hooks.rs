//! The detour of the settings manager's update, of the boot graph's end, and
//! the draw distance after the title's world start.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicUsize, Ordering};

use enginehook_contract::refusal::stop;
use enginehook_settings::hub;
use enginehook_settings::knobs::{KNOB_COUNT, KNOBS};
use enginehook_telemetry::count;

use super::decode::{Layout, chosen_scale, gate, request_copy};
use super::{NOT_INSTALLED, SEAM};

/// The engine's own update (the displaced entry), set by the detour.
pub static ORIGINAL_UPDATE: AtomicUsize = AtomicUsize::new(0);
/// The title's request function.
pub static REQUEST_AT: AtomicUsize = AtomicUsize::new(0);
/// The boot graph's global.
pub static BOOT_GRAPH_AT: AtomicUsize = AtomicUsize::new(0);
/// The manager's layout.
pub static LAYOUT: OnceLock<Layout> = OnceLock::new();
/// The engine's own boot-graph end (the displaced entry), set by the detour.
pub static ORIGINAL_GRAPH_END: AtomicUsize = AtomicUsize::new(0);
/// The title's boot-graph end returned: the graph ran, was freed and its
/// global cleared.
static BOOT_GRAPH_ENDED: AtomicBool = AtomicBool::new(false);

/// The title's distance start, which the redirected call named.
pub static WORLD_START_AT: AtomicUsize = AtomicUsize::new(0);
/// The global the world's distances are scaled by.
pub static WORLD_SCALE_AT: AtomicUsize = AtomicUsize::new(0);

/// Stands at the one call of an engine function, the title's start of its
/// distance scales (at boot and at every world load): the start runs unchanged
/// and leaves 1.0; a draw distance the user chose is then put back, as the
/// title's own settings apply had put it there. Left to the title, nothing is
/// written. No argument; the caller reads no result.
pub extern "system" fn world_start() {
    let (start, scale) = (WORLD_START_AT.load(Ordering::Acquire), WORLD_SCALE_AT.load(Ordering::Acquire));
    if start == 0 || scale == 0 {
        stop(SEAM, NOT_INSTALLED);
    }
    // SAFETY: the function the redirected call named (row `world_start_call`).
    let engine: extern "system" fn() = unsafe { std::mem::transmute(start) };
    engine();
    let Some(chosen) = chosen_scale(&hub::settings().title) else { return };
    // SAFETY: the title's own `f32` global, aligned (the plan proved both the
    // start's and the apply's store write it); the title stores it whole too.
    unsafe { AtomicU32::from_ptr(scale as *mut u32) }.store(chosen, Ordering::Relaxed);
    count!(super::WORLD_SCALES);
    tracing::info!(scale = f32::from_bits(chosen), "settings: the draw distance stands after the world's start");
}

/// Whether the title's boot graph ended: before it the title takes no request
/// of ours.
pub fn booted() -> bool {
    BOOT_GRAPH_ENDED.load(Ordering::Acquire)
}

#[cfg(test)]
pub(crate) fn boot_for_test(ended: bool) {
    BOOT_GRAPH_ENDED.store(ended, Ordering::Release);
}

/// The engine's own end of the boot graph runs unchanged (drain, free, global
/// cleared), then the fact is kept. No argument, no result. The graph's global
/// is non-zero only inside its one caller, so the update cannot learn the end
/// by reading it.
pub extern "system" fn boot_graph_end() {
    let original = ORIGINAL_GRAPH_END.load(Ordering::Acquire);
    if original == 0 {
        stop(SEAM, NOT_INSTALLED);
    }
    // SAFETY: the detour stored the displaced entry plus the rest of the
    // function: the engine's own end, same signature.
    let engine: extern "system" fn() = unsafe { std::mem::transmute(original) };
    engine();
    BOOT_GRAPH_ENDED.store(true, Ordering::Release);
}

/// Serves the menu (live levels, a waiting request), then runs the engine's
/// update unchanged. One argument (its result in `al` is ignored by both
/// callers).
pub extern "system" fn settings_update(manager: *mut u8) -> u64 {
    if hub::title_request_waiting() || hub::wants_title_levels() {
        serve(manager);
    }
    let original = ORIGINAL_UPDATE.load(Ordering::Acquire);
    if original == 0 {
        stop(SEAM, NOT_INSTALLED);
    }
    // SAFETY: the detour stored the displaced entry plus the rest of the
    // function: the engine's own update, same signature.
    let engine: extern "system" fn(*mut u8) -> u64 = unsafe { std::mem::transmute(original) };
    engine(manager)
}

/// The members' raw values in the wrapper `current` (the plan proved every
/// member inside it, decode); 0 for a setting this version has no member for.
fn levels_of(current: &[u8], layout: &Layout) -> [u32; KNOB_COUNT] {
    let mut levels = [0u32; KNOB_COUNT];
    for (level, knob) in levels.iter_mut().zip(KNOBS) {
        let Some(span) = knob.span() else { continue };
        *level = match current[layout.collection + span.start..layout.collection + span.end] {
            [byte] => u32::from(byte),
            [a, b, c, d] => u32::from_le_bytes([a, b, c, d]),
            _ => 0,
        };
    }
    levels
}

fn serve(manager: *mut u8) {
    count!(super::UPDATES_SERVED);
    let (Some(layout), false) = (LAYOUT.get(), manager.is_null()) else { return };
    // SAFETY: the live manager the title passed; its current wrapper is
    // `layout.wrapper_len` bytes at `layout.current` (row fields).
    let current = unsafe { std::slice::from_raw_parts(manager.add(layout.current), layout.wrapper_len) };
    if hub::wants_title_levels() {
        hub::publish_title_levels(levels_of(current, layout));
    }
    if !hub::title_request_waiting() {
        return;
    }
    let graph = BOOT_GRAPH_AT.load(Ordering::Relaxed);
    // SAFETY: the manager's two request bytes and the title's own global (row
    // `boot_graph_clear`, stored before the detour): an aligned 8-byte read.
    let (apply, deferred, graph_now) = unsafe {
        (
            manager.add(layout.apply_flag).read_volatile(),
            manager.add(layout.deferred_flag).read_volatile(),
            (graph as *const usize).read_volatile(),
        )
    };
    if let Err(held) = gate(apply, deferred, BOOT_GRAPH_ENDED.load(Ordering::Acquire), graph_now) {
        // The title is still booting, or applies a request of its own or an
        // earlier one of ours: the request waits for a later update, and
        // the menu says for what.
        count!(super::REQUESTS_HELD);
        hub::title_request_held(held.text());
        return;
    }
    // The title's own values, once, before the first request reaches it:
    // what a member given back to the title is asked at.
    if hub::wants_title_own() {
        hub::note_title_own(levels_of(current, layout));
    }
    let Some(request) = hub::take_title_request() else { return };
    count!(super::REQUESTS);
    let Some(mut copy) = request_copy(current, layout.collection, &request.stores) else {
        hub::title_request_answer(Err("title-settings-store-outside"));
        return;
    };
    let at = REQUEST_AT.load(Ordering::Acquire);
    if at == 0 {
        stop(SEAM, NOT_INSTALLED);
    }
    // SAFETY: the title's request (row `settings_request`), on the title's update
    // thread as its own menu calls it. The copy is the current wrapper byte for
    // byte with only the levels changed; the request copies it member by member
    // (its one string through the title's own assign) and never keeps the
    // pointer. The copy is dropped as plain bytes: nothing it shares with the
    // current wrapper is released.
    let request_fn: extern "system" fn(*mut u8, *const u8) -> u8 = unsafe { std::mem::transmute(at) };
    let changed = request_fn(manager, copy.as_mut_ptr().cast::<u8>()) != 0;
    if changed {
        count!(super::REQUESTS_CHANGED);
    }
    hub::title_request_answer(Ok(changed));
}
