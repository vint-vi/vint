//! Where a heap block was asked for: the asker's own code and the call of ours
//! it serves. `module: other calls` says who holds the bytes; this says why.
//! Every block of [`LARGE`] bytes and more has its place, and one in
//! [`SAMPLED`] of the smaller ones that no call of ours was marked for.

use std::collections::HashMap;
use std::ffi::c_void;

use enginehook_telemetry::doing;

use super::table::{Blocks, Found};
use super::{DOINGS, KNOWN, NO_IMAGE, OWN_THREADS, own_module};

pub(super) const LARGE: u64 = 64 << 10;
/// Of the smaller blocks one in this many stands for the others.
pub(super) const SAMPLED: u64 = 64;
/// Frames looked through for a call of ours: a driver's own are many.
const FRAMES: usize = 62;

/// By block: its owner, and [`trail`]'s two places.
static PLACES: Blocks<16> = Blocks::new();

/// Whether the block has its place kept. The same answer at its end.
fn kept(block: usize, found: Found) -> bool {
    let (module, what) = (found.owner as usize / DOINGS, found.owner as usize % DOINGS);
    // Our own heap has its sites, by the code that asks (`heap_sites`).
    if module == own_module() {
        return false;
    }
    let unmarked = what == doing::Doing::Other as usize || what == OWN_THREADS;
    found.value >= LARGE || unmarked && ((block as u64 >> 4).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32) % SAMPLED == 0
}

/// `place` in its module, and above it the nearest code of ours that led
/// there (0: none, a thread of the module's own), in one word.
pub(super) fn trail(module: usize, place: usize) -> u64 {
    let base = |module: usize| KNOWN[module].base.load(std::sync::atomic::Ordering::Acquire);
    let own = own_module();
    let mut frames = [std::ptr::null_mut::<c_void>(); FRAMES];
    // SAFETY: a writable array of the length passed.
    let n = unsafe {
        windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace(1, FRAMES as u32, frames.as_mut_ptr(), std::ptr::null_mut())
    };
    // The hook's own frames come first.
    let mut callers = frames[..n as usize].iter().map(|f| *f as usize).skip_while(|&f| super::holds(&KNOWN[own], f));
    let ours = callers.find(|&f| super::holds(&KNOWN[own], f)).map_or(0, |f| f - base(own));
    let place = if module == NO_IMAGE { 0 } else { place.saturating_sub(base(module)) };
    place as u64 & 0xFFFF_FFFF | (ours as u64) << 32
}

pub(super) fn book(block: usize, found: Found, place: usize) {
    if kept(block, found) {
        PLACES.add(block, found.owner, trail(found.owner as usize / DOINGS, place));
    }
}

pub(super) fn unbook(block: usize, found: Found) -> Option<Found> {
    if kept(block, found) { PLACES.take(block) } else { None }
}

/// Puts a block that moved back under its first place.
pub(super) fn moved(block: usize, found: Found, place: Option<Found>) {
    if let Some(place) = place.filter(|_| kept(block, found)) {
        PLACES.add(block, found.owner, place.value);
    }
}

/// `(owner, trail)`: blocks and bytes, the sampled ones for all they stand for.
pub(super) fn sums(size: impl Fn(usize) -> Option<Found>) -> HashMap<(u16, u64), (u64, u64)> {
    let mut sums = HashMap::<(u16, u64), (u64, u64)>::new();
    PLACES.each(|block, place| {
        let Some(found) = size(block).filter(|f| f.owner == place.owner) else { return };
        let stands_for = if found.value >= LARGE { 1 } else { SAMPLED };
        let sum = sums.entry((place.owner, place.value)).or_default();
        *sum = (sum.0 + stands_for, sum.1 + stands_for * found.value);
    });
    sums
}

pub(super) fn own_pages() -> Vec<usize> {
    PLACES.own_pages()
}

pub(super) fn bytes_and_missed() -> (u64, u64) {
    (PLACES.bytes(), PLACES.missed())
}
