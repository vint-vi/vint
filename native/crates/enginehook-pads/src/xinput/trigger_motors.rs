//! The four motors of a pad that XInput reads: the two in the grips and the
//! two in the triggers. XInput has no channel for the trigger motors;
//! Windows.Gaming.Input has (`Gamepad.Vibration`), and it is part of Windows.
//! XInput goes on reading the pads: here a pad is only written to.
//!
//! Windows gives no link between an XInput slot and a `Gamepad` object, so the
//! two are matched as SDL matches them (`SDL_rawinputjoystick.c`): by what
//! they read at the same moment. A slot that is matched has all four motors
//! written here, and XInput writes none of them; a slot that is not matched,
//! and a pad of the 360 family, which has no trigger motors, keep XInput's
//! two motors as before.
//!
//! Only the thread that writes to the pads calls in here (`writer.rs`).

use std::time::{Duration, Instant};

use windows::Foundation::Collections::IVectorView;
use windows::Gaming::Input::{Gamepad, GamepadVibration, RawGameController};
use windows::core::RuntimeType;

use crate::PadState;
use crate::motors::Motors;

/// How long a slot without a match waits before the pads are listed again.
const LOOK_EVERY: Duration = Duration::from_millis(500);
/// The buttons both APIs name with the same bits (all fourteen).
const BUTTONS: u32 = 0x3FFF;
/// How far apart the two APIs may read one trigger.
const TRIGGER_SLACK: f32 = 0.1;
/// A trigger pulled this far, or any button, tells one pad from another.
const TELLING: f32 = 0.3;

/// Microsoft's pads of the 360 family: two motors, none in the triggers.
const MICROSOFT: u16 = 0x045E;
const NO_TRIGGER_MOTORS: [u16; 5] = [0x028E, 0x028F, 0x0291, 0x02A1, 0x0719];

/// The pads found so far, by slot.
#[derive(Default)]
pub(super) struct Matched {
    pads: [Option<Gamepad>; crate::PADS],
    /// The slot's pad was found and has no trigger motors: XInput keeps it.
    without: [bool; crate::PADS],
    looked: Option<Instant>,
}

/// What a pad reads, as far as the two APIs can be compared.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Seen {
    pub buttons: u32,
    pub left_trigger: f32,
    pub right_trigger: f32,
}

impl Seen {
    pub(crate) fn of(pad: &PadState) -> Seen {
        Seen { buttons: pad.buttons & BUTTONS, left_trigger: pad.left_trigger, right_trigger: pad.right_trigger }
    }

    fn same(&self, other: &Seen) -> bool {
        self.buttons == other.buttons
            && (self.left_trigger - other.left_trigger).abs() <= TRIGGER_SLACK
            && (self.right_trigger - other.right_trigger).abs() <= TRIGGER_SLACK
    }

    fn telling(&self) -> bool {
        self.buttons != 0 || self.left_trigger > TELLING || self.right_trigger > TELLING
    }
}

/// Which of `free` (the pads no slot has yet, as each reads) is the pad that
/// reads `slot` in an XInput slot, when `slots` such slots have no match
/// (pure). One slot and one pad are each other's. Else the pad must read what
/// the slot reads, alone among them, while that says something: two pads at
/// rest read the same.
pub(crate) fn pick(slot: &Seen, slots: usize, free: &[Seen]) -> Option<usize> {
    if slots == 1 && free.len() == 1 {
        return Some(0);
    }
    let mut same = free.iter().enumerate().filter(|(_, pad)| pad.same(slot));
    let (first, more) = (same.next()?, same.next());
    (slot.telling() && more.is_none()).then_some(first.0)
}

fn has_trigger_motors(pad: &Gamepad) -> bool {
    let ids = RawGameController::FromGameController(pad)
        .and_then(|raw| Ok((raw.HardwareVendorId()?, raw.HardwareProductId()?)));
    !matches!(ids, Ok((MICROSOFT, product)) if NO_TRIGGER_MOTORS.contains(&product))
}

fn seen(pad: &Gamepad) -> Option<Seen> {
    let reading = pad.GetCurrentReading().ok()?;
    Some(Seen {
        buttons: reading.Buttons.0 & BUTTONS,
        left_trigger: reading.LeftTrigger as f32,
        right_trigger: reading.RightTrigger as f32,
    })
}

/// What `view` holds, read by its places. Never by its iterator (a `for`, an
/// `into_iter`): the one of Windows.Gaming.Input answers every `GetMany` from
/// the same place and does not go on, and the `windows` crate asks until none
/// are left. With one pad there that never ends and takes all the RAM.
fn held<T: RuntimeType + 'static>(view: &IVectorView<T>) -> Vec<T> {
    (0..view.Size().unwrap_or(0)).filter_map(|place| view.GetAt(place).ok()).collect()
}

