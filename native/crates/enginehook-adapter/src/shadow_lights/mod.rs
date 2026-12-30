//! Measuring build only: why the title draws each local-light shadow map
//! (draw list 21).
//!
//! The hooks sit on the title's decision for one light (two calls) and on its
//! two draws. They run the title's function with its arguments and write
//! nothing it reads.

mod install;
#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use enginehook_d3d12::measure::shadow_lights::{self, Class, Part, Seen};

pub use install::{audit, install, install_table};

/// Seam of the local-light shadow counts.
pub const SEAM: &str = "measure/shadow-lights";

/// The list's phase object: the light's cache entry (-1: none), its shadow
/// record, the entry's state and the change flags.
const CACHE_ENTRY: usize = 0x14E0;
const RECORD: usize = 0x14F0;
const STATE: usize = 0x1610;
const CHANGED: usize = 0x1611;
/// State of an entry whose cached map must be drawn again.
const STATE_REDRAW: u8 = 3;
/// Change flag: another set of static casters.
const CHANGED_CASTERS: u8 = 1;
/// The record's type and radius, and its axes and position.
const RECORD_TYPE: usize = 0;
const RECORD_RADIUS: usize = 0xC;
const RECORD_AXES: usize = 0x10;

/// The fields that make a light the same one: type, radius bits, axes and
/// position bits.
type Record = [u32; 18];

/// The engine functions (absolute), set by `install`.
static LIGHT: AtomicUsize = AtomicUsize::new(0);
static DRAW: AtomicUsize = AtomicUsize::new(0);

/// What the title decided for the light of a phase object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Decision {
    cached: bool,
    redraw: bool,
    casters: bool,
    record: Record,
}

/// Reads a field of the title's memory.
///
/// # Safety
/// `base + offset` is a live, aligned `T`.
unsafe fn field<T: Copy>(base: usize, offset: usize) -> T {
    // SAFETY: by contract.
    unsafe { ((base + offset) as *const T).read_volatile() }
}

/// # Safety
/// `phase` is a live phase object of draw list 21.
unsafe fn decision(phase: usize) -> Decision {
    // SAFETY: by contract; every field lies inside the object.
    unsafe {
        Decision {
            cached: field::<i32>(phase, CACHE_ENTRY) != -1,
            redraw: field::<u8>(phase, STATE) == STATE_REDRAW,
            casters: field::<u8>(phase, CHANGED) & CHANGED_CASTERS != 0,
            record: std::array::from_fn(|i| match i {
                0 => field(phase, RECORD + RECORD_TYPE),
                1 => field(phase, RECORD + RECORD_RADIUS),
                _ => field(phase, RECORD + RECORD_AXES + 4 * (i - 2)),
            }),
        }
    }
}

/// The class of a light before any static redraw.
fn class(d: &Decision, still: bool) -> Class {
    match (d.cached, still) {
        (true, _) => Class::Reused,
        (false, false) => Class::Uncached,
        (false, true) => Class::UncachedStill,
    }
}

/// Why the static casters are drawn into the cached map: the title's own
/// order.
fn redraw_class(d: &Decision, still: bool) -> Class {
    match (d.redraw, d.casters) {
        (true, _) if still => Class::LightStill,
        (true, _) => Class::LightChanged,
        (false, true) => Class::Casters,
        (false, false) => Class::Sway,
    }
}

/// The part a draw of the frame's map is; `statics` is the title's flag.
fn frame_part(second: bool, statics: bool) -> Part {
    match (second, statics) {
        (true, _) => Part::Second,
        (false, true) => Part::All,
        (false, false) => Part::Dynamic,
    }
}

thread_local! {
    /// The light this thread draws: the reason of a redraw, the second pass.
    static NOW: std::cell::Cell<(Class, bool)> = const { std::cell::Cell::new((Class::Reused, false)) };
}

/// Whether the light's record was drawn in the frames just before.
fn still(record: Record) -> bool {
    static SEEN: OnceLock<Mutex<Seen<Record>>> = OnceLock::new();
    let frame = enginehook_d3d12::measure::mesh_groups::now();
    SEEN.get_or_init(|| Mutex::new(Seen::new())).lock().unwrap_or_else(PoisonError::into_inner).still(record, frame)
}

type Light = extern "system" fn(usize, usize) -> u64;

/// The hook at the two calls that decide and draw one light; `dl` is the
/// second pass.
extern "system" fn light(phase: usize, pass: usize) -> u64 {
    // SAFETY: `install` stored the verified call's target before it patched
    // the calls; the function reads `rcx` and `dl` only.
    let run = unsafe { std::mem::transmute::<usize, Light>(LIGHT.load(Ordering::Acquire)) };
    let second = pass & 0xFF != 0;
    // SAFETY: the phase object of the list being built.
    let d = unsafe { decision(phase) };
    let still = !second && still(d.record);
    NOW.set((redraw_class(&d, still), second));
    shadow_lights::light(class(&d, still), second, || run(phase, pass))
}

/// The thirteen arguments of an engine function, passed on whole.
type Draw = extern "system" fn(u64, u64, u64, u64, u64, u64, u64, u64, u64, u64, u64, u64, u64) -> u64;

fn draw_target() -> Draw {
    // SAFETY: as in `light`; the function takes four registers and nine stack
    // slots, decoded from both verified calls.
    unsafe { std::mem::transmute::<usize, Draw>(DRAW.load(Ordering::Acquire)) }
}

/// The hook at the draw of the static casters into the cached map.
#[allow(clippy::too_many_arguments)]
extern "system" fn draw_static(
    a1: u64, a2: u64, a3: u64, a4: u64, a5: u64, a6: u64, a7: u64, a8: u64, a9: u64, a10: u64, a11: u64, a12: u64, a13: u64,
) -> u64 {
    let run = draw_target();
    shadow_lights::part(Part::Static, Some(NOW.get().0), || run(a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11, a12, a13))
}

/// The hook at the draw of the frame's map; `r9b` includes static casters.
#[allow(clippy::too_many_arguments)]
extern "system" fn draw_frame(
    a1: u64, a2: u64, a3: u64, a4: u64, a5: u64, a6: u64, a7: u64, a8: u64, a9: u64, a10: u64, a11: u64, a12: u64, a13: u64,
) -> u64 {
    let run = draw_target();
    let part = frame_part(NOW.get().1, a4 & 0xFF != 0);
    shadow_lights::part(part, None, || run(a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11, a12, a13))
}
