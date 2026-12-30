//! The check: ours beside the title's. At each of the driver's two calls the
//! tile is copied, the title's rasteriser does the tile and ours the copy
//! (in turn first and second, so neither always finds the records warm),
//! and the two results are compared sample by sample.

use std::mem::MaybeUninit;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};

use enginehook_telemetry::{count, counters, stamp};

use super::direct::{Raster, TITLE_LARGE, TITLE_SMALL, draw, title};
use super::{Record, TILE};

counters! {
    // Calls of the small rasteriser; units: triangles.
    pub SMALL = "occlusion-raster/small";
    // Units: ticks inside the title's small rasteriser, and inside ours.
    pub SMALL_TITLE = "occlusion-raster/small-title-ticks";
    pub SMALL_OURS = "occlusion-raster/small-ours-ticks";
    // Calls after which the two tiles differ; units: differing samples.
    pub SMALL_DIFFERENT = "occlusion-raster/small-different";
    // The same where both samples are NaN and only its sign or payload differs.
    pub SMALL_NAN = "occlusion-raster/small-nan-bits";
    pub LARGE = "occlusion-raster/large";
    pub LARGE_TITLE = "occlusion-raster/large-title-ticks";
    pub LARGE_OURS = "occlusion-raster/large-ours-ticks";
    pub LARGE_DIFFERENT = "occlusion-raster/large-different";
    pub LARGE_NAN = "occlusion-raster/large-nan-bits";
}

/// Whose turn it is to run first.
static TURN: AtomicU32 = AtomicU32::new(0);

/// A tile of our own, aligned as a register.
#[repr(C, align(64))]
struct Tile([f32; TILE]);

/// Differing samples of two tiles: (other than NaN bits, NaN bits only).
pub(super) fn difference(title: &[f32; TILE], ours: &[f32; TILE]) -> (u64, u64) {
    let (mut different, mut nan) = (0, 0);
    for (a, b) in title.iter().zip(ours) {
        if a.to_bits() != b.to_bits() {
            if a.is_nan() && b.is_nan() { nan += 1 } else { different += 1 }
        }
    }
    (different, nan)
}

/// Runs both on the same input and returns the title's answer, the ticks of
/// each and the difference.
///
/// # Safety
/// The arguments are those of a call of the title's rasteriser `title`, and
/// the processor has what our form needs.
unsafe fn both<const HALF: bool>(large: bool, title: Raster, list: *const u16, count: u32, records: *const Record, tile: *mut f32, origin: *const [f32; 4]) -> (usize, u64, u64, (u64, u64)) {
    let mut copy = MaybeUninit::<Tile>::uninit();
    // SAFETY: the tile is `TILE` samples; the copy is as large.
    let copy = unsafe {
        std::ptr::copy_nonoverlapping(tile, copy.as_mut_ptr().cast::<f32>(), TILE);
        copy.assume_init_mut()
    };
    // SAFETY: the title's origin, two numbers and two more.
    let from = unsafe { [(*origin)[0], (*origin)[1]] };
    let ours = |copy: &mut Tile| {
        let at = stamp();
        // SAFETY: by contract.
        unsafe { draw::<HALF>(large, list, count, records, copy.0.as_mut_ptr(), from) };
        stamp().saturating_sub(at)
    };
    let theirs = || {
        let at = stamp();
        let answer = title(list, count, records, tile, origin);
        (stamp().saturating_sub(at), answer)
    };
    let (ours_ticks, (title_ticks, answer)) = if TURN.fetch_add(1, Relaxed) & 1 == 0 {
        let theirs = theirs();
        (ours(copy), theirs)
    } else {
        let ours = ours(copy);
        (ours, theirs())
    };
    // SAFETY: the tile again, after the title wrote it.
    let different = difference(unsafe { &*tile.cast::<[f32; TILE]>() }, &copy.0);
    (answer, title_ticks, ours_ticks, different)
}

/// In place of the driver's call of the small rasteriser.
pub(super) extern "system" fn small<const HALF: bool>(list: *const u16, count: u32, records: *const Record, tile: *mut f32, origin: *const [f32; 4]) -> usize {
    // SAFETY: the driver's own arguments; the form was installed for this processor.
    let (answer, title_ticks, ours_ticks, (different, nan)) = unsafe { both::<HALF>(false, title(&TITLE_SMALL), list, count, records, tile, origin) };
    count!(SMALL, count);
    count!(SMALL_TITLE, title_ticks);
    count!(SMALL_OURS, ours_ticks);
    if different != 0 {
        count!(SMALL_DIFFERENT, different);
    }
    if nan != 0 {
        count!(SMALL_NAN, nan);
    }
    answer
}

/// In place of the driver's call of the large rasteriser.
pub(super) extern "system" fn large<const HALF: bool>(list: *const u16, count: u32, records: *const Record, tile: *mut f32, origin: *const [f32; 4]) -> usize {
    // SAFETY: as `small`.
    let (answer, title_ticks, ours_ticks, (different, nan)) = unsafe { both::<HALF>(true, title(&TITLE_LARGE), list, count, records, tile, origin) };
    count!(LARGE, count);
    count!(LARGE_TITLE, title_ticks);
    count!(LARGE_OURS, ours_ticks);
    if different != 0 {
        count!(LARGE_DIFFERENT, different);
    }
    if nan != 0 {
        count!(LARGE_NAN, nan);
    }
    answer
}
