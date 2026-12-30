//! The pads outside the game: what a window of ours (the launcher) needs to
//! be driven by one. Buttons and the left stick of every pad connected now,
//! read with the same readers the game uses, without the hub and without
//! anything of the title. Nothing is ever written to a pad from here.
//!
//! One [`DeskPads`] at a time. While none lives the HID side rests: no pad is
//! looked for, and a reader ends at the next report it gets (one that waits
//! on a silent pad wakes for nobody). The game's own process never makes
//! one, so there nothing rests.

use std::time::{Duration, Instant};


use crate::{PADS, PadState};

/// The host's bits of [`DeskPad::buttons`].
pub mod buttons {
    pub const MENU: u32 = crate::MENU;
    pub const VIEW: u32 = crate::VIEW;
    pub const A: u32 = crate::A;
    pub const B: u32 = crate::B;
    pub const X: u32 = crate::X;
    pub const Y: u32 = crate::Y;
    pub const UP: u32 = crate::UP;
    pub const DOWN: u32 = crate::DOWN;
    pub const LEFT: u32 = crate::LEFT;
    pub const RIGHT: u32 = crate::RIGHT;
    pub const LEFT_SHOULDER: u32 = crate::LEFT_SHOULDER;
    pub const RIGHT_SHOULDER: u32 = crate::RIGHT_SHOULDER;
}

/// Which pictures fit a pad.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeskFamily {
    /// A pad XInput reads.
    XInput,
    /// A DualSense, DualSense Edge or DualShock 4.
    Sony,
    /// Any other HID pad.
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DeskPad {
    pub family: DeskFamily,
    /// Held now, in the bits of [`buttons`].
    pub buttons: u32,
    /// The left stick, each axis from -1 to 1, up positive.
    pub left: (f32, f32),
}

fn desk(family: DeskFamily, pad: &PadState) -> DeskPad {
    DeskPad { family, buttons: pad.buttons, left: (pad.left_x, pad.left_y) }
}

/// An empty XInput slot is asked again this often: the question is slow.
const EMPTY_SLOT_RECHECK: Duration = Duration::from_secs(1);

pub struct DeskPads {
    sony: bool,
    others: bool,
    empty_until: [Option<Instant>; PADS],
    /// The HID pads of a read; kept for its capacity.
    hid: Vec<(u64, PadState)>,
}

impl DeskPads {
    /// Starts reading. `sony`: PlayStation pads over HID; `others`: every
    /// other HID pad. The caller passes the player's choices: nothing here
    /// reads a setting.
    pub fn new(sony: bool, others: bool) -> DeskPads {
        crate::scan::rest(false);
        DeskPads { sony, others, empty_until: [None; PADS], hid: Vec::new() }
    }

    /// The pads connected now. Costs up to four XInput questions and three
    /// short locks; call it at the window's own pace.
    pub fn read(&mut self) -> Vec<DeskPad> {
        let mut pads = Vec::new();
        let now = Instant::now();
        for slot in 0..PADS {
            if self.empty_until[slot].is_some_and(|until| now < until) {
                continue;
            }
            if let Some(pad) = crate::xinput::now(slot) {
                self.empty_until[slot] = None;
                pads.push(desk(DeskFamily::XInput, &pad));
            } else {
                self.empty_until[slot] = Some(now + EMPTY_SLOT_RECHECK);
            }
        }
        if self.sony {
            self.hid.clear();
            crate::playstation::pads_into(&mut self.hid);
            pads.extend(self.hid.iter().map(|(_, pad)| desk(DeskFamily::Sony, pad)));
        }
        if self.others {
            self.hid.clear();
            crate::generic::pads_into(&mut self.hid);
            pads.extend(self.hid.iter().map(|(_, pad)| desk(DeskFamily::Other, pad)));
            pads.extend(crate::stadia::latest().map(|pad| desk(DeskFamily::Other, &pad)));
        }
        pads
    }
}

impl Drop for DeskPads {
    fn drop(&mut self) {
        crate::scan::rest(true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pad_keeps_its_buttons_and_left_stick() {
        let pad = PadState { buttons: buttons::A | buttons::UP, left_x: 0.5, left_y: -1.0, right_x: 0.3, ..Default::default() };
        assert_eq!(desk(DeskFamily::Sony, &pad), DeskPad { family: DeskFamily::Sony, buttons: 0x44, left: (0.5, -1.0) });
    }
}
