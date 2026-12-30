//! One effect object of the title into a plain order for a pad. The kinds
//! and what their bytes mean are in the contract; nothing here touches the
//! title or a pad.

use enginehook_contract::refusal::Refusal;
use enginehook_pads::trigger::{Side, Trigger, ZONES};

pub(super) const UNKNOWN_KIND: Refusal = Refusal::new("pad-effects-unknown-kind");
pub(super) const UNKNOWN_TARGET: Refusal = Refusal::new("pad-effects-unknown-target");

/// The targets of an effect: the two grip motors, the two triggers, the light.
const LEFT_TRIGGER: u32 = 2;
const RIGHT_TRIGGER: u32 = 3;
const LIGHT: u32 = 4;

/// What an effect object asks of a pad.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Order {
    /// For a grip motor: the title's own pad code does it.
    Motor,
    /// The light's colour; `None`: the pad's usual light again.
    Light(Option<[u8; 3]>),
    Trigger(Side, Trigger),
}

/// How many bytes of values an object of `kind` has from its `+0x10`, as
/// its constructor writes them; 0 for a kind without values or not known.
pub(super) fn values(kind: i32) -> usize {
    match kind {
        1 | 8 => 4,
        3 => 2,
        4 | 5 => 3,
        7 => 10,
        9 => 11,
        _ => 0,
    }
}

/// The order of an object of `kind` for `target` with the values `v`
/// ([`values`] bytes of them).
pub(super) fn decode(kind: i32, target: u32, v: &[u8]) -> Result<Order, Refusal> {
    let side = match target {
        0 | 1 => return Ok(Order::Motor),
        LIGHT => {
            return match kind {
                1 => Ok(Order::Light(Some([v[0], v[1], v[2]]))),
                2 => Ok(Order::Light(None)),
                _ => Err(UNKNOWN_KIND),
            };
        }
        LEFT_TRIGGER => Side::Left,
        RIGHT_TRIGGER => Side::Right,
        _ => return Err(UNKNOWN_TARGET),
    };
    let from = |zone: u8, strength: u8| {
        let mut zones = [0; ZONES];
        zones.iter_mut().skip(usize::from(zone)).for_each(|z| *z = strength);
        zones
    };
    let effect = match kind {
        2 => Trigger::Off,
        // Resistance from a zone on.
        3 => Trigger::Resistance(from(v[0], v[1])),
        4 => Trigger::Weapon { start: v[0], end: v[1], strength: v[2] },
        // Vibration from a zone on: zone, strength, hertz.
        5 => Trigger::Vibration { hz: v[2], zones: from(v[0], v[1]) },
        7 => Trigger::Resistance(v[..ZONES].try_into().map_err(|_| UNKNOWN_KIND)?),
        8 => Trigger::Resistance(slope(v[0], v[1], v[2], v[3])),
        // Hertz, then a strength for each zone.
        9 => Trigger::Vibration { hz: v[0], zones: v[1..=ZONES].try_into().map_err(|_| UNKNOWN_KIND)? },
        _ => return Err(UNKNOWN_KIND),
    };
    Ok(Order::Trigger(side, effect.tidy()))
}

