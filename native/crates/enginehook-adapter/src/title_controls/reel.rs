//! How the title wants the reel of a fishing rod moved.
//!
//! The title's fishing task looks once a frame at how far the reel's stick has
//! turned since the last one: more than 1 degree and less than 90, at the
//! stick's edge both times, and 15.5 degrees are the full speed. It has a
//! setting for players who do not turn a stick, and its own function says
//! which way it wants.

use std::sync::atomic::{AtomicU32, Ordering};

use super::{ControlId, control_on};

/// 0 turn the stick, 1 hold a button, 2 tilt the stick.
pub(super) type Setting = extern "system" fn() -> u32;

/// [`asks`] while no rod is out.
pub const NO_ROD: u32 = 0;
/// What the title asks for: its setting, counted from 1.
pub const TURN: u32 = 1;
pub const HOLD: u32 = 2;
pub const TILT: u32 = 3;

static NAMES: [AtomicU32; 2] = [const { AtomicU32::new(0) }; 2];
static ASKS: AtomicU32 = AtomicU32::new(NO_ROD);

/// The controls of the reel's stick, by the hash of their name.
pub fn reel_with(names: [u32; 2]) {
    for (to, name) in NAMES.iter().zip(names) {
        to.store(name, Ordering::Release);
    }
}

/// What the reel asked for in the last frame, [`NO_ROD`] while its stick's
/// control is off.
pub fn asks() -> u32 {
    ASKS.load(Ordering::Acquire)
}

/// # Safety
/// As [`super::on::read`]; `setting` is the title's function.
pub(super) unsafe fn read(manager: usize, id: impl Fn(u32) -> ControlId, setting: impl Fn() -> u32) {
    let rod = NAMES.iter().all(|name| {
        let name = name.load(Ordering::Acquire);
        // SAFETY: the caller's.
        name != 0 && unsafe { control_on(manager, id(name)) }
    });
    let asks = match rod.then(&setting) {
        None => NO_ROD,
        Some(1) => HOLD,
        Some(2) => TILT,
        // The title takes any other number for 0 as well.
        Some(_) => TURN,
    };
    if ASKS.swap(asks, Ordering::AcqRel) != asks {
        let what = ["no rod is out", "turn the stick", "hold a button", "tilt the stick"][asks as usize];
        tracing::info!("title-controls: the reel of a fishing rod: {what}");
    }
}

#[cfg(test)]
mod tests {
    use super::super::{CONTROL_COUNT, CONTROL_FLAGS, CONTROL_SIZE, CONTROLS};
    use super::*;

    #[test]
    fn the_setting_is_asked_for_only_with_a_rod_out() {
        let mut controls = vec![0_usize; 3 * CONTROL_SIZE / 8];
        let state = |i: usize| (i * CONTROL_SIZE + CONTROL_FLAGS) / 8;
        let mut manager = vec![0_u32; 0x60 / 4];
        manager[CONTROL_COUNT / 4] = 3;
        let manager = manager.as_mut_ptr() as usize;
        let list = controls.as_mut_ptr();
        let id = |name: u32| ControlId { index: name as u16, generation: 1, zero: 0 };
        let frame = |on: [usize; 2], setting: Option<u32>| {
            // SAFETY: `manager` and `controls` have the engine's shape.
            unsafe {
                list.add(state(1)).write(on[0]);
                list.add(state(2)).write(on[1]);
                ((manager + CONTROLS) as *mut usize).write_unaligned(list as usize);
                read(manager, id, || setting.expect("asked without a rod"));
            }
            asks()
        };
        assert_eq!(frame([2, 2], None), NO_ROD, "no names yet");
        reel_with([1, 2]);
        assert_eq!(frame([0, 0], None), NO_ROD);
        assert_eq!(frame([2, 0], None), NO_ROD);
        assert_eq!([0, 1, 2, 9].map(|setting| frame([2, 2], Some(setting))), [TURN, HOLD, TILT, TURN]);
        assert_eq!(frame([0, 2], None), NO_ROD);
    }
}
