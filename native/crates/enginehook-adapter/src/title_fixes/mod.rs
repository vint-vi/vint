//! Seam `policy/title-fixes`: faults of the title itself that other projects
//! corrected, each with its own key in the settings file
//! (`enginehook_settings::fixes`). A fix that is off installs nothing: no
//! hook, no patch, no check in a frame. Sources and credits:
//! `NOTICE`.
//!
//! - mixer lock, fast turns, full pool, slow frames, event pool, probe grid,
//!   underwater glass, shadow effect: a few bytes of one place each;
//! - probe queues: one step of a loop, written again in place;
//! - hair sun shadow: one test, written again in place;
//! - rain fog: [`fog`]; vehicle buffers: [`buffers`]; early start:
//!   [`frame_pool`]; menu idle: [`file_type`]; reflections reset:
//!   [`reflections`]; draw search: [`draw_search`]; exposure wait:
//!   [`exposure`];
//! - detail points: [`detail`];
//! - record sets: [`record_sets`];
//! - broken halves: [`broken_halves`];
//! - missing part: [`missing_part`];
//! - reset pass: [`reset_pass`];
//! - script end: [`script_end`];
//! - late unsubscribe: [`unsubscribe`];
//! - save wait: [`save_wait`];
//! - empty request: [`empty_request`];
//! - no model key: [`model_key`];
//! - full reflections: [`full_reflections`];
//! - road detail: [`road_detail`];
//! - weather and dry rain share one detour of the weather update, once a
//!   frame on the title's own update thread: [`weather`] looks before the
//!   title's update, [`rain`] after it.

mod broken_halves;
mod buffers;
mod detail;
mod draw_search;
mod empty_request;
mod exposure;
mod file_type;
mod fog;
mod frame_pool;
mod full_reflections;
mod install;
mod missing_part;
mod model_key;
mod rain;
mod record_sets;
mod reflections;
mod reset_pass;
mod road_detail;
mod save_wait;
mod script_end;
#[cfg(test)]
mod tests;
mod unsubscribe;
mod weather;
mod weather_tables;

use std::sync::Once;
use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::refusal::{Refusal, stop};
use enginehook_settings::fixes::Fix;

// VINT, 2026-12-30. Share the post-update rain path with Seasonal.
pub use install::{audit, install, install_table, with_weather};

/// Seam of the title fixes.
pub const SEAM: &str = "policy/title-fixes";

const NOT_INSTALLED: Refusal = Refusal::new("title-fixes-hook-without-install");

/// The title's own function behind a detour.
fn own(slot: &AtomicUsize) -> usize {
    match slot.load(Ordering::Acquire) {
        0 => stop(SEAM, NOT_INSTALLED),
        address => address,
    }
}

/// The weather update's displaced entry, set by its detour.
static WEATHER_UPDATE: AtomicUsize = AtomicUsize::new(0);

/// In place of the title's weather update `void()`.
extern "system" fn weather_update() {
    weather::before_update();
    // SAFETY: the update as the title wrote it, no argument and no result.
    let update: extern "system" fn() = unsafe { std::mem::transmute::<usize, extern "system" fn()>(own(&WEATHER_UPDATE)) };
    update();
    rain::after_update();
}

/// Says once that a fault was met and `fix` stood in for it.
fn acted(first: &Once, fix: Fix) {
    first.call_once(|| tracing::info!(fix = fix.key(), "title-fixes: a fault of the title was met"));
}

/// One value of the title's memory.
///
/// # Safety
/// `at` is mapped, readable and aligned for `T`, which any bytes make.
unsafe fn read<T: Copy>(at: usize) -> T {
    // SAFETY: by this function's contract.
    unsafe { (at as *const T).read_volatile() }
}

/// Whether a mission runs, or a mission or cutscene has a preset that owns
/// the sky (the preset manager's active count, u32 at +4).
///
/// # Safety
/// The two globals of the verified image, on the title's update thread.
unsafe fn scripted(on_mission: usize, preset_manager: usize) -> bool {
    // SAFETY: by this function's contract; the manager lives for the run.
    unsafe {
        let manager: usize = read(preset_manager);
        read::<u8>(on_mission) != 0 || (manager != 0 && read::<u32>(manager + 4) != 0)
    }
}
