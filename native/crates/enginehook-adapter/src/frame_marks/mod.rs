//! Seam `frame/marks`: the title's own notes of when a frame read its input and
//! when it goes to the screen, with its number, for the record of the presents
//! ([`enginehook_d3d12::present::record`]).

mod install;
#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::refusal::{Refusal, stop};
use enginehook_d3d12::present::record;

pub use install::{audit, install, install_table};

/// Seam of the title's frame marks.
pub const SEAM: &str = "frame/marks";

const NOT_INSTALLED: Refusal = Refusal::new("frame-marks-hook-without-install");

/// The simulation starts; the input is polled next.
const INPUT: u8 = 0;
/// `PresentX` is called next.
const PRESENT: u8 = 5;

/// The function's displaced entry, set by its detour.
static ORIGINAL: AtomicUsize = AtomicUsize::new(0);

/// In place of the title's note of a moment (`kind`) of frame `id`.
extern "system" fn frame_mark(id: u64, kind: u8, value: u64) -> u8 {
    let address = match ORIGINAL.load(Ordering::Acquire) {
        0 => stop(SEAM, NOT_INSTALLED),
        address => address,
    };
    // SAFETY: the function as the title wrote it: three arguments, one byte.
    let original: extern "system" fn(u64, u8, u64) -> u8 = unsafe { std::mem::transmute(address) };
    let answer = original(id, kind, value);
    match kind {
        INPUT => record::input(id),
        PRESENT => record::presenting(id),
        _ => {}
    }
    answer
}
