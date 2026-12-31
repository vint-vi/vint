//! The player's pad options. Each is an environment value the launcher
//! writes; each is read once, here, the first time somebody asks.

use std::sync::LazyLock;

use crate::trigger::Trigger;

/// VINT, 2026-12-31. The named levels are exact thirds, as in the standard
/// renderer. Keep the original orders in the mailbox for all other pads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Strength {
    Strong,
    Medium,
    Weak,
    Percent(u8),
    Off,
}

impl Strength {
    pub(crate) fn configured() -> Self {
        static CHOICE: LazyLock<Strength> = LazyLock::new(|| {
            const VINT_DS_TRIGGER_STRENGTH: &str = "VINT_DS_TRIGGER_STRENGTH";
            Strength::parse(&std::env::var(VINT_DS_TRIGGER_STRENGTH).unwrap_or_default())
        });
        *CHOICE
    }

    fn parse(value: &str) -> Self {
        match value.trim().to_ascii_lowercase().as_str() {
            "off" | "false" | "none" => Self::Off,
            "weak" | "low" => Self::Weak,
            "medium" | "mid" => Self::Medium,
            s => match s.parse::<u8>() {
                Ok(0) => Self::Off,
                Ok(p @ 1..=99) => Self::Percent(p),
                _ => Self::Strong,
            },
        }
    }

    pub(crate) fn apply(self, effect: Trigger) -> Trigger {
        let (mul, div): (u16, u16) = match self {
            Self::Strong => return effect,
            Self::Off => return Trigger::Off,
            Self::Medium => (2, 3),
            Self::Weak => (1, 3),
            Self::Percent(p) => (u16::from(p), 100),
        };
        let scale = |n: u8| {
            if n == 0 { 0 } else { ((u16::from(n) * mul + div / 2) / div).max(1) as u8 }
        };
        match effect {
            Trigger::Off => Trigger::Off,
            Trigger::Resistance(zones) => Trigger::Resistance(zones.map(scale)),
            Trigger::Vibration { hz, zones } => Trigger::Vibration { hz, zones: zones.map(scale) },
            Trigger::Weapon { start, end, strength } => Trigger::Weapon { start, end, strength: scale(strength) },
        }
    }
}

/// Which PlayStation pads are read (`ENGINEHOOK_DUALSENSE`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// None (`0`).
    Off,
    /// Only while XInput has no pad: a remapper's pad wins (no value).
    Auto,
    /// Beside the XInput pads (`1`).
    Both,
}

pub(crate) fn sony() -> Mode {
    static MODE: LazyLock<Mode> = LazyLock::new(|| match std::env::var("ENGINEHOOK_DUALSENSE").as_deref() {
        Ok("0") => Mode::Off,
        Ok("1") => Mode::Both,
        _ => Mode::Auto,
    });
    *MODE
}

/// Any other HID pad is read, unless `ENGINEHOOK_GENERIC_PADS=0`.
pub(crate) fn generic() -> bool {
    static ON: LazyLock<bool> =
        LazyLock::new(|| std::env::var_os("ENGINEHOOK_GENERIC_PADS").is_none_or(|v| v != "0"));
    *ON
}

/// The pads with a reader of their own (Stadia), unless `ENGINEHOOK_HID_PADS=0`.
pub(crate) fn own_readers() -> bool {
    static ON: LazyLock<bool> = LazyLock::new(|| std::env::var_os("ENGINEHOOK_HID_PADS").is_none_or(|v| v != "0"));
    *ON
}

/// `ENGINEHOOK_PAD_BUTTONS`: the player's own button numbers for a generic pad.
pub(crate) fn buttons() -> Option<&'static str> {
    static TEXT: LazyLock<Option<String>> =
        LazyLock::new(|| std::env::var("ENGINEHOOK_PAD_BUTTONS").ok().filter(|t| !t.trim().is_empty()));
    TEXT.as_deref()
}

/// Whether the trigger motors are used: on unless the player turned them off.
pub fn trigger_motors() -> bool {
    static ON: LazyLock<bool> =
        LazyLock::new(|| trigger_motors_wanted(std::env::var("ENGINEHOOK_PAD_TRIGGER_MOTORS").ok().as_deref()));
    *ON
}

/// `ENGINEHOOK_PAD_TRIGGER_MOTORS=0` leaves the trigger motors alone (pure).
fn trigger_motors_wanted(value: Option<&str>) -> bool {
    value.is_none_or(|value| value.trim() != "0")
}

/// The light bar when the player chose none: the blue the pads' makers give
/// the first player, at half strength.
pub(crate) const LIGHT: [u8; 3] = [0x00, 0x00, 0x80];

/// The light bar the player chose; `None`: the pad's own light stays.
pub(crate) fn light() -> Option<[u8; 3]> {
    static CHOSEN: LazyLock<Option<[u8; 3]>> =
        LazyLock::new(|| light_wanted(std::env::var("ENGINEHOOK_PAD_LIGHT").ok().as_deref()));
    *CHOSEN
}

