//! The keys in a text that names a control with a key of its own: a hint said
//! E for the change of the character and M for the special ability, the keys
//! of their buttons, which leave these two out.

use enginehook_keys::bindings::{Action, Bindings, Keys, MOUSE_MOVES, Meant, NO_PICTURE};

use super::*;

const ALT: u8 = 0x12;
const CTRL: u8 = 0x11;
const TAB: u8 = 0x09;
const RIGHT_KEY: u8 = 0x27;
const CAPS_LOCK: u8 = 0x14;
const MOUSE4: u8 = 5;

const SEATS: [VehicleSeat; 5] = [
    VehicleSeat::None,
    VehicleSeat::Driver,
    VehicleSeat::BoatDriver,
    VehicleSeat::Passenger,
    VehicleSeat::AircraftPilot,
];

fn sits(seat: VehicleSeat) -> Doing {
    Doing { seat, ..Default::default() }
}

fn named(b: &Bindings, situations: &[Doing], control: &str, button: PadControl) -> Vec<u8> {
    let mut pictured = Pictured::default();
    for &doing in situations {
        pictured.take(b, doing);
    }
    let keys = &pictured.keys[Meant::of(control.as_bytes()) as usize];
    keys.iter().find(|(c, _)| *c == button).map(|(_, keys)| keys.clone()).unwrap_or_default()
}

/// Read in `seat`, with a wheel open there, and on a page opened there.
fn read_in(seat: VehicleSeat) -> [Vec<Doing>; 3] {
    let there = sits(seat);
    let page = Doing { menu: true, ..Default::default() };
    [vec![there], vec![there, Doing { wheel: true, ..there }], vec![there, page]]
}

#[test]
fn a_text_names_the_key_that_does_the_control_not_the_one_of_its_button() {
    use PadControl as C;
    let b = Bindings::default();
    for (control, button, first, name) in [
        ("INPUT_SHOW_SWITCH_CHARACTER", C::Right, ALT, SWITCH_CHARACTER),
        ("INPUT_SPECIAL_ABILITY|UrgentPulse", C::View, CAPS_LOCK, SPECIAL_ABILITY),
        ("INPUT_SPECIAL_ABILITY", C::LeftStick, CAPS_LOCK, SPECIAL_ABILITY),
        ("INPUT_OPEN_WHEEL_MENU~ to open", C::LeftShoulder, TAB, OPEN_WHEEL),
        ("INPUT_QUICK_THROW_AIM", C::RightShoulder, b'G', QUICK_THROW_AIM),
        ("INPUT_SWITCH_SHOULDER", C::Left, b'X', SWITCH_SHOULDER),
        ("INPUT_SELECT_RADAR_MODE", C::Down, b'Z', RADAR),
        ("INPUT_DIVE", C::RightShoulder, CTRL, DIVE),
        ("INPUT_PARACHUTE_DEPLOY", C::A, 0x20, PARACHUTE),
        ("INPUT_VEH_DUCK", C::B, b'X', VEH_DUCK),
    ] {
        for seat in SEATS {
            for situations in read_in(seat) {
                let keys = named(&b, &situations, control, button);
                assert_eq!(keys.first(), Some(&first), "{control} {seat:?} {situations:?}");
            }
        }
        // Somewhere this key does it, as its own or by the button.
        assert!(
            SEATS.iter().any(|&seat| {
                let does = typed(&b, |key| key == first, sits(seat));
                does.pressed.has(name) || does.pad.buttons != 0 && !does.held_back.has(name)
            }),
            "{control}"
        );
    }
}

#[test]
fn no_key_in_such_a_picture_holds_the_control_back_where_the_player_is() {
    let b = Bindings::default();
    for (control, button, name) in [
        ("INPUT_SHOW_SWITCH_CHARACTER", PadControl::Right, SWITCH_CHARACTER),
        ("INPUT_SPECIAL_ABILITY", PadControl::View, SPECIAL_ABILITY),
    ] {
        for seat in SEATS {
            for key in named(&b, &[sits(seat)], control, button) {
                assert!(!typed(&b, |bound| bound == key, sits(seat)).held_back.has(name), "{control} {seat:?} {key:#x}");
            }
        }
    }
    assert_eq!(named(&b, &[sits(VehicleSeat::None)], "INPUT_SHOW_SWITCH_CHARACTER", PadControl::Right), [ALT, RIGHT_KEY]);
}

