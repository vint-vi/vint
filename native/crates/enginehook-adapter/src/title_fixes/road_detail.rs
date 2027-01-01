// VINT, 2027-01-01. Ported from VINT's earlier renderer.
//! Road detail: large surfaces ahead keep their texture detail at driving
//! speed (`fix_road_detail`).
//!
//! The title picks a texture's level by distance. In a land vehicle at 28 m/s
//! (about 100 km/h) or more a second rule then lowers every level that would
//! rise: what is large and ahead stops one short of the finest, what is large
//! while the camera is turned off the travel two short, and what is small or
//! comes without a size gets the coarsest. The road under a fast car stays
//! coarse until the car slows.
//!
//! Ours stands in for the whole rule and differs in one case: large and ahead
//! gets the level its distance asked for. The title's distances, memory
//! budget and limit of upgrades still apply to it.

use std::sync::Once;
use std::sync::atomic::AtomicUsize;

use enginehook_settings::fixes::Fix;

use super::{acted, own, read};

/// The title's motion state.
pub(super) static MOTION: AtomicUsize = AtomicUsize::new(0);

/// In the motion state: the player's speed in m/s (f32).
const SPEED: usize = 0x10;
/// 1 in a land vehicle (u8).
pub(super) const DRIVING: usize = 0x1D;
/// Not 0 while the camera is turned off the travel (u8).
const TURNED: usize = 0x20;
/// The speed from which the rule applies (f32).
const THRESHOLD: usize = 0x30;
/// In a request's record: the size of what it is for (f32).
const SIZE: usize = 0xC8;
/// The size from which the rule takes a thing as large.
const LARGE: f32 = 7.0;

/// In place of the title's `u32 level(u8 new, u8 current, record)`, whose
/// callers read all of `eax`.
pub(super) extern "system" fn level(new: u8, current: u8, record: usize) -> u32 {
    if new <= current {
        return u32::from(new);
    }
    // SAFETY: the verified image's own state, and the record the title passes
    // or none, both read as the function this stands in for reads them.
    unsafe { rising(own(&MOTION), new, record) }
}

/// The level of a request that would rise to `new`.
///
/// # Safety
/// `motion` is a readable motion state, `record` 0 or a readable record.
pub(super) unsafe fn rising(motion: usize, new: u8, record: usize) -> u32 {
    // SAFETY: by this function's contract; the title keeps both aligned.
    let (driving, fast, turned, size) = unsafe {
        (
            read::<u8>(motion + DRIVING) == 1,
            // As the title compares: a speed that is no number is not fast.
            read::<f32>(motion + SPEED) >= read::<f32>(motion + THRESHOLD),
            read::<u8>(motion + TURNED) != 0,
            (record != 0).then(|| std::ptr::read_unaligned((record + SIZE) as *const f32)),
        )
    };
    if !driving || !fast {
        return u32::from(new);
    }
    // As the title compares: a size that is no number is small.
    if !size.is_some_and(|size| size >= LARGE) {
        return 0;
    }
    if turned {
        return 1;
    }
    if new > 2 {
        static FIRST: Once = Once::new();
        acted(&FIRST, Fix::RoadDetail);
    }
    u32::from(new)
}
