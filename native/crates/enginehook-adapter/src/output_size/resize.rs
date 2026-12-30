//! The output changes while the title runs: inside its frame reset, by its
//! own functions.
//!
//! [`resize`] runs the engine's display apply on the current settings, as the
//! reset does for a parked request. The display targets are the one object the
//! reset leaves at the old size: the engine makes them again only when the
//! UI-plane byte changes. [`display_targets`] stands at its one call and,
//! after a [`resize`], runs it twice: first with nothing to make, which frees
//! both plane sets, then as the title has it, which makes both.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};

use enginehook_contract::refusal::{Refusal, stop};

use super::{APPLY_UNRESOLVED, NO_SETTINGS, SEAM, settings_apply};

/// The title's functions and globals of the display targets, from the rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Targets {
    /// The current settings block.
    pub current_settings: usize,
    /// Frees and makes the display targets.
    pub remake: usize,
    /// The UI plane list's pointer.
    pub ui_list: usize,
    /// The UI-plane byte.
    pub ui_plane: usize,
    /// How many targets to make and how many live.
    pub to_make: usize,
    pub live: usize,
}

static TARGETS: OnceLock<Targets> = OnceLock::new();
/// The output changed in this reset and the display targets did not yet.
static STALE: AtomicBool = AtomicBool::new(false);

/// The display targets are not the shape the plan is for (module doc).
pub(super) const DISPLAY_TARGETS: Refusal = Refusal::new("output-size-display-targets");

pub(super) fn set_targets(targets: Targets) {
    let _ = TARGETS.set(targets);
}

fn targets() -> &'static Targets {
    TARGETS.get().unwrap_or_else(|| stop(SEAM, APPLY_UNRESOLVED))
}

/// Gives the title the output [`enginehook_contract::display::output`] holds
/// now. Only inside its frame reset, before its size callback reads the
/// settings ([`crate::upscaler`], the one caller).
pub(crate) fn resize() {
    // SAFETY: the target of the verified call row; no argument.
    let current: extern "system" fn() -> *mut u8 = unsafe { std::mem::transmute(targets().current_settings) };
    let settings = current();
    if settings.is_null() {
        stop(SEAM, NO_SETTINGS);
    }
    // Flag 0: what the reset passes for a parked request.
    settings_apply(settings, 0);
    STALE.store(true, Ordering::Release);
}

pub extern "system" fn display_targets() {
    let targets = targets();
    if !STALE.swap(false, Ordering::AcqRel) {
        // SAFETY: the call's own target, no argument.
        unsafe { remake(targets) };
        return;
    }
    // SAFETY: the title's globals, on the thread that owns them here: the
    // update thread waits for the reset, the submit thread is idle.
    let made = unsafe { make_again(targets, crate::upscaler::reset::settle) }.unwrap_or_else(|refusal| stop(SEAM, refusal));
    tracing::info!(targets = made, output = ?enginehook_contract::display::output(), "output-size: display targets made again");
}

/// # Safety
/// `targets.remake` is the title's function.
unsafe fn remake(targets: &Targets) {
    // SAFETY: this function's contract.
    let run: extern "system" fn() = unsafe { std::mem::transmute(targets.remake) };
    run();
}

/// Frees both plane sets, runs `between`, makes both again. Answers how many
/// of each.
///
/// # Safety
/// The addresses are the title's (or a test's), and nothing else reads or
/// writes them meanwhile.
pub(super) unsafe fn make_again(targets: &Targets, between: fn()) -> Result<u32, Refusal> {
    // SAFETY: by this function's contract; the list is an array of pointers
    // whose first entry says whether planes exist, as the title's own test.
    unsafe {
        let ui_exists = || {
            let list = (targets.ui_list as *const *const usize).read();
            !list.is_null() && list.read() != 0
        };
        let (ui_plane, to_make, live) = (targets.ui_plane as *mut u8, targets.to_make as *mut u32, targets.live as *const u32);
        let count = to_make.read();
        if ui_plane.read() != 1 || !ui_exists() || count == 0 {
            return Err(DISPLAY_TARGETS);
        }
        ui_plane.write(0);
        to_make.write(0);
        remake(targets);
        let gone = !ui_exists() && live.read() == 0;
        ui_plane.write(1);
        to_make.write(count);
        if !gone {
            return Err(DISPLAY_TARGETS);
        }
        between();
        remake(targets);
        if !ui_exists() || live.read() != count {
            return Err(DISPLAY_TARGETS);
        }
        Ok(count)
    }
}
