//! Seam `frame/start`: the start of a title frame, before its input is read.
//! The frame cap holds a game frame here, AMD Anti-Lag 2 delays it here, and
//! what the title's scripts are told of the cap is answered here.

mod install;
#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::refusal::{Refusal, stop};
use enginehook_d3d12::present::pacer;

pub use install::{audit, install, install_table};

/// Seam of the start of a title frame.
pub const SEAM: &str = "frame/start";

const NOT_INSTALLED: Refusal = Refusal::new("frame-start-hook-without-install");
const HOLD_FAILED: Refusal = Refusal::new("frame-start-hold");

/// The state whose update is the in-game tick.
const IN_GAME: i32 = 3;
/// The call that runs a state's update.
const UPDATE: i32 = 1;

/// The handler's displaced entry, set by its detour.
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// In place of the title's top state handler: at the update of the game's
/// state, the hold of the frame that starts now.
extern "system" fn title_state(machine: usize, state: i32, event: usize, kind: i32) -> usize {
    if kind == UPDATE {
        let in_game = state == IN_GAME;
        pacer::set_in_game(in_game);
        if in_game && let Err(name) = pacer::frame_start() {
            tracing::error!(reason = name, "frame-start: the frame cap could not hold a frame");
            stop(SEAM, HOLD_FAILED);
        }
    }
    let address = match ORIGINAL.load(Ordering::Acquire) {
        0 => stop(SEAM, NOT_INSTALLED),
        address => address,
    };
    // SAFETY: the function as the title wrote it: four arguments, one result.
    let original: extern "system" fn(usize, i32, usize, i32) -> usize = unsafe { std::mem::transmute(address) };
    original(machine, state, event, kind)
}

/// In place of the title's "frames per second of the cap": the user's cap now.
extern "system" fn cap_reader() -> usize {
    whole_fps(pacer::cap_period_ns()) as usize
}

/// The rate the title is told: the cap rounded up, its own ceiling without one.
pub fn whole_fps(period_ns: Option<i64>) -> u32 {
    use crate::pacing::CEILING;
    match period_ns {
        // A whole cap's own period is cut to a nanosecond: 1e12 over it is a
        // hair above the number, never the next one.
        Some(ns) if ns > 0 => ((1_000_000_000_000 / ns + 990) / 1000).min(i64::from(CEILING)) as u32,
        _ => CEILING,
    }
}
