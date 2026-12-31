// VINT, 2026-12-30. Expose the actual controller family after remapper and slot assignment.
//! The four slots: which pad sits in which, reading them all, and writing
//! to the pad of a slot through whatever reads it.

#[cfg(windows)]
use crate::battery::Battery;
#[cfg(any(windows, test))]
use crate::motors::Motors;
#[cfg(windows)]
use crate::orders::Orders;
#[cfg(any(windows, test))]
use crate::trigger::Side;
#[cfg(windows)]
use crate::trigger::Trigger;
#[cfg(windows)]
use crate::Can;
use crate::settings::{self, Mode};
use crate::{PADS, PadState};
#[cfg(windows)]
use crate::{generic, playstation, stadia, xinput};

/// The pads of the PC in four slots. XInput keeps its own slot numbers; the
/// other pads take the free ones and keep theirs while they stay.
#[cfg(windows)]
#[derive(Default)]
pub struct Pads {
    xinput: xinput::Slots,
    pads: [Option<PadState>; PADS],
    hid_slots: [Option<u64>; PADS],
    /// The HID pads' states, refilled every read; kept for its capacity.
    hid: Vec<(u64, PadState)>,
    /// The orders each slot's pad last got, and which pad that was.
    carried: [(Option<u64>, Orders); PADS],
    /// The slots XInput answered at the last read.
    xinput_there: [bool; PADS],
    /// The motors last asked of each slot's pad.
    asked: [Motors; PADS],
    /// How hard each slot's trigger motors shake by order, left and right.
    shake: [[u16; 2]; PADS],
}

#[cfg(windows)]
impl Pads {
    /// Reads every pad into its slot. `sony_only`: XInput is left alone.
    pub fn read(&mut self, sony_only: bool) -> &[Option<PadState>; PADS] {
        let xinput = if sony_only { [None; PADS] } else { std::array::from_fn(|slot| self.xinput.read(slot)) };
        let sony = if sony_only {
            Mode::Both
        } else {
            settings::sony()
        };
        let generic = settings::generic();
        let hid_mode = if sony == Mode::Off && generic {
            Mode::Auto
        } else {
            sony
        };
        self.xinput_there = xinput.map(|pad| pad.is_some());
        let hid = &mut self.hid;
        self.pads = slots(hid_mode, xinput, &mut self.hid_slots, || {
            hid.clear();
            if sony != Mode::Off {
                playstation::pads_into(hid);
            }
            if generic {
                generic::pads_into(hid);
            }
            hid
        });
        crate::haptics::select(&self.hid_slots);
        if let Some(stadia) = stadia::latest()
            && let Some(free) = self.pads.iter_mut().find(|p| p.is_none())
        {
            *free = Some(stadia);
        }
        &self.pads
    }

    /// The pad of `slot` as last read.
    pub fn pad(&self, slot: usize) -> Option<PadState> {
        self.pads[slot]
    }

    /// The same Sony HID identity used to route light and motor commands.
    pub fn is_playstation(&self, slot: usize) -> bool {
        self.hid_slots[slot].is_some_and(|id| id & generic::ID == 0)
    }

    /// What the pad in `slot` can do, as far as the last read knows it.
    pub fn can(&self, slot: usize) -> Can {
        match self.hid_slots[slot] {
            Some(id) if id & generic::ID == 0 => playstation::can(id),
            Some(_) => Can::default(),
            None => Can {
                trigger_motors: self.xinput_there[slot] && !self.xinput.through_shim(slot) && settings::trigger_motors(),
                ..Can::default()
            },
        }
    }

    /// Sets the motors of the pad in `slot`; `xinput`: an XInput pad may be
    /// written to.
    pub fn motors(&mut self, slot: usize, motors: Motors, xinput: bool) {
        self.asked[slot] = motors;
        if let Some(id) = self.hid_slots[slot] {
            if id & generic::ID == 0 {
                playstation::rumble(id, motors);
            }
            return;
        }
        if !xinput {
            return;
        }
        let slots = (0..PADS).filter(|&s| self.pads[s].is_some() && self.hid_slots[s].is_none()).count();
        self.xinput.write(slot, shaken(motors, self.shake[slot]), self.pads[slot].as_ref(), slots);
    }

    /// Hands the pad in `slot` its orders. Asked at every poll: nothing is
    /// done while the orders and the pad are those of the last time. A pad
    /// does what it can of them: a light, trigger effects, or, with trigger
    /// motors alone, the shaking of a vibration (`xinput`: an XInput pad may
    /// be written to).
    pub fn carry(&mut self, slot: usize, orders: Orders, xinput: bool) {
        let seat = self.hid_slots[slot];
        if std::mem::replace(&mut self.carried[slot], (seat, orders)) == (seat, orders) {
            return;
        }
        let can = self.can(slot);
        if let Some(id) = seat.filter(|_| can.light || can.trigger_effects) {
            playstation::order(id, orders);
        }
        let shake = if can.trigger_motors { orders.triggers.map(Trigger::shake) } else { [0; 2] };
        if std::mem::replace(&mut self.shake[slot], shake) != shake && xinput {
            self.motors(slot, self.asked[slot], xinput);
        }
    }

    /// The battery of the pad in `slot`, where the pad says one; `xinput`:
    /// an XInput pad may be asked.
    pub fn battery(&self, slot: usize, xinput: bool) -> Option<Battery> {
        if let Some(id) = self.hid_slots[slot] {
            return if id & generic::ID == 0 { playstation::battery(id) } else { None };
        }
        if self.xinput.through_shim(slot) || !xinput {
            return None;
        }
        xinput::battery::xinput(slot)
    }
}

