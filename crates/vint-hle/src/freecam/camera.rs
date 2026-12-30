// Adapted by VINT on 2026-12-30 from EngineHook 3.2.0 (GPL-3.0-or-later).
//! The title's camera frame, written where every camera passes.

use std::sync::{Mutex, PoisonError};

use super::route::View;

/// The side of a sector, metres: a place is a sector and a rest.
const SECTOR: f32 = 32.0;
/// The height of the picture, degrees.
const FIELD_OF_VIEW: f32 = 50.0;
/// The streaming follows this camera.
const FOCUS: u16 = 0x0001;
/// Nothing of the last picture is used again.
const CUT: u16 = 0x000C;
const SHALLOW: u16 = 0x0020;
/// Depth of field as the title's own constructor of the frame leaves it: none.
const SHARP: [f32; 16] = [
    1.5, 0.0, 1.0e8, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
];

/// `camFrame`, as far as it is written here.
#[repr(C)]
pub(super) struct Frame {
    pub right: [f32; 4],
    pub forward: [f32; 4],
    pub up: [f32; 4],
    pub position: [f32; 4],
    pub _more: [f32; 4],
    pub field_of_view: f32,
    pub _other: [f32; 3],
    pub depth_of_field: [f32; 16],
    pub _last: u32,
    pub flags: u16,
}

/// A place as the title keeps it: the rest in the sector, the height, and the
/// sector's two numbers, 16 bits each, cut towards zero.
pub(super) fn packed(place: [f32; 3]) -> [f32; 4] {
    let sector = |v: f32| (v / SECTOR) as i16;
    let (x, y) = (sector(place[0]), sector(place[1]));
    let sectors = u32::from(x as u16) | u32::from(y as u16) << 16;
    [
        place[0] - f32::from(x) * SECTOR,
        place[1] - f32::from(y) * SECTOR,
        place[2],
        f32::from_bits(sectors),
    ]
}

/// The view of the next picture. Its cut is taken once.
static VIEW: Mutex<Option<View>> = Mutex::new(None);

/// Sets what the next picture shows.
pub(super) fn show(view: View) {
    let mut held = VIEW.lock().unwrap_or_else(PoisonError::into_inner);
    let cut = view.cut || held.is_some_and(|before| before.cut);
    *held = Some(View { cut, ..view });
}

/// Puts the view, once there is one, into the title's frame.
pub(super) fn place(frame: &mut Frame) {
    if let Some(view) = VIEW.lock().unwrap_or_else(PoisonError::into_inner).as_mut() {
        write(frame, view);
        view.cut = false;
    }
}

pub(super) fn write(frame: &mut Frame, view: &View) {
    let [x, y, z] = view.forward;
    // Level: right is flat, up is what is left.
    let flat = x.hypot(y);
    let right = [y / flat, -x / flat, 0.0];
    let up = [-x * z / flat, -y * z / flat, flat];
    for i in 0..3 {
        frame.right[i] = right[i];
        frame.forward[i] = view.forward[i];
        frame.up[i] = up[i];
    }
    frame.position = packed(view.position);
    frame.field_of_view = FIELD_OF_VIEW;
    frame.depth_of_field = SHARP;
    frame.flags = frame.flags & !SHALLOW | FOCUS | if view.cut { CUT } else { 0 };
}
