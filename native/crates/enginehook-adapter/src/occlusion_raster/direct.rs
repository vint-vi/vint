//! Ours in the title's place: the driver's two calls reach the form chosen
//! at install, `HALF` the one of 256 bits.

use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use super::{Record, half, wide};

/// A rasteriser of the title: list, count, records, tile, origin.
pub(super) type Raster = extern "system" fn(*const u16, u32, *const Record, *mut f32, *const [f32; 4]) -> usize;

/// The title's two rasterisers, set by `install` before a call is redirected.
pub(super) static TITLE_SMALL: AtomicUsize = AtomicUsize::new(0);
pub(super) static TITLE_LARGE: AtomicUsize = AtomicUsize::new(0);

/// The title's rasteriser behind `at`.
pub(super) fn title(at: &AtomicUsize) -> Raster {
    // SAFETY: a function of the title with this signature, set before the call was redirected.
    unsafe { std::mem::transmute::<usize, Raster>(at.load(Relaxed)) }
}

/// The trial's switch: ours, or the title's own for a comparison in flight.
/// Without the measuring build it is always ours.
#[inline(always)]
fn ours_now() -> bool {
    enginehook_telemetry::ab_on!("occlusion-ours", true)
}

/// A list of triangles into a tile, in one of our two forms. The large
/// rasteriser does nothing for a count below 1, as the title's.
///
/// # Safety
/// The arguments are those of a call of the title's rasteriser; the
/// processor has what the form needs (`install` chose it).
#[inline(always)]
pub(super) unsafe fn draw<const HALF: bool>(large: bool, list: *const u16, count: u32, records: *const Record, tile: *mut f32, origin: [f32; 2]) {
    let triangles = if large { usize::try_from(count as i32).unwrap_or(0) } else { count as usize };
    // SAFETY: by contract.
    unsafe {
        match (HALF, large) {
            (false, false) => wide::small(list, triangles, records, tile, origin),
            (false, true) => wide::large(list, triangles, records, tile, origin),
            (true, false) => half::small(list, triangles, records, tile, origin),
            (true, true) => half::large(list, triangles, records, tile, origin),
        }
    }
}

/// In place of the driver's call of the small rasteriser. The answer is the
/// title's (its count, which the driver does not read).
pub(super) extern "system" fn small<const HALF: bool>(list: *const u16, count: u32, records: *const Record, tile: *mut f32, origin: *const [f32; 4]) -> usize {
    if !ours_now() {
        return title(&TITLE_SMALL)(list, count, records, tile, origin);
    }
    // SAFETY: the driver's own arguments, at least one triangle; the form
    // was installed for this processor.
    unsafe { draw::<HALF>(false, list, count, records, tile, [(*origin)[0], (*origin)[1]]) };
    count as usize
}

/// In place of the driver's call of the large rasteriser. The driver reads
/// no answer.
pub(super) extern "system" fn large<const HALF: bool>(list: *const u16, count: u32, records: *const Record, tile: *mut f32, origin: *const [f32; 4]) -> usize {
    if !ours_now() {
        return title(&TITLE_LARGE)(list, count, records, tile, origin);
    }
    // SAFETY: as `small`.
    unsafe { draw::<HALF>(true, list, count, records, tile, [(*origin)[0], (*origin)[1]]) };
    0
}