/// Looks for the pad of `slot` among the system's, at most every
/// [`LOOK_EVERY`]. `slots`: how many XInput slots hold a pad now.
fn find(all: &mut Matched, slot: usize, reads: &Seen, slots: usize) {
    let now = Instant::now();
    if all.looked.is_some_and(|at| now.duration_since(at) < LOOK_EVERY) {
        return;
    }
    all.looked = Some(now);
    let Ok(pads) = Gamepad::Gamepads() else { return };
    let free: Vec<(Gamepad, Seen)> = held(&pads)
        .into_iter()
        .filter(|pad| !all.pads.iter().flatten().any(|taken| taken == pad))
        .filter_map(|pad| seen(&pad).map(|reads| (pad, reads)))
        .collect();
    let unmatched = slots.saturating_sub(all.pads.iter().flatten().count());
    let reads_of: Vec<Seen> = free.iter().map(|(_, reads)| *reads).collect();
    let Some(which) = pick(reads, unmatched, &reads_of) else { return };
    let pad = &free[which].0;
    let triggers = has_trigger_motors(pad);
    tracing::info!(slot, triggers, "a pad's four motors: the pad of this slot was found");
    if triggers {
        all.pads[slot] = Some(pad.clone());
    } else {
        all.without[slot] = true;
    }
}

impl Matched {
    /// Writes `motors` to the pad of XInput `slot`, which read `pad` as they
    /// were ordered, when that pad is known here; `false`: the caller writes
    /// the two grip motors through XInput. A pad is looked for only when a
    /// trigger motor is to run. `slots`: how many XInput slots hold a pad.
    pub(super) fn write(&mut self, slot: usize, motors: Motors, pad: Option<&PadState>, slots: usize) -> bool {
        if self.pads[slot].is_none() {
            let Some(pad) = pad.filter(|_| motors.triggers() && !self.without[slot]) else { return false };
            find(self, slot, &Seen::of(pad), slots);
        }
        let Some(found) = &self.pads[slot] else { return false };
        let level = |speed: u16| f64::from(speed) / f64::from(u16::MAX);
        let vibration = GamepadVibration {
            LeftMotor: level(motors.low),
            RightMotor: level(motors.high),
            LeftTrigger: level(motors.left),
            RightTrigger: level(motors.right),
        };
        if found.SetVibration(vibration).is_ok() {
            return true;
        }
        // Unplugged, or no longer the system's: XInput has the slot again.
        self.pads[slot] = None;
        false
    }

    /// The pad of `slot` is gone: whatever comes next is matched anew.
    pub(super) fn gone(&mut self, slot: usize) {
        self.without[slot] = false;
        if self.pads[slot].take().is_some() {
            self.looked = None;
        }
    }

    /// Stops the motors of every matched pad, as the game ends.
    pub(super) fn stop(&self) {
        let still = GamepadVibration { LeftMotor: 0.0, RightMotor: 0.0, LeftTrigger: 0.0, RightTrigger: 0.0 };
        for pad in self.pads.iter().flatten() {
            let _ = pad.SetVibration(still);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_systems_list_is_read_by_its_places() {
        for list in [vec![], vec![7], vec![3, 1, 2]] {
            assert_eq!(held(&IVectorView::<i32>::from(list.clone())), list);
        }
    }

    const REST: Seen = Seen { buttons: 0, left_trigger: 0.0, right_trigger: 0.0 };

    #[test]
    fn one_slot_and_one_pad_are_each_others() {
        assert_eq!(pick(&REST, 1, &[REST]), Some(0));
        assert_eq!(pick(&REST, 1, &[]), None);
    }

    #[test]
    fn several_pads_are_told_apart_by_what_they_read() {
        let braking = Seen { left_trigger: 0.8, ..REST };
        let firing = Seen { buttons: 0x4, right_trigger: 1.0, ..REST };
        // The other API reads the same trigger a little off.
        let nearly = Seen { left_trigger: 0.75, ..REST };
        assert_eq!(pick(&braking, 2, &[REST, nearly]), Some(1));
        assert_eq!(pick(&firing, 2, &[nearly, firing]), Some(1));
        assert_eq!(pick(&braking, 2, &[firing, REST]), None, "none reads it");
        assert_eq!(pick(&braking, 2, &[nearly, braking]), None, "two read it: not this time");
        assert_eq!(pick(&REST, 2, &[REST, firing]), None, "a pad at rest tells nothing");
        assert_eq!(pick(&REST, 2, &[REST]), None, "one pad for two slots: whose is it");
    }

    #[test]
    fn only_the_buttons_both_name_are_compared() {
        let pad = PadState { buttons: 0xFFFF_C004, left_trigger: 0.5, ..Default::default() };
        assert_eq!(Seen::of(&pad), Seen { buttons: 0x4, left_trigger: 0.5, right_trigger: 0.0 });
    }
}
