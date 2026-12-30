//! The pads' batteries as their readers last saw them. The input poll
//! writes a level when it changes; the title's battery question and the
//! performance panel read it. One atomic each way, no lock, no system call.

use std::sync::atomic::{AtomicU32, Ordering};

use crate::PADS;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Charge {
    Discharging,
    Charging,
    /// On a cable and full.
    Full,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Battery {
    /// 0 to 100, as fine as the pad says it (some say four steps).
    pub percent: u8,
    pub charge: Charge,
}

impl Battery {
    /// Not 0, which is "not known".
    #[must_use]
    pub const fn packed(self) -> u32 {
        0x1_0000 | (self.charge as u32) << 8 | self.percent as u32
    }

    #[must_use]
    pub const fn unpacked(packed: u32) -> Option<Self> {
        let charge = match packed >> 8 {
            0x100 => Charge::Discharging,
            0x101 => Charge::Charging,
            0x102 => Charge::Full,
            _ => return None,
        };
        Some(Self { percent: packed as u8, charge })
    }
}

static LEVELS: [AtomicU32; PADS] = [const { AtomicU32::new(0) }; PADS];

/// The battery of the pad in `slot`, or that nothing is known of it.
pub fn set(slot: usize, battery: Option<Battery>) {
    if let Some(level) = LEVELS.get(slot) {
        level.store(battery.map_or(0, Battery::packed), Ordering::Relaxed);
    }
}

#[must_use]
pub fn of(slot: usize) -> Option<Battery> {
    Battery::unpacked(LEVELS.get(slot)?.load(Ordering::Relaxed))
}

/// The first pad that says its battery, by slot.
#[must_use]
pub fn first() -> Option<Battery> {
    (0..PADS).find_map(of)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_level_comes_back_as_it_was_stored_and_nothing_as_nothing() {
        for charge in [Charge::Discharging, Charge::Charging, Charge::Full] {
            for percent in [0, 5, 100] {
                let battery = Battery { percent, charge };
                assert_eq!(Battery::unpacked(battery.packed()), Some(battery));
            }
        }
        assert_eq!(Battery::unpacked(0), None);
        assert_eq!(of(PADS), None);
        set(PADS, Some(Battery { percent: 1, charge: Charge::Full }));
    }
}
