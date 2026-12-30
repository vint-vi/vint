//! The battery in a PlayStation pad's input report.
//!
//! The report bytes are those Linux's `hid-playstation.c` reads
//! (`dualsense_parse_report`, `dualshock4_parse_report`); facts only.

use super::Sony;
use crate::battery::{Battery, Charge};

/// The battery in a full input report of a PlayStation pad. The short
/// report a pad sends on Bluetooth before it is asked for the full ones
/// does not hold it; a state the pad calls an error is not a level.
pub(super) fn sony(pad: Sony, report: &[u8], bluetooth: bool) -> Option<Battery> {
    let at = match (pad, report.first()?, bluetooth) {
        (Sony::DualSense, 0x01, false) => 53,
        (Sony::DualSense, 0x31, true) => 54,
        (Sony::DualShock4, 0x01, false) => 30,
        (Sony::DualShock4, 0x11, _) => 32,
        _ => return None,
    };
    let status = *report.get(at)?;
    let level = status & 0x0F;
    let percent = (level * 10 + 5).min(100);
    let (percent, charge) = match pad {
        Sony::DualSense => match status >> 4 {
            0 => (percent, Charge::Discharging),
            1 => (percent, Charge::Charging),
            2 => (100, Charge::Full),
            _ => return None,
        },
        // Bit 0x10: a cable is in.
        Sony::DualShock4 => match (status & 0x10 != 0, level) {
            (false, _) => (percent, Charge::Discharging),
            (true, ..=9) => (percent, Charge::Charging),
            (true, 10) => (100, Charge::Charging),
            (true, 11) => (100, Charge::Full),
            (true, _) => return None,
        },
    };
    Some(Battery { percent, charge })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn report(id: u8, length: usize, at: usize, status: u8) -> Vec<u8> {
        let mut report = vec![0; length];
        (report[0], report[at]) = (id, status);
        report
    }

    fn some(percent: u8, charge: Charge) -> Option<Battery> {
        Some(Battery { percent, charge })
    }

    #[test]
    fn a_dualsense_says_its_level_in_tenths_and_whether_it_charges() {
        let usb = |status| sony(Sony::DualSense, &report(0x01, 64, 53, status), false);
        assert_eq!(usb(0x00), some(5, Charge::Discharging));
        assert_eq!(usb(0x07), some(75, Charge::Discharging));
        assert_eq!(usb(0x0A), some(100, Charge::Discharging));
        assert_eq!(usb(0x13), some(35, Charge::Charging));
        assert_eq!(usb(0x2A), some(100, Charge::Full));
        // Voltage or temperature out of range, and a charging error.
        for wrong in [0xA5, 0xB5, 0xF5] {
            assert_eq!(usb(wrong), None);
        }
        // Bluetooth: one byte further in.
        assert_eq!(sony(Sony::DualSense, &report(0x31, 78, 54, 0x14), true), some(45, Charge::Charging));
        // The short Bluetooth report holds no battery, and neither does a cut one.
        assert_eq!(sony(Sony::DualSense, &report(0x01, 10, 5, 0x14), true), None);
        assert_eq!(sony(Sony::DualSense, &report(0x01, 53, 52, 0), false), None);
    }

    #[test]
    fn a_dualshock_4_says_its_level_and_its_cable() {
        let usb = |status| sony(Sony::DualShock4, &report(0x01, 64, 30, status), false);
        assert_eq!(usb(0x04), some(45, Charge::Discharging));
        assert_eq!(usb(0x0A), some(100, Charge::Discharging));
        assert_eq!(usb(0x14), some(45, Charge::Charging));
        assert_eq!(usb(0x1A), some(100, Charge::Charging));
        assert_eq!(usb(0x1B), some(100, Charge::Full));
        assert_eq!(usb(0x1F), None);
        assert_eq!(sony(Sony::DualShock4, &report(0x11, 78, 32, 0x08), true), some(85, Charge::Discharging));
        assert_eq!(sony(Sony::DualShock4, &report(0x01, 10, 5, 0x08), true), None);
    }
}