/// Resistance that goes evenly from `first` at zone `start` to `last` at
/// zone `end`, and stays at `last` after it.
fn slope(start: u8, end: u8, first: u8, last: u8) -> [u8; ZONES] {
    let start = start.min(8);
    let end = end.clamp(start + 1, 9);
    let step = (f32::from(last) - f32::from(first)) / f32::from(end - start);
    std::array::from_fn(|zone| {
        let zone = zone as u8;
        match zone {
            z if z < start => 0,
            z if z <= end => (f32::from(first) + step * f32::from(z - start)).round() as u8,
            _ => last,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_light_is_a_colour_or_given_back() {
        assert_eq!(decode(1, 4, &[0xFF, 0x10, 0x20, 0xFF]), Ok(Order::Light(Some([0xFF, 0x10, 0x20]))));
        assert_eq!(decode(2, 4, &[]), Ok(Order::Light(None)));
        assert_eq!(decode(3, 4, &[1, 2]), Err(UNKNOWN_KIND));
    }

    #[test]
    fn the_grip_motors_are_left_to_the_title() {
        for kind in [0, 2, 10] {
            assert_eq!(decode(kind, 0, &[]), Ok(Order::Motor));
            assert_eq!(decode(kind, 1, &[]), Ok(Order::Motor));
        }
    }

    #[test]
    fn each_trigger_kind_is_its_effect_on_its_side() {
        let trigger = |kind, target, v: &[u8]| decode(kind, target, v);
        assert_eq!(trigger(2, 2, &[]), Ok(Order::Trigger(Side::Left, Trigger::Off)));
        assert_eq!(
            trigger(3, 3, &[5, 3]),
            Ok(Order::Trigger(Side::Right, Trigger::Resistance([0, 0, 0, 0, 0, 3, 3, 3, 3, 3])))
        );
        assert_eq!(
            trigger(4, 3, &[2, 6, 8]),
            Ok(Order::Trigger(Side::Right, Trigger::Weapon { start: 2, end: 6, strength: 8 }))
        );
        assert_eq!(
            trigger(5, 2, &[8, 4, 30]),
            Ok(Order::Trigger(Side::Left, Trigger::Vibration { hz: 30, zones: [0, 0, 0, 0, 0, 0, 0, 0, 4, 4] }))
        );
        assert_eq!(
            trigger(7, 2, &[0, 0, 0, 0, 0, 0, 2, 3, 2, 2]),
            Ok(Order::Trigger(Side::Left, Trigger::Resistance([0, 0, 0, 0, 0, 0, 2, 3, 2, 2])))
        );
        assert_eq!(
            trigger(9, 3, &[40, 0, 0, 0, 0, 0, 0, 0, 2, 8, 0]),
            Ok(Order::Trigger(Side::Right, Trigger::Vibration { hz: 40, zones: [0, 0, 0, 0, 0, 0, 0, 2, 8, 0] }))
        );
        // An effect that does nothing frees the trigger.
        assert_eq!(trigger(4, 3, &[2, 6, 0]), Ok(Order::Trigger(Side::Right, Trigger::Off)));
        assert_eq!(trigger(9, 3, &[0; 11]), Ok(Order::Trigger(Side::Right, Trigger::Off)));
    }

    #[test]
    fn a_slope_rises_evenly_and_holds_its_end() {
        assert_eq!(slope(0, 7, 1, 8), [1, 2, 3, 4, 5, 6, 7, 8, 8, 8]);
        assert_eq!(slope(4, 6, 8, 2), [0, 0, 0, 0, 8, 5, 2, 2, 2, 2]);
        // Out of range: brought in, never a division by nothing.
        assert_eq!(slope(9, 0, 3, 3), [0, 0, 0, 0, 0, 0, 0, 0, 3, 3]);
        assert_eq!(decode(8, 2, &[0, 7, 1, 8]), Ok(Order::Trigger(Side::Left, Trigger::Resistance([1, 2, 3, 4, 5, 6, 7, 8, 8, 8]))));
    }

    #[test]
    fn what_is_not_known_is_refused_by_name() {
        assert_eq!(decode(6, 2, &[]), Err(UNKNOWN_KIND));
        assert_eq!(decode(10, 3, &[]), Err(UNKNOWN_KIND));
        assert_eq!(decode(4, 5, &[2, 6, 8]), Err(UNKNOWN_TARGET));
        assert_eq!(decode(1, 9, &[0; 4]), Err(UNKNOWN_TARGET));
    }

    #[test]
    fn every_kind_reads_no_more_than_its_values() {
        for kind in 0..=10 {
            for target in 0..=5 {
                let _ = decode(kind, target, &vec![1; values(kind)]);
            }
        }
    }
}
