//! The keys that the texts about flying name, and those of the other texts
//! that are read in another place than the one they speak of.

use enginehook_keys::bindings::{Bindings, Meant};

use super::*;

const SHIFT: u8 = 0x10;
const CTRL: u8 = 0x11;
const SPACE: u8 = 0x20;

/// What the texts name: the control, the button that the title's mapping
/// gives it, the keys of its picture (those of the number pad have no label:
/// the next one is drawn), and what the control does in a plane and in a
/// helicopter.
type Named = (&'static str, PadControl, &'static [u8], [&'static str; 2]);
const NAMED: [Named; 15] = [
    ("INPUT_VEH_FLY_THROTTLE_UP", PadControl::RightTrigger, b"W", ["faster", "climbs"]),
    ("INPUT_VEH_PLANE_THROTTLE_UP", PadControl::RightTrigger, b"W", ["faster", "climbs"]),
    ("INPUT_VEH_FLY_THROTTLE_DOWN", PadControl::LeftTrigger, b"S", ["slower", "descends"]),
    ("INPUT_VEH_PLANE_THROTTLE_DOWN", PadControl::LeftTrigger, b"S", ["slower", "descends"]),
    ("INPUT_VEH_PLANE_PITCH_DOWN_ONLY", PadControl::LeftStickUp, &[0x68, SHIFT], ["nose down", "forward"]),
    ("INPUT_VEH_PLANE_PITCH_UP_ONLY", PadControl::LeftStickDown, &[0x65, CTRL], ["nose up", "back"]),
    ("INPUTGROUP_FLY", PadControl::LeftStickUp, &[0x68, SHIFT], ["nose down", "forward"]),
    ("INPUTGROUP_FLY", PadControl::LeftStickDown, &[0x65, CTRL], ["nose up", "back"]),
    ("INPUTGROUP_FLY", PadControl::LeftStickLeft, &[0x64, b'Q'], ["rolls left"; 2]),
    ("INPUTGROUP_FLY", PadControl::LeftStickRight, &[0x66, b'E'], ["rolls right"; 2]),
    ("INPUT_VEH_FLY_YAW_LEFT", PadControl::X, b"A", ["turns left"; 2]),
    ("INPUT_VEH_PLANE_YAW_LEFT", PadControl::X, b"A", ["turns left"; 2]),
    ("INPUT_VEH_FLY_YAW_RIGHT", PadControl::B, &[b'D', 0x08], ["turns right"; 2]),
    ("INPUT_VEH_PLANE_YAW_RIGHT", PadControl::B, &[b'D', 0x08], ["turns right"; 2]),
    ("INPUT_VEH_FLY_ATTACK", PadControl::RightShoulder, &[SPACE, 6, 1], ["fires"; 2]),
];

fn sits(seat: VehicleSeat) -> Doing {
    Doing { seat, ..Default::default() }
}

/// A page or a menu of the title: it hides the seat.
fn page() -> Doing {
    Doing { menu: true, ..Default::default() }
}

/// The keys in the picture of `button` for this control of a text, after
/// these situations.
fn named(situations: &[Doing], control: &str, button: PadControl) -> Vec<u8> {
    let mut pictured = Pictured::default();
    for &doing in situations {
        pictured.take(&Bindings::default(), doing);
    }
    let keys = &pictured.keys[Meant::of(control.as_bytes()) as usize];
    keys.iter().find(|(c, _)| *c == button).map(|(_, keys)| keys.clone()).unwrap_or_default()
}

/// A page about flying named the keys of a menu: the mouse buttons for up and
/// down in a helicopter, W and S for the nose of a plane.
#[test]
fn a_text_about_flying_names_the_keys_that_fly() {
    let pilot = sits(VehicleSeat::AircraftPilot);
    let read_at = [
        ("in the air", vec![pilot]),
        ("on a page opened in the air", vec![pilot, page()]),
        ("on a page opened on foot", vec![sits(VehicleSeat::None), page()]),
        ("on foot", vec![sits(VehicleSeat::None)]),
        ("in a car", vec![sits(VehicleSeat::Driver)]),
    ];
    for (control, button, wanted, does) in NAMED {
        for (place, situations) in &read_at {
            assert_eq!(named(situations, control, button), wanted, "{control} {does:?}, read {place}");
        }
        // Each of these keys presses that button for the pilot.
        for &key in wanted {
            let pad = typed(&Bindings::default(), |bound| bound == key, pilot).pad;
            let pressed = match button {
                PadControl::RightTrigger => pad.right_trigger == 1.0,
                PadControl::LeftTrigger => pad.left_trigger == 1.0,
                PadControl::LeftStickUp => pad.left_y == 1.0,
                PadControl::LeftStickDown => pad.left_y == -1.0,
                PadControl::LeftStickLeft => pad.left_x == -1.0,
                PadControl::LeftStickRight => pad.left_x == 1.0,
                PadControl::X => pad.buttons == X,
                PadControl::B => pad.buttons == B,
                PadControl::RightShoulder => pad.buttons == RIGHT_SHOULDER,
                other => panic!("{other:?}"),
            };
            assert!(pressed, "{control} {key:#x}: {does:?}");
        }
    }
}

#[test]
fn a_text_about_a_vehicle_or_the_water_names_its_keys_on_a_page_too() {
    use PadControl as C;
    let (foot, car) = (sits(VehicleSeat::None), sits(VehicleSeat::Driver));
    let (boat, plane, beside) =
        (sits(VehicleSeat::BoatDriver), sits(VehicleSeat::AircraftPilot), sits(VehicleSeat::Passenger));
    for before in [foot, car, boat] {
        for (control, button, key) in [
            ("INPUT_VEH_ACCELERATE", C::RightTrigger, b'W'),
            ("INPUT_VEH_BRAKE", C::LeftTrigger, b'S'),
            ("INPUT_VEH_HANDBRAKE", C::A, SPACE),
        ] {
            assert_eq!(named(&[before, page()], control, button)[0], key, "{control}");
            assert_eq!(named(&[before], control, button)[0], key, "{control}");
        }
        assert_eq!(named(&[before, page()], "INPUT_DIVE_ASCEND", C::B), [0x08, CTRL]);
    }
    // The landing gear is named as a control of any vehicle.
    for at in [&[plane][..], &[plane, page()]] {
        assert_eq!(named(at, "INPUT_VEH_QUICK_ABILITY_TAP", C::LeftStick), b"G");
    }
    // Beside the driver the triggers are the mouse's.
    for at in [&[beside][..], &[beside, page()]] {
        assert_eq!(named(at, "INPUT_VEH_ATTACK", C::RightTrigger), [1]);
    }
    // What is no control of a place is pressed where the text is read.
    for (at, keys) in [(&[plane, page()][..], &[0x1B, 0x08][..]), (&[foot], &[0x08, CTRL])] {
        assert_eq!(named(at, "INPUT_FRONTEND_CANCEL", C::B), keys);
    }
    assert_eq!(named(&[foot], "INPUT_PARACHUTE_BRAKE_LEFT", C::LeftTrigger), [2]);
}
