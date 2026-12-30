//! What a trigger is to do against the finger, in the pad's terms: ten
//! zones along its travel, each with a strength from 1 to 8 (0: nothing).
//! Whoever orders an effect says it in these three forms; a pad that has
//! the mechanism does it, another does what it can or nothing.

/// The zones of a trigger's travel, from rest to fully pulled.
pub const ZONES: usize = 10;
/// The strongest a zone can be.
pub const STRONGEST: u8 = 8;

/// One of the two triggers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Left = 0,
    Right = 1,
}

/// The effect of one trigger.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Trigger {
    /// The trigger moves freely.
    #[default]
    Off,
    /// It pushes back, by zone.
    Resistance([u8; ZONES]),
    /// It pushes back from zone `start` (2 to 7) and gives way at `end`
    /// (after `start`, up to 8), like a gun's trigger.
    Weapon { start: u8, end: u8, strength: u8 },
    /// It shakes at `hz`, by zone.
    Vibration { hz: u8, zones: [u8; ZONES] },
}

impl Trigger {
    /// The same effect with every value in the range the pad takes; an
    /// effect that would do nothing is [`Trigger::Off`].
    pub fn tidy(self) -> Trigger {
        let zones = |zones: [u8; ZONES]| zones.map(|strength| strength.min(STRONGEST));
        match self {
            Trigger::Off => Trigger::Off,
            Trigger::Resistance(z) if z == [0; ZONES] => Trigger::Off,
            Trigger::Resistance(z) => Trigger::Resistance(zones(z)),
            Trigger::Weapon { strength: 0, .. } => Trigger::Off,
            Trigger::Weapon { start, end, strength } => {
                let start = start.clamp(2, 7);
                Trigger::Weapon { start, end: end.clamp(start + 1, 8), strength: strength.min(STRONGEST) }
            }
            Trigger::Vibration { hz, zones: z } if hz == 0 || z == [0; ZONES] => Trigger::Off,
            Trigger::Vibration { hz, zones: z } => Trigger::Vibration { hz, zones: zones(z) },
        }
    }

    /// How hard a trigger motor shakes for this effect, of [`u16::MAX`]: the
    /// strongest zone of a vibration. Nothing for the other effects, which a
    /// motor cannot do.
    pub fn shake(self) -> u16 {
        match self.tidy() {
            Trigger::Vibration { zones, .. } => {
                let strongest = zones.into_iter().max().unwrap_or(0);
                (u32::from(strongest) * u32::from(u16::MAX) / u32::from(STRONGEST)) as u16
            }
            _ => 0,
        }
    }

    /// In one word, for a mailbox: the form in the low two bits, then four
    /// bits a zone, then the hertz. Only a tidy effect comes back the same.
    pub(crate) fn packed(self) -> u64 {
        let nibbles = |zones: [u8; ZONES]| {
            zones.iter().enumerate().fold(0u64, |all, (zone, &strength)| all | u64::from(strength & 0xF) << (2 + 4 * zone))
        };
        match self {
            Trigger::Off => 0,
            Trigger::Resistance(zones) => 1 | nibbles(zones),
            Trigger::Weapon { start, end, strength } => {
                2 | u64::from(start & 0xF) << 2 | u64::from(end & 0xF) << 6 | u64::from(strength & 0xF) << 10
            }
            Trigger::Vibration { hz, zones } => 3 | nibbles(zones) | u64::from(hz) << 42,
        }
    }

    pub(crate) fn unpacked(packed: u64) -> Trigger {
        let nibble = |at: usize| (packed >> at & 0xF) as u8;
        let zones = || std::array::from_fn(|zone| nibble(2 + 4 * zone));
        match packed & 3 {
            1 => Trigger::Resistance(zones()),
            2 => Trigger::Weapon { start: nibble(2), end: nibble(6), strength: nibble(10) },
            3 => Trigger::Vibration { hz: (packed >> 42) as u8, zones: zones() },
            _ => Trigger::Off,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_effect_is_brought_into_the_pads_ranges_and_nothing_is_off() {
        assert_eq!(Trigger::Resistance([0; ZONES]).tidy(), Trigger::Off);
        assert_eq!(Trigger::Resistance([9; ZONES]).tidy(), Trigger::Resistance([8; ZONES]));
        assert_eq!(Trigger::Weapon { start: 0, end: 0, strength: 20 }.tidy(), Trigger::Weapon { start: 2, end: 3, strength: 8 });
        assert_eq!(Trigger::Weapon { start: 9, end: 9, strength: 1 }.tidy(), Trigger::Weapon { start: 7, end: 8, strength: 1 });
        assert_eq!(Trigger::Weapon { start: 2, end: 6, strength: 0 }.tidy(), Trigger::Off);
        assert_eq!(Trigger::Vibration { hz: 0, zones: [8; ZONES] }.tidy(), Trigger::Off);
        assert_eq!(Trigger::Vibration { hz: 30, zones: [0; ZONES] }.tidy(), Trigger::Off);
    }

    #[test]
    fn a_tidy_effect_comes_back_from_its_word() {
        let mut zones = [0; ZONES];
        zones[7] = 2;
        zones[9] = 8;
        for effect in [
            Trigger::Off,
            Trigger::Resistance(zones),
            Trigger::Resistance([8; ZONES]),
            Trigger::Weapon { start: 2, end: 6, strength: 8 },
            Trigger::Weapon { start: 7, end: 8, strength: 1 },
            Trigger::Vibration { hz: 255, zones },
            Trigger::Vibration { hz: 1, zones: [8; ZONES] },
        ] {
            assert_eq!(Trigger::unpacked(effect.packed()), effect);
        }
    }

    #[test]
    fn only_a_vibration_shakes_a_trigger_motor() {
        let mut zones = [0; ZONES];
        zones[3] = 4;
        assert_eq!(Trigger::Vibration { hz: 40, zones }.shake(), u16::MAX / 2);
        assert_eq!(Trigger::Vibration { hz: 40, zones: [8; ZONES] }.shake(), u16::MAX);
        assert_eq!(Trigger::Resistance([8; ZONES]).shake(), 0);
        assert_eq!(Trigger::Weapon { start: 2, end: 6, strength: 8 }.shake(), 0);
        assert_eq!(Trigger::Off.shake(), 0);
    }
}
