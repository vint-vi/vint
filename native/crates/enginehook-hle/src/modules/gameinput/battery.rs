//! The pads' batteries on the title's side: how often the poll looks at
//! them, and the answer to the title's question.

pub(super) use enginehook_pads::battery::{Battery, Charge};

use super::iface_device::BatteryState;

const _: () = assert!(enginehook_pads::PADS == super::PADS);


/// Polls between two looks at the batteries: about four seconds. A level
/// changes over minutes.
pub(super) const EVERY: u32 = 512;

/// What the title is told. A pad says a share, not watt-hours: the full
/// charge is 1 and the rest is the share of it, so their ratio is true and
/// neither alone is a measure. No rate is known.
pub(super) fn answer(battery: Option<Battery>) -> BatteryState {
    const UNKNOWN: i32 = -1;
    const DISCHARGING: i32 = 1;
    const IDLE: i32 = 2;
    const CHARGING: i32 = 3;
    let (remaining, full, status) = match battery {
        None => (0.0, 0.0, UNKNOWN),
        Some(Battery { percent, charge }) => (
            f32::from(percent) / 100.0,
            1.0,
            match charge {
                Charge::Discharging => DISCHARGING,
                Charge::Charging => CHARGING,
                Charge::Full => IDLE,
            },
        ),
    };
    BatteryState {
        charge_rate: 0.0,
        max_charge_rate: 0.0,
        remaining_capacity: remaining,
        full_charge_capacity: full,
        status,
    }
}

#[cfg(test)]
mod tests {
    use super::*;


    fn some(percent: u8, charge: Charge) -> Option<Battery> {
        Some(Battery { percent, charge })
    }

    #[test]
    fn the_poll_notes_a_pads_battery_for_the_title_and_forgets_it_with_the_pad() {
        use std::sync::atomic::Ordering;
        let (hub, host) = super::super::tests::fake();
        let asked = |index: usize| {
            let mut out = answer(None);
            super::super::iface_device::battery_state(&hub.devices[index], &mut out);
            (out.remaining_capacity, out.status)
        };
        {
            let mut host = host.lock().unwrap();
            host.pads[3] = Some(Default::default());
            host.battery[3] = some(45, Charge::Charging);
        }
        hub.poll();
        assert_eq!(asked(3), (0.45, 3));
        assert_eq!(asked(2), (0.0, -1), "another pad says nothing");
        assert_eq!(asked(super::super::FALLBACK), (0.0, -1), "the one pad is not in use");
        // Not asked again before its time.
        host.lock().unwrap().battery[3] = some(55, Charge::Charging);
        hub.poll();
        assert_eq!(asked(3), (0.45, 3));
        hub.battery_polls.store(0, Ordering::Relaxed);
        hub.poll();
        assert_eq!(asked(3), (0.55, 3), "asked again when its time has come");
        host.lock().unwrap().pads[3] = None;
        hub.poll();
        assert_eq!(asked(3), (0.0, -1), "gone with the pad, at once");
    }

    #[test]
    fn the_title_is_told_the_share_and_the_state_or_that_nothing_is_known() {
        let told = |battery| {
            let a = answer(battery);
            (a.remaining_capacity, a.full_charge_capacity, a.status, a.charge_rate, a.max_charge_rate)
        };
        assert_eq!(told(None), (0.0, 0.0, -1, 0.0, 0.0));
        assert_eq!(told(some(45, Charge::Discharging)), (0.45, 1.0, 1, 0.0, 0.0));
        assert_eq!(told(some(100, Charge::Full)), (1.0, 1.0, 2, 0.0, 0.0));
        assert_eq!(told(some(5, Charge::Charging)), (0.05, 1.0, 3, 0.0, 0.0));
    }
}
