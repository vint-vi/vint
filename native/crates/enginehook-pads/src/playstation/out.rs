//! What is written to a PlayStation pad: its output report over USB and over
//! Bluetooth. The layouts are the pads' own, as the Linux driver
//! (`drivers/hid/hid-playstation.c`) and SDL (`SDL_hidapi_ps5.c`) name them:
//! one block of settings, the same on both links, after a head that differs,
//! and over Bluetooth a CRC-32 at the end.

use crate::motors::Motors;
use crate::settings::Strength;
use crate::trigger::{Side, Trigger};
use super::Sony;
use super::trigger::{encode, motor};

/// What the pad is to do now. Two of these that are equal need no report.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Out {
    pub motors: Motors,
    /// The DualSense grip actuators are receiving audio. Selecting
    /// ordinary rumble in any HID report switches them away from that stream.
    pub audio: bool,
    /// The light bar's red, green and blue; `None`: the pad's own light stays.
    pub light: Option<[u8; 3]>,
    /// The effect of each trigger, by [`Side`]; one that is off leaves the
    /// trigger to its motor level in `motors`.
    pub triggers: [Trigger; 2],
}

/// The light a pad shows: the title's colour over the player's own, unless
/// the player wants no light written (`own` is `None`) or not the title's.
pub(super) fn shown(own: Option<[u8; 3]>, title: Option<[u8; 3]>, title_on: bool) -> Option<[u8; 3]> {
    own.map(|own| title.filter(|_| title_on).unwrap_or(own))
}

/// The least time between two reports that only change the light: 30 a
/// second. A light the title pulses changes at every one of its updates;
/// the pad's reader does not read while a report goes out.
pub(super) const LIGHT_EVERY: std::time::Duration = std::time::Duration::from_millis(33);

/// Whether a report goes out now, `sent` being what the pad does and
/// `wanted` what it is to do. A light alone waits for its turn, and the
/// newest colour goes then; motors never wait, and take the newest colour
/// along. `since_light`: how long ago a report last changed the light.
pub(super) fn due(sent: &Out, wanted: &Out, since_light: Option<std::time::Duration>) -> bool {
    if wanted == sent {
        return false;
    }
    wanted.light == sent.light
        || Out { light: sent.light, ..*wanted } != *sent
        || since_light.is_none_or(|since| since >= LIGHT_EVERY)
}

pub(crate) fn crc32(parts: &[&[u8]]) -> u32 {
    let mut crc = !0u32;
    for byte in parts.iter().flat_map(|p| p.iter()) {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xEDB8_8320 & (crc & 1).wrapping_neg());
        }
    }
    !crc
}

/// A Bluetooth output report: the length the pad takes, CRC in bytes 74..78.
const BLUETOOTH: usize = 78;

/// The DualSense's flags: which parts of the block the pad is to take.
mod dualsense {
    /// The two grip motors, as plain rumble.
    pub const RUMBLE: u8 = 0x03;
    pub const RIGHT_TRIGGER: u8 = 0x04;
    pub const LEFT_TRIGGER: u8 = 0x08;
    /// Where the block has the grip motors (right, then left) and the 11
    /// bytes of each trigger's effect.
    pub const MOTORS: usize = 2;
    pub const RIGHT_EFFECT: usize = 10;
    pub const LEFT_EFFECT: usize = 21;
    /// The second flags, and in them: the light bar is set.
    pub const FLAGS_1: usize = 1;
    pub const LIGHT_BAR: u8 = 0x04;
    /// The third flags, and in them: the light's start is set. The start
    /// "fade out" ends the blue glow a pad shows by itself on Bluetooth,
    /// which would lie over the colour; the Linux driver sends it once too.
    pub const FLAGS_2: usize = 38;
    pub const LIGHT_START: u8 = 0x02;
    pub const START: usize = 41;
    pub const FADE_OUT: u8 = 0x02;
    pub const COLOUR: usize = 44;
    /// The least the block is long: up to the light's blue.
    pub const BLOCK: usize = 47;
}

/// The DualShock 4's block: the flag for its light, and where the colour is.
mod dualshock4 {
    pub const LIGHT_BAR: u8 = 0x02;
    pub const COLOUR: usize = 5;
}

