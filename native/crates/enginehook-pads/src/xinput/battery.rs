//! The battery of an XInput pad, as its driver says it.

use crate::battery::{Battery, Charge};

/// XInput's battery kind and level: four steps, and only for a pad that
/// runs on batteries (alkaline 2, rechargeable 3).
pub(super) fn steps(kind: u8, level: u8) -> Option<Battery> {
    let percent = match (kind, level) {
        (2 | 3, 0) => 5,
        (2 | 3, 1) => 30,
        (2 | 3, 2) => 65,
        (2 | 3, 3) => 100,
        _ => return None,
    };
    Some(Battery { percent, charge: Charge::Discharging })
}

/// Asks the pad's driver; on the poll thread, every [`EVERY`] polls.
#[cfg(windows)]
pub(crate) fn xinput(slot: usize) -> Option<Battery> {
    use windows_sys::Win32::UI::Input::XboxController::{
        BATTERY_DEVTYPE_GAMEPAD, XINPUT_BATTERY_INFORMATION, XInputGetBatteryInformation,
    };
    let mut info = XINPUT_BATTERY_INFORMATION::default();
    // SAFETY: a slot number and a live out value.
    let refused = unsafe { XInputGetBatteryInformation(slot as u32, BATTERY_DEVTYPE_GAMEPAD, &mut info) };
    (refused == 0).then(|| steps(info.BatteryType as u8, info.BatteryLevel as u8)).flatten()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn some(percent: u8, charge: Charge) -> Option<Battery> {
        Some(Battery { percent, charge })
    }

    #[test]
    fn the_drivers_four_steps_count_only_for_a_pad_on_batteries() {
        assert_eq!(steps(2, 0), some(5, Charge::Discharging));
        assert_eq!(steps(3, 2), some(65, Charge::Discharging));
        assert_eq!(steps(3, 3), some(100, Charge::Discharging));
        // Not connected, on a cable, unknown.
        for kind in [0, 1, 0xFF] {
            assert_eq!(steps(kind, 3), None);
        }
    }

}
