//! What a few controls of the title are doing now. It turns a control on and
//! off by what the player is doing, so a control that is on tells it: the
//! phone's own zoom is on while the phone is in the hand, both triggers of a
//! minigame while the player lifts weights. Read each frame at
//! the same hook, under the control manager's lock.

use std::sync::atomic::{AtomicU32, Ordering};

use super::{ControlId, control_on, stick_axis};

/// Most controls [`asked`] tells about.
pub const MOST_ASKED: usize = 32;

/// A control the title does not read now, or does not have.
const OFF: u32 = 0;
/// One that is on, and no stick moves it.
const ON: u32 = 1;

static NAMES: [AtomicU32; MOST_ASKED] = [const { AtomicU32::new(0) }; MOST_ASKED];
static ASKED: [AtomicU32; MOST_ASKED] = [const { AtomicU32::new(OFF) }; MOST_ASKED];

/// Asks about these controls, by the hash of their name.
pub fn ask(names: &[u32]) {
    assert!(names.len() <= MOST_ASKED, "{} controls asked about", names.len());
    for (i, to) in NAMES.iter().enumerate() {
        to.store(names.get(i).copied().unwrap_or(0), Ordering::Release);
    }
}

/// Each of them in the last frame: 0 off, else on; the title's code
/// (`0x3010..=0x3013`) of the stick axis that moves it, if one does.
pub fn asked() -> [u32; MOST_ASKED] {
    std::array::from_fn(|i| ASKED[i].load(Ordering::Acquire))
}

/// # Safety
/// `manager` is the title's control manager (or a copy of its shape), under
/// its lock; `id` is the engine's lookup of a name.
pub(super) unsafe fn read(manager: usize, id: impl Fn(u32) -> ControlId) {
    for (name, asked) in NAMES.iter().zip(&ASKED) {
        let name = name.load(Ordering::Acquire);
        // The first free place.
        if name == 0 {
            break;
        }
        let id = id(name);
        // SAFETY: the caller's.
        let now = unsafe { if control_on(manager, id) { stick_axis(manager, id).unwrap_or(ON) } else { OFF } };
        let before = asked.swap(now, Ordering::AcqRel);
        if before != now {
            let name = format_args!("{name:#010x}");
            if before.max(now) > ON {
                tracing::info!(name, code = format_args!("{now:#x}"), "title-controls: stick of a control");
            } else {
                tracing::debug!(name, on = now, "title-controls: a control the title turned on or off");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{CONTROL_COUNT, CONTROL_FLAGS, CONTROL_SIZE, CONTROLS};
    use super::*;

    #[test]
    fn a_control_is_on_by_its_state_bit_alone() {
        let mut controls = vec![0_usize; 4 * CONTROL_SIZE / 8];
        let state = |i: usize| (i * CONTROL_SIZE + CONTROL_FLAGS) / 8;
        controls[state(1)] = 0xA;
        controls[state(2)] = 0x8;
        // Beyond the count.
        controls[state(3)] = 0xA;
        let mut manager = vec![0_u32; 0x60 / 4];
        manager[CONTROL_COUNT / 4] = 3;
        let at = manager.as_mut_ptr() as usize;
        // SAFETY: `manager` and `controls` have the engine's shape.
        unsafe {
            ((at + CONTROLS) as *mut usize).write_unaligned(controls.as_ptr() as usize);
            let id = |name: u32| ControlId { index: name as u16, generation: 1, zero: 0 };
            assert_eq!([0, 1, 2, 3].map(|i| control_on(at, id(i))), [false, true, false, false]);
            ask(&[2, 1, 3, 4, 1]);
            read(at, id);
            assert_eq!(asked()[..6], [OFF, ON, OFF, OFF, ON, OFF]);
            assert_eq!(asked()[6..], [OFF; MOST_ASKED - 6]);
            controls[state(1)] = 0x8;
            read(at, id);
            assert_eq!(asked(), [OFF; MOST_ASKED]);
        }
    }
}
