//! Which frames come late: one rule for the player's log and for the
//! measuring build's hitch report.
//!
//! A frame is late when it took over 1.5 times the usual, the median of the
//! [`BEFORE`] frames before it. At a frame cap or with V-sync that is half way
//! between one refresh and two, so one missed refresh counts at 60 as at 120
//! and the clock's jitter does not. Without a cap the usual follows the scene.

/// Frames before one that say what is usual.
pub const BEFORE: usize = 60;
/// With fewer than this nothing is usual yet.
const FEWEST: usize = 10;

/// The usual frame: the middle of `walls`, which this sorts (0: too few).
pub fn usual(walls: &mut [u64]) -> u64 {
    walls.sort_unstable();
    if walls.len() < FEWEST { 0 } else { walls[walls.len() / 2] }
}

/// Whether a frame of `wall` is late against `usual`, in the same unit (0: not
/// known, and nothing is late).
pub fn is_late(wall: u64, usual: u64) -> bool {
    usual != 0 && wall.saturating_mul(2) > usual.saturating_mul(3)
}

#[cfg(test)]
#[path = "late_tests.rs"]
mod tests;