/// `ENGINEHOOK_PAD_LIGHT` (pure): `0` or `off` leaves the pad's own light,
/// six hexadecimal digits are red, green and blue, anything else and no value
/// are [`LIGHT`].
fn light_wanted(value: Option<&str>) -> Option<[u8; 3]> {
    let Some(value) = value.map(str::trim) else { return Some(LIGHT) };
    if value == "0" || value.eq_ignore_ascii_case("off") {
        return None;
    }
    let digits = value.len() == 6 && value.bytes().all(|b| b.is_ascii_hexdigit());
    let colour = u32::from_str_radix(value, 16).ok().filter(|_| digits);
    Some(colour.map_or(LIGHT, |rgb| [(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8]))
}

/// Whether trigger effects (resistance, a gun's trigger, vibration by zone)
/// are done: on unless `ENGINEHOOK_PAD_TRIGGER_EFFECTS` is `0` or `off`.
pub(crate) fn trigger_effects() -> bool {
    static ON: LazyLock<bool> =
        LazyLock::new(|| unless_off(std::env::var("ENGINEHOOK_PAD_TRIGGER_EFFECTS").ok().as_deref()));
    *ON
}

/// On, unless the value is `0` or `off` (pure).
fn unless_off(value: Option<&str>) -> bool {
    !matches!(value.map(str::trim), Some("0" | "off"))
}

/// Whether the title's own lights are shown on the light bar: on unless
/// `ENGINEHOOK_PAD_TITLE_LIGHT` is `0` or `off`. With the light bar off
/// ([`light`] is `None`) they are not shown either.
pub(crate) fn title_light() -> bool {
    static ON: LazyLock<bool> =
        LazyLock::new(|| unless_off(std::env::var("ENGINEHOOK_PAD_TITLE_LIGHT").ok().as_deref()));
    *ON
}

/// `ENGINEHOOK_PAD_TOUCHPAD=0` leaves the touchpad to its click alone.
pub(crate) fn touchpad() -> bool {
    static ON: LazyLock<bool> =
        LazyLock::new(|| unless_off(std::env::var("ENGINEHOOK_PAD_TOUCHPAD").ok().as_deref()));
    *ON
}


/// `ENGINEHOOK_GAMEPAD_SHIM=1`: XInput pads are read through Microsoft
/// GameInput's own XInput.
pub fn shim() -> bool {
    static ON: LazyLock<bool> = LazyLock::new(|| std::env::var_os("ENGINEHOOK_GAMEPAD_SHIM").is_some_and(|v| v == "1"));
    *ON
}

/// `ENGINEHOOK_GAMEPAD_LOG=1`: one line for each XInput slot's first answer.
pub(crate) fn xinput_log() -> bool {
    static ON: LazyLock<bool> = LazyLock::new(|| std::env::var_os("ENGINEHOOK_GAMEPAD_LOG").is_some_and(|v| v == "1"));
    *ON
}

/// `ENGINEHOOK_PAD_LOG`: what a pad with a reader of its own sends.
pub(crate) fn reports_log() -> bool {
    static ON: LazyLock<bool> = LazyLock::new(|| std::env::var_os("ENGINEHOOK_PAD_LOG").is_some_and(|v| v != "0"));
    *ON
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strength_preserves_active_zones_frequency_and_weapon_travel() {
        let input = [0, 1, 2, 3, 4, 5, 6, 7, 8, 0];
        for (value, zones) in [
            ("Strong", input),
            ("Medium", [0, 1, 1, 2, 3, 3, 4, 5, 5, 0]),
            ("Weak", [0, 1, 1, 1, 1, 2, 2, 2, 3, 0]),
            ("45", [0, 1, 1, 1, 2, 2, 3, 3, 4, 0]),
            ("1", [0, 1, 1, 1, 1, 1, 1, 1, 1, 0]),
            ("Off", [0; 10]),
        ] {
            let strength = Strength::parse(value);
            for (effect, expected) in [
                (Trigger::Off, Trigger::Off),
                (Trigger::Resistance(input), Trigger::Resistance(zones)),
                (Trigger::Vibration { hz: 84, zones: input }, Trigger::Vibration { hz: 84, zones }),
                (Trigger::Weapon { start: 3, end: 6, strength: 8 },
                 Trigger::Weapon { start: 3, end: 6, strength: zones[8] }),
            ] {
                assert_eq!(strength.apply(effect), expected.tidy(), "{value} {effect:?}");
            }
        }
        assert_eq!(Strength::parse(""), Strength::Strong);
        assert_eq!(Strength::parse("0"), Strength::Off);
    }

    #[test]
    fn the_trigger_motors_can_be_turned_off() {
        assert!(trigger_motors_wanted(None) && trigger_motors_wanted(Some("1")) && !trigger_motors_wanted(Some(" 0 ")));
    }

    #[test]
    fn the_light_is_a_colour_a_default_or_the_pads_own() {
        assert_eq!(light_wanted(None), Some(LIGHT));
        assert_eq!(light_wanted(Some("0")), None);
        assert_eq!(light_wanted(Some(" Off ")), None);
        assert_eq!(light_wanted(Some("ff8000")), Some([0xFF, 0x80, 0x00]));
        assert_eq!(light_wanted(Some("000000")), Some([0, 0, 0]), "dark is a colour too");
        for wrong in ["", "ff80", "ff80001", "red", "+f8000", "0x8000"] {
            assert_eq!(light_wanted(Some(wrong)), Some(LIGHT), "{wrong}");
        }
    }

    #[test]
    fn the_titles_lights_the_trigger_effects_and_the_touchpad_can_be_turned_off() {
        assert!(unless_off(None) && unless_off(Some("1")) && unless_off(Some("")));
        assert!(!unless_off(Some("0")) && !unless_off(Some(" off ")));
    }
}