/// No default key swaps the weapon while aiming: the title's button stays, and
/// not a key that does something else.
#[test]
fn a_control_without_a_key_names_none() {
    for seat in SEATS {
        for situations in read_in(seat) {
            assert!(named(&Bindings::default(), &situations, "INPUT_QUICK_SWAP_WEAPON", PadControl::Y).is_empty());
        }
    }
}

#[test]
fn the_players_own_key_is_the_one_named() {
    let mut b = Bindings::default();
    b.set(Action::Focus, Keys::of(&[b'H']));
    let foot = [sits(VehicleSeat::None)];
    assert_eq!(named(&b, &foot, "INPUT_SPECIAL_ABILITY", PadControl::View), b"H");
    b.set(Action::Focus, Keys::default());
    for button in [PadControl::View, PadControl::LeftStick, PadControl::RightStick] {
        assert!(named(&b, &foot, "INPUT_SPECIAL_ABILITY", button).is_empty(), "{button:?}");
    }
}

/// A hint for the right stick showed the stick of a pad: the mouse is it where
/// the player looks or chooses in a wheel, four keys are it for a task. The reel of a
/// fishing rod has two of its own.
#[test]
fn a_text_about_the_right_stick_names_the_mouse_or_the_keys_that_move_it() {
    use PadControl as C;
    let b = Bindings::default();
    const STICK: [(PadControl, u8); 4] =
        [(C::RightStickUp, b'I'), (C::RightStickLeft, b'J'), (C::RightStickDown, b'K'), (C::RightStickRight, b'L')];
    for seat in SEATS {
        for situations in read_in(seat) {
            for (direction, key) in STICK {
                // The mark is read as far as 32 bytes.
                for control in ["INPUTGROUP_LOOK", "INPUTGROUP_HUD_QUICK_SELECT_RSTI"] {
                    assert_eq!(named(&b, &situations, control, direction), [MOUSE_MOVES], "{control}");
                }
                for control in [
                    "INPUT_LOOK_LR",
                    "INPUT_VEH_SLOWMO_UD",
                ] {
                    assert_eq!(named(&b, &situations, control, direction), [key], "{control}");
                }
                let reel: &[u8] = match direction {
                    C::RightStickLeft => &[0x20],
                    C::RightStickRight => &[0x10],
                    _ => &[],
                };
                for control in ["INPUTGROUP_MINIGAME_FISHING_RSTI", "INPUT_MINIGAME_FISHING_RIGHT_AXI"] {
                    assert_eq!(named(&b, &situations, control, direction), reel, "{control}");
                }
            }
        }
    }
    // The left stick of a fishing rod is no such thing.
    assert_eq!(Meant::of(b"INPUT_MINIGAME_FISHING_LEFT_AXIS_X"), Meant::Now);
    for (direction, key) in STICK {
        let pad = typed(&b, |bound| bound == key, Doing::default()).pad;
        let wanted = match direction {
            C::RightStickUp => (0.0, 1.0),
            C::RightStickDown => (0.0, -1.0),
            C::RightStickLeft => (-1.0, 0.0),
            _ => (1.0, 0.0),
        };
        assert_eq!((pad.right_x, pad.right_y), wanted, "{direction:?}");
    }
}

/// On a pad both sticks are pressed for it: two pictures, one key.
#[test]
fn the_second_button_of_the_special_ability_stays_empty() {
    let mut pictured = Pictured::default();
    pictured.take(&Bindings::default(), sits(VehicleSeat::None));
    let [first, second] = [Meant::SpecialAbility, Meant::SpecialAbility.next_picture()].map(|m| &pictured.keys[m as usize]);
    assert_eq!(first.iter().find(|(c, _)| *c == PadControl::LeftStick).unwrap().1, [CAPS_LOCK, MOUSE4]);
    assert_eq!(second.iter().find(|(c, _)| *c == PadControl::RightStick).unwrap().1, [NO_PICTURE]);
}