/// The output report that makes `pad` do `out`. `length` is what the pad's
/// descriptor says a report is long; `first`: no report went to this pad yet.
/// The DualShock 4 has no trigger motors: its grip motors do what they did,
/// and the trigger levels and effects go nowhere.
pub(super) fn report(pad: Sony, bluetooth: bool, length: usize, out: &Out, first: bool, strength: Strength) -> Vec<u8> {
    numbered(pad, bluetooth, length, out, first, strength, 0)
}

/// The wireless audio writer shares one 4-bit sequence across 0x31 and 0x32.
pub(super) fn numbered(pad: Sony, bluetooth: bool, length: usize, out: &Out, first: bool, strength: Strength, sequence: u8) -> Vec<u8> {
    let Motors { low, high, left, right } = out.motors;
    let (low, high) = ((low >> 8) as u8, (high >> 8) as u8);
    let least = match pad {
        Sony::DualSense => 1 + dualsense::BLOCK,
        Sony::DualShock4 => 32,
    };
    let mut r = vec![0u8; if bluetooth { BLUETOOTH } else { length.max(least) }];
    let block = match (pad, bluetooth) {
        (Sony::DualSense, false) => {
            r[0] = 0x02;
            1
        }
        (Sony::DualSense, true) => {
            r[0] = 0x31;
            r[1] = (sequence & 15) << 4;
            r[2] = 0x10;
            3
        }
        (Sony::DualShock4, false) => {
            r[0] = 0x05;
            1
        }
        (Sony::DualShock4, true) => {
            r[0] = 0x11;
            r[1] = 0xC0;
            3
        }
    };
    match pad {
        Sony::DualSense => {
            let b = &mut r[block..];
            b[0] = dualsense::RIGHT_TRIGGER | dualsense::LEFT_TRIGGER;
            if !out.audio {
                b[0] |= dualsense::RUMBLE;
                b[dualsense::MOTORS] = high;
                b[dualsense::MOTORS + 1] = low;
            } else if bluetooth {
                // Restore normal motor power and the haptics low-pass filter.
                // Leave speaker volume, mic, mute and routing alone.
                b[dualsense::FLAGS_1] |= 0x40 | 0x20;
                b[39] = 1;
            }
            // Apply strength once, after resolving the fallback. Off must
            // release the triggers even with a nonzero trigger motor request.
            let effect = |side: Side, level| {
                let requested = match out.triggers[side as usize] {
                    Trigger::Off => motor(level),
                    effect => effect,
                };
                encode(strength.apply(requested))
            };
            b[dualsense::RIGHT_EFFECT..][..11].copy_from_slice(&effect(Side::Right, right));
            b[dualsense::LEFT_EFFECT..][..11].copy_from_slice(&effect(Side::Left, left));
            if let Some(colour) = out.light {
                b[dualsense::FLAGS_1] |= dualsense::LIGHT_BAR;
                b[dualsense::COLOUR..][..3].copy_from_slice(&colour);
                if first {
                    b[dualsense::FLAGS_2] = dualsense::LIGHT_START;
                    b[dualsense::START] = dualsense::FADE_OUT;
                }
            }
        }
        Sony::DualShock4 => {
            let b = &mut r[block..];
            b[0] = 0x01;
            b[3] = high;
            b[4] = low;
            if let Some(colour) = out.light {
                b[0] |= dualshock4::LIGHT_BAR;
                b[dualshock4::COLOUR..][..3].copy_from_slice(&colour);
            }
        }
    }
    if bluetooth {
        let crc = crc32(&[&[0xA2], &r[..BLUETOOTH - 4]]);
        r[BLUETOOTH - 4..].copy_from_slice(&crc.to_le_bytes());
        r.resize(length.max(BLUETOOTH), 0);
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(pad: Sony, bluetooth: bool, length: usize, out: &Out, first: bool) -> Vec<u8> {
        super::report(pad, bluetooth, length, out, first, Strength::Strong)
    }

    #[test]
    fn both_links_scale_the_effect_and_fallback_but_leave_grip_rumble_alone() {
        let mut out = grips(0xff00, 0x8000);
        out.triggers[Side::Left as usize] = Trigger::Weapon { start: 2, end: 6, strength: 8 };
        out.motors.right = u16::MAX;
        for (bt, at, len) in [(false, 1, 48), (true, 3, 547)] {
            for (choice, n) in [(Strength::Strong, 8), (Strength::Medium, 5), (Strength::Weak, 3), (Strength::Off, 0)] {
                let packet = super::report(Sony::DualSense, bt, len, &out, false, choice);
                assert_eq!(&packet[at + 2..at + 4], &[0x80, 0xff]);
                assert_eq!(packet[at + 10], if n == 0 { 5 } else { 0x26 });
                assert_eq!(packet[at + 21], if n == 0 { 5 } else { 0x25 });
                if n != 0 {
                    assert_eq!(packet[at + 13] & 7, n - 1);
                    assert_eq!(packet[at + 24], n - 1);
                }
                if bt {
                    assert_eq!(&packet[74..78], &crc32(&[&[0xa2], &packet[..74]]).to_le_bytes());
                }
            }
        }
    }

    fn grips(low: u16, high: u16) -> Out {
        Out { motors: Motors { low, high, ..Motors::OFF }, ..Out::default() }
    }

    #[test]
    fn usb_audio_hands_back_grip_rumble_and_keeps_triggers() {
        let mut ordinary = grips(0x4000, 0x8000);
        ordinary.triggers[0] = Trigger::Weapon { start: 2, end: 5, strength: 7 };
        let audio = Out { audio: true, ..ordinary };
        assert!(due(&ordinary, &audio, None) && due(&audio, &ordinary, None));
        let before = report(Sony::DualSense, false, 48, &ordinary, false);
        let during = report(Sony::DualSense, false, 48, &audio, false);
        assert_eq!(before[1] & 3, 3);
        assert_eq!(during[1] & 3, 0);
        assert_eq!(&during[3..5], &[0, 0]);
        assert_eq!(&before[11..33], &during[11..33]);
    }

    #[test]
    fn the_crc_is_ieee_crc_32() {
        assert_eq!(crc32(&[b"1234", b"56789"]), 0xCBF4_3926);
    }

    #[test]
    fn reports_put_the_grip_motors_where_the_pads_read_them() {
        let r = report(Sony::DualSense, false, 48, &grips(0xFF00, 0x8000), false);
        assert_eq!(r.len(), 48);
        assert_eq!(&r[..5], &[0x02, 0x0F, 0x00, 0x80, 0xFF]);
        let r = report(Sony::DualShock4, false, 32, &grips(0x1000, 0x2000), false);
        assert_eq!(r.len(), 32);
        assert_eq!(&r[..6], &[0x05, 0x01, 0x00, 0x00, 0x20, 0x10]);
        for pad in [Sony::DualSense, Sony::DualShock4] {
            for length in [78, 547] {
                let r = report(pad, true, length, &grips(0xFFFF, 0), false);
                assert_eq!(r.len(), length);
                let crc = crc32(&[&[0xA2], &r[..74]]);
                assert_eq!(&r[74..78], &crc.to_le_bytes());
                assert!(r[78..].iter().all(|&b| b == 0));
            }
        }
        let r = report(Sony::DualSense, true, 547, &grips(0xFFFF, 0), false);
        assert_eq!(&r[..7], &[0x31, 0x00, 0x10, 0x0F, 0x00, 0x00, 0xFF]);
        let r = report(Sony::DualShock4, true, 547, &grips(0xFFFF, 0), false);
        assert_eq!(&r[..8], &[0x11, 0xC0, 0x00, 0x01, 0x00, 0x00, 0x00, 0xFF]);
    }

    #[test]
    fn the_triggers_effects_lie_right_then_left_and_stop_with_the_motors() {
        let out = Out { motors: Motors { low: 0, high: 0, left: u16::MAX, right: 0x2000 }, ..Out::default() };
        for (bluetooth, block) in [(false, 1), (true, 3)] {
            let r = report(Sony::DualSense, bluetooth, 78, &out, false);
            assert_eq!(r[block + 10..][..11], encode(motor(0x2000)), "right");
            assert_eq!(r[block + 21..][..11], encode(motor(u16::MAX)), "left");
            let still = report(Sony::DualSense, bluetooth, 78, &Out::default(), false);
            assert_eq!((still[block + 10], still[block + 21]), (0x05, 0x05), "a report that stops the grips stops the triggers");
            assert_eq!(still[block] & 0x0C, 0x0C, "and the pad is told to take them");
        }
        // No trigger motors there: the report is the one of the grips alone.
        assert_eq!(report(Sony::DualShock4, false, 32, &out, false), report(Sony::DualShock4, false, 32, &Out::default(), false));
    }

    #[test]
    fn an_ordered_effect_goes_before_the_triggers_motor_level_and_never_waits() {
        let weapon = Trigger::Weapon { start: 2, end: 6, strength: 8 };
        let out = Out { motors: Motors { left: u16::MAX, right: u16::MAX, ..Motors::OFF }, triggers: [Trigger::Off, weapon], ..Out::default() };
        for (bluetooth, block) in [(false, 1), (true, 3)] {
            let r = report(Sony::DualSense, bluetooth, 78, &out, false);
            assert_eq!(r[block + 10..][..11], encode(weapon), "right: the effect");
            assert_eq!(r[block + 21..][..11], encode(motor(u16::MAX)), "left: its motor level");
        }
        let lit = Out { light: Some([1, 2, 3]), ..Out::default() };
        let pulled = Out { light: Some([3, 2, 1]), triggers: [weapon, Trigger::Off], ..Out::default() };
        assert!(due(&lit, &pulled, Some(std::time::Duration::ZERO)));
        assert_eq!(report(Sony::DualShock4, false, 32, &Out { triggers: [weapon; 2], ..Out::default() }, false), report(Sony::DualShock4, false, 32, &Out::default(), false));
    }

    #[test]
    fn the_titles_colour_lies_over_the_players_own_where_the_player_lets_it() {
        let (own, title) = (Some([0, 0, 0x80]), Some([0xFF, 0, 0]));
        assert_eq!(shown(own, title, true), title);
        assert_eq!(shown(own, None, true), own, "the title gave the light back");
        assert_eq!(shown(own, title, false), own, "the title's lights are off");
        assert_eq!(shown(None, title, true), None, "the light bar is never touched");
    }

    #[test]
    fn a_light_alone_waits_its_turn_and_motors_never_wait() {
        use std::time::Duration;
        let light = |colour| Out { light: Some(colour), ..Out::default() };
        let (red, blue) = (light([0xFF, 0, 0]), light([0, 0, 0xFF]));
        assert!(!due(&red, &red, None), "nothing changed");
        assert!(due(&red, &blue, None), "the first light");
        assert!(!due(&red, &blue, Some(Duration::from_millis(5))));
        assert!(!due(&red, &blue, Some(LIGHT_EVERY - Duration::from_millis(1))));
        assert!(due(&red, &blue, Some(LIGHT_EVERY)));
        let shaking = Out { motors: Motors { low: 9, ..Motors::OFF }, ..blue };
        assert!(due(&red, &shaking, Some(Duration::ZERO)), "a motor takes the newest colour along");
        assert!(due(&red, &Out { motors: shaking.motors, ..red }, Some(Duration::ZERO)));
    }

    #[test]
    fn the_light_bar_lies_where_each_pad_reads_it() {
        let out = Out { light: Some([0x11, 0x22, 0x33]), ..Out::default() };
        for (bluetooth, block) in [(false, 1), (true, 3)] {
            let r = report(Sony::DualSense, bluetooth, 78, &out, true);
            assert_eq!((r[block + 1], &r[block + 44..block + 47]), (0x04, &[0x11, 0x22, 0x33][..]));
            assert_eq!((r[block + 38], r[block + 41]), (0x02, 0x02), "the pad's own glow ends once");
            let later = report(Sony::DualSense, bluetooth, 78, &out, false);
            assert_eq!((later[block + 38], later[block + 41]), (0, 0));
            assert_eq!(&later[block + 44..block + 47], &[0x11, 0x22, 0x33]);
            let r = report(Sony::DualShock4, bluetooth, 78, &out, true);
            assert_eq!((r[block], &r[block + 5..block + 8]), (0x03, &[0x11, 0x22, 0x33][..]));
        }
        // No light chosen: the pad is not told about its light at all.
        let plain = report(Sony::DualSense, false, 48, &Out::default(), true);
        assert_eq!((plain[2], plain[39], plain[42], &plain[45..48]), (0, 0, 0, &[0, 0, 0][..]));
        assert_eq!(report(Sony::DualShock4, false, 32, &Out::default(), true)[1], 0x01);
    }
}
