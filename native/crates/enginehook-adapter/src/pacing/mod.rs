//! Seam `policy/frame-cap`: the title's own frame limiter and time step run at
//! the title's ceiling, 1000, for good; the user's cap is held at the start of
//! each frame (`frame/start`).
//!
//! One engine field, settings `+0x210`, drives both the limiter interval (two
//! writers) and the time step's floor, one over the rate (one reader). The three
//! loads of it are rewritten in place to `mov r32, 1000`, and the "is it set?"
//! guard in front of the rate load is removed. A frame's time step is then the
//! time the frame took.

mod install;
#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicBool, Ordering};

pub use install::{audit, install, install_table};

/// Seam of the three cap loads and the guard.
pub const SEAM: &str = "policy/frame-cap";

enginehook_telemetry::counters! {
    pub SITES_APPLIED = "pacing/sites-applied";
    pub TIMER_RAISED = "pacing/timer-resolution-raised";
}

/// The highest rate the title's limiter paces at: it takes
/// `interval = 1e6 / min(cap, 1000)` (`cmp eax,3E8h; cmovb`) and treats a cap
/// of 0 as 1000 too, so this is 1 ms a frame and not an off switch.
pub const CEILING: u32 = 1000;

static TIMER_RAISED_FLAG: AtomicBool = AtomicBool::new(false);

/// Raises the system timer resolution to 1 ms, once, so the limiter's
/// `Sleep(2)` lasts about 2 ms instead of the default 15.6 ms.
#[cfg(windows)]
pub fn raise_timer_resolution() {
    use windows_sys::Win32::Media::timeBeginPeriod;
    if !TIMER_RAISED_FLAG.swap(true, Ordering::AcqRel) {
        // SAFETY: plain Win32 call; paired with `restore_timer_resolution`.
        unsafe { timeBeginPeriod(1) };
        enginehook_telemetry::count!(TIMER_RAISED);
    }
}

/// Undoes [`raise_timer_resolution`] at teardown.
#[cfg(windows)]
pub fn restore_timer_resolution() {
    use windows_sys::Win32::Media::timeEndPeriod;
    if TIMER_RAISED_FLAG.swap(false, Ordering::AcqRel) {
        // SAFETY: matches the `timeBeginPeriod(1)` made by this module.
        unsafe { timeEndPeriod(1) };
    }
}
