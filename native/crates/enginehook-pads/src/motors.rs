//! The four rumble motors the title sets on a pad: the two in the grips and
//! the two in the triggers.

/// One request of the title, each motor from 0 to `u16::MAX`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Motors {
    /// The heavy motor in the left grip.
    pub low: u16,
    /// The light motor in the right grip.
    pub high: u16,
    /// The motor in the left trigger.
    pub left: u16,
    /// The motor in the right trigger.
    pub right: u16,
}

impl Motors {
    pub const OFF: Motors = Motors { low: 0, high: 0, left: 0, right: 0 };

    /// The title's four levels (0.0 to 1.0) in its order: low, high, left
    /// trigger, right trigger. `triggers` off: the trigger motors stay still.
    pub fn of(levels: [f32; 4], triggers: bool) -> Motors {
        let speed = |level: f32| (level.clamp(0.0, 1.0) * f32::from(u16::MAX)) as u16;
        let [low, high, left, right] = levels.map(speed);
        if triggers { Motors { low, high, left, right } } else { Motors { low, high, ..Motors::OFF } }
    }

    pub fn packed(self) -> u64 {
        u64::from(self.low) | u64::from(self.high) << 16 | u64::from(self.left) << 32 | u64::from(self.right) << 48
    }

    pub fn unpacked(packed: u64) -> Motors {
        Motors { low: packed as u16, high: (packed >> 16) as u16, left: (packed >> 32) as u16, right: (packed >> 48) as u16 }
    }

    pub fn triggers(self) -> bool {
        self.left != 0 || self.right != 0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_titles_four_levels_keep_their_motor() {
        let motors = Motors::of([1.0, 0.5, 0.25, 2.0], true);
        assert_eq!(motors, Motors { low: u16::MAX, high: 32767, left: 16383, right: u16::MAX });
        assert_eq!(Motors::unpacked(motors.packed()), motors);
        assert_eq!(Motors::of([f32::NAN, -1.0, 0.0, 0.0], true), Motors::OFF);
        assert!(motors.triggers() && !Motors { low: 9, high: 9, ..Motors::OFF }.triggers());
    }

    #[test]
    fn the_trigger_motors_can_be_turned_off() {
        assert_eq!(Motors::of([1.0; 4], false), Motors { low: u16::MAX, high: u16::MAX, left: 0, right: 0 });
    }
}
