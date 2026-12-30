use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::refusal::stop;
use enginehook_settings::hub;
use enginehook_settings::knobs::Store;
use enginehook_telemetry::count;

use super::decode::{Layout, values, write, write_start};
use super::{NO_LANGUAGE, NO_WRAPPER, NOT_INSTALLED, SEAM};

/// The engine's own apply (the displaced entry), set by the detour.
pub static ORIGINAL_APPLY: AtomicUsize = AtomicUsize::new(0);
/// The members' layout.
pub static LAYOUT: OnceLock<Layout> = OnceLock::new();
/// The members the title reads once at its init, at their wrapper offsets: the
/// settings of the install, so every apply of a run writes the same.
pub static START: OnceLock<Vec<Store>> = OnceLock::new();
/// A wrapper's size.
pub static WRAPPER_LEN: AtomicUsize = AtomicUsize::new(0);

/// Puts the settings' language, subtitles and start members into the wrapper the title is
/// about to make current, then runs the title's apply unchanged (callers ignore the result or
/// pass it on, kept as `rax`).
pub extern "system" fn settings_apply(manager: *mut u8, wrapper: *mut u8, flag: u64) -> u64 {
    count!(super::APPLIES);
    let (Some(layout), Some(start)) = (LAYOUT.get(), START.get()) else { stop(SEAM, NOT_INSTALLED) };
    if wrapper.is_null() {
        stop(SEAM, NO_WRAPPER);
    }
    let Some(values) = values(layout, hub::resolved_language(), hub::subtitles()) else { stop(SEAM, NO_LANGUAGE) };
    // SAFETY: the wrapper the title hands its own apply (its queued or deferred
    // copy in the manager, or a copy on its stack), writable and `WRAPPER_LEN`
    // bytes (row field: wrapper size 0x6F8); the plan and the install proved
    // every member inside it. The title is the only other user and it is in this
    // call.
    let bytes = unsafe { std::slice::from_raw_parts_mut(wrapper, WRAPPER_LEN.load(Ordering::Relaxed)) };
    if !write(bytes, layout, values) || !write_start(bytes, start) {
        stop(SEAM, NOT_INSTALLED);
    }
    let original = ORIGINAL_APPLY.load(Ordering::Acquire);
    if original == 0 {
        stop(SEAM, NOT_INSTALLED);
    }
    // SAFETY: the detour stored the displaced entry plus the rest of the
    // function: the engine's own apply, same signature.
    let engine: extern "system" fn(*mut u8, *mut u8, u64) -> u64 = unsafe { std::mem::transmute(original) };
    engine(manager, wrapper, flag)
}