/// `motors` with each trigger motor at least as hard as its order `shake`s it.
#[cfg(any(windows, test))]
fn shaken(motors: Motors, shake: [u16; 2]) -> Motors {
    Motors {
        left: motors.left.max(shake[Side::Left as usize]),
        right: motors.right.max(shake[Side::Right as usize]),
        ..motors
    }
}

/// Stops every pad's motors, on whichever API wrote them, and frees the
/// triggers an effect holds; `xinput`: the motors of XInput too. `true`: a pad was told by a report that is still on its way.
#[cfg(windows)]
pub fn stop_motors(xinput: bool) -> bool {
    xinput::stop(xinput);
    playstation::stop()
}

/// Prints the pads there are, then what the generic ones send for `seconds`.
#[cfg(windows)]
pub fn monitor(seconds: u64) {
    let xinput: Vec<String> =
        (0..PADS).filter(|&slot| xinput::now(slot).is_some()).map(|slot| slot.to_string()).collect();
    if xinput.is_empty() {
        println!("XInput pads: none.");
    } else {
        println!("XInput pads (read first) in slots {}.", xinput.join(", "));
    }
    if !settings::generic() {
        println!("Generic HID pads: off (ENGINEHOOK_GENERIC_PADS=0).");
        return;
    }
    generic::monitor(seconds);
}

fn slots<P>(
    mode: Mode,
    mut xinput: [Option<PadState>; PADS],
    assigned: &mut [Option<u64>; PADS],
    hid: impl FnOnce() -> P,
) -> [Option<PadState>; PADS]
where
    P: AsRef<[(u64, PadState)]>,
{
    if mode == Mode::Off || mode == Mode::Auto && xinput.iter().any(Option::is_some) {
        assigned.fill(None);
        return xinput;
    }
    let pads = hid();
    let pads = pads.as_ref();
    for (slot, owner) in xinput.iter_mut().zip(assigned.iter_mut()) {
        if slot.is_none()
            && let Some((_, state)) = pads.iter().find(|(id, _)| Some(*id) == *owner)
        {
            *slot = Some(*state);
        } else {
            *owner = None;
        }
    }
    for &(id, state) in pads {
        if assigned.contains(&Some(id)) {
            continue;
        }
        let Some(slot) = xinput.iter().position(Option::is_none) else {
            break;
        };
        xinput[slot] = Some(state);
        assigned[slot] = Some(id);
    }
    xinput
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{A, B, X, Y};

    #[cfg(windows)]
    #[test]
    fn pictures_distinguish_sony_from_generic_hid_and_follow_remapper_takeover() {
        let mut reader = Pads::default();
        let idle = PadState::default();
        let hid = || [(7, idle), (generic::ID | 3, idle)];
        let _ = slots(Mode::Auto, [None; PADS], &mut reader.hid_slots, hid);
        assert!(reader.is_playstation(0));
        assert!(!reader.is_playstation(1));
        let xinput = [Some(idle), None, None, None];
        let _ = slots(Mode::Auto, xinput, &mut reader.hid_slots, hid);
        assert!(!reader.is_playstation(0), "XInput now owns that slot");
    }

    #[test]
    fn automatic_input_prefers_the_remapper_in_any_slot_and_falls_back_to_hid() {
        let physical = PadState {
            buttons: A,
            ..PadState::default()
        };
        let remapped = PadState {
            buttons: Y,
            ..PadState::default()
        };
        let mut assigned = [None; PADS];
        let none = [None; PADS];
        let xinput = [None, None, Some(remapped), None];

        assert_eq!(
            slots(Mode::Auto, none, &mut assigned, || vec![(1, physical)])[0],
            Some(physical)
        );
        assert_eq!(
            slots(Mode::Auto, xinput, &mut assigned, || -> Vec<_> {
                panic!("HID not needed")
            }),
            xinput
        );
        assert_eq!(
            slots(Mode::Off, none, &mut assigned, || -> Vec<_> {
                panic!("HID disabled")
            }),
            none
        );
        assert_eq!(
            slots(Mode::Auto, none, &mut assigned, || vec![(2, physical)])[0],
            Some(physical)
        );
    }

    #[test]
    fn a_vibration_order_shakes_a_trigger_motor_no_less_than_asked() {
        let asked = Motors { low: 7, high: 8, left: 100, right: 0 };
        assert_eq!(shaken(asked, [0, 0]), asked);
        assert_eq!(shaken(asked, [50, 900]), Motors { left: 100, right: 900, ..asked });
    }

    #[test]
    fn a_surviving_hid_pad_keeps_its_slot_through_disconnect_and_reconnect() {
        let a = PadState {
            buttons: A,
            ..PadState::default()
        };
        let b = PadState {
            buttons: B,
            ..PadState::default()
        };
        let x = PadState {
            buttons: X,
            ..PadState::default()
        };
        let xinput = [None, Some(x), None, None];
        let mut assigned = [None; PADS];
        assert_eq!(
            slots(Mode::Both, xinput, &mut assigned, || vec![(7, a), (8, b)]),
            [Some(a), Some(x), Some(b), None]
        );
        assert_eq!(
            slots(Mode::Both, xinput, &mut assigned, || vec![(8, b)]),
            [None, Some(x), Some(b), None]
        );
        assert_eq!(
            slots(Mode::Both, xinput, &mut assigned, || vec![(8, b), (9, a)]),
            [Some(a), Some(x), Some(b), None]
        );
    }
}
