//! A trigger effect as the DualSense takes it: 11 bytes for each trigger in
//! its output report. First byte the mode (0x05 off, 0x21 resistance by
//! zone, 0x25 weapon, 0x26 vibration by zone), then the zones in use as ten
//! bits, three bits of strength for each (strength less one), and for a
//! vibration the hertz in the tenth byte. The modes are the pad's own, as
//! the public notes on its trigger effects describe them (Nielk1's
//! "DualSense trigger effect" notes) and as the open ports of this title
//! send them; facts only.

use crate::trigger::{Trigger, ZONES};

const OFF: u8 = 0x05;
const RESISTANCE: u8 = 0x21;
const WEAPON: u8 = 0x25;
const VIBRATION: u8 = 0x26;

/// The hertz of a trigger that shakes as a trigger motor would: a low hum,
/// near what such a motor gives.
const MOTOR_HZ: u8 = 40;

/// The pad's 11 bytes for `effect`.
pub(super) fn encode(effect: Trigger) -> [u8; 11] {
    let mut bytes = [0u8; 11];
    let by_zone = |bytes: &mut [u8; 11], mode: u8, zones: [u8; ZONES]| {
        let (mut used, mut strengths) = (0u16, 0u32);
        for (zone, strength) in zones.into_iter().enumerate().filter(|&(_, strength)| strength > 0) {
            used |= 1 << zone;
            strengths |= u32::from(strength - 1) << (3 * zone);
        }
        bytes[0] = mode;
        bytes[1..3].copy_from_slice(&used.to_le_bytes());
        bytes[3..7].copy_from_slice(&strengths.to_le_bytes());
    };
    match effect.tidy() {
        Trigger::Off => bytes[0] = OFF,
        Trigger::Resistance(zones) => by_zone(&mut bytes, RESISTANCE, zones),
        Trigger::Weapon { start, end, strength } => {
            bytes[0] = WEAPON;
            bytes[1..3].copy_from_slice(&(1u16 << start | 1 << end).to_le_bytes());
            bytes[3] = strength - 1;
        }
        Trigger::Vibration { hz, zones } => {
            by_zone(&mut bytes, VIBRATION, zones);
            bytes[9] = hz;
        }
    }
    bytes
}

/// The effect that stands in for a trigger motor at `level`: nothing at 0,
/// else a vibration over the whole travel, in the pad's eight strengths.
pub(super) fn motor(level: u16) -> Trigger {
    let strength = (u32::from(level) * 8).div_ceil(u32::from(u16::MAX)) as u8;
    Trigger::Vibration { hz: MOTOR_HZ, zones: [strength; ZONES] }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strengths(bytes: &[u8; 11]) -> u32 {
        u32::from_le_bytes(bytes[3..7].try_into().unwrap())
    }

    /// The known example: vibration from zone 0, strength 8, is all ten zones
    /// (0x03FF) with 7 in each three bits (0x3FFF_FFFF).
    #[test]
    fn a_trigger_motor_is_the_pads_vibration_effect() {
        assert_eq!(encode(motor(0)), [0x05, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        assert_eq!(encode(motor(u16::MAX)), [0x26, 0xFF, 0x03, 0xFF, 0xFF, 0xFF, 0x3F, 0, 0, MOTOR_HZ, 0]);
        // The weakest request still shakes, at the first strength.
        assert_eq!(encode(motor(1)), [0x26, 0xFF, 0x03, 0, 0, 0, 0, 0, 0, MOTOR_HZ, 0]);
        assert_eq!(strengths(&encode(motor(0x8000))), (0..10).map(|zone| 4u32 << (3 * zone)).sum::<u32>());
    }

    #[test]
    fn each_effect_has_the_pads_bytes() {
        // A weapon from zone 2 to 6 at full strength: bytes the open ports
        // tested on a pad.
        assert_eq!(encode(Trigger::Weapon { start: 2, end: 6, strength: 8 }), [0x25, 0x44, 0x00, 0x07, 0, 0, 0, 0, 0, 0, 0]);
        // Resistance from zone 5 on, strength 3.
        let mut zones = [0; ZONES];
        zones[5..].fill(3);
        let r = encode(Trigger::Resistance(zones));
        assert_eq!((r[0], u16::from_le_bytes([r[1], r[2]])), (0x21, 0b11_1110_0000));
        assert_eq!(strengths(&r), (5..10).map(|zone| 2u32 << (3 * zone)).sum::<u32>());
        // Vibration in zones 7 and 8 at strengths 2 and 8, 40 Hz.
        let mut zones = [0; ZONES];
        (zones[7], zones[8]) = (2, 8);
        let v = encode(Trigger::Vibration { hz: 40, zones });
        assert_eq!(v[..3], [0x26, 0x80, 0x01]);
        assert_eq!((strengths(&v), v[9]), (1 << 21 | 7 << 24, 40));
    }

    #[test]
    fn an_effect_that_does_nothing_frees_the_trigger() {
        for nothing in [
            Trigger::Off,
            Trigger::Resistance([0; ZONES]),
            Trigger::Weapon { start: 2, end: 6, strength: 0 },
            Trigger::Vibration { hz: 0, zones: [8; ZONES] },
        ] {
            assert_eq!(encode(nothing), [0x05, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
        }
    }
}
