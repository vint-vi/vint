use enginehook_keys::bindings::{Action, Bindings, Keys};

use super::*;

const LMB: u8 = 1;
const RMB: u8 = 2;
const SHIFT: u8 = 0xA0;
const CTRL: u8 = 0xA2;
const SPACE: u8 = 0x20;

fn doing(seat: VehicleSeat) -> Doing {
    Doing { seat, ..Default::default() }
}

/// What these keys do with the default bindings. Keys below 8 are mouse
/// buttons.
fn keys(held: &[u8], doing: Doing) -> Typed {
    keys_with(&Bindings::default(), held, doing)
}

fn keys_with(b: &Bindings, held: &[u8], doing: Doing) -> Typed {
    let keys: Vec<KeyState> = held.iter().filter(|&&k| k >= 8).map(|&k| key(k)).collect();
    let wheel = |k: u8| matches!(k, WHEEL_UP_KEY | WHEEL_DOWN_KEY);
    typed(b, |k| if is_mouse_button(k) || wheel(k) { held.contains(&k) } else { key_down(&keys, k) }, doing)
}

fn pad_of(held: &[u8], doing: Doing) -> PadState {
    keys(held, doing).pad
}

fn buttons(buttons: u32) -> PadState {
    PadState { buttons, ..Default::default() }
}

/// Each key alone: the buttons it presses and the title's controls it gives.
fn each(doing: Doing, table: &[(u8, u32, &[u32])]) {
    for &(held, wanted, controls) in table {
        let does = keys(&[held], doing);
        assert_eq!((does.pad, does.pressed.as_slice()), (buttons(wanted), controls), "{held:#x} {:?}", doing.seat);
    }
}

const FOOT: VehicleSeat = VehicleSeat::None;
/// The title's classic pad layout: reload B, jump X, sprint A, crouch LS.
const CLASSIC: [u32; 5] = [0x3005, 0x3007, 0x3006, 0x300A, 0x300C];

#[test]
fn on_foot_the_keys_are_those_of_gta() {
    let foot = doing(FOOT);
    assert_eq!(keys(&[], foot), Typed::default());
    each(foot, &[
        (b'R', X, &[]),
        (SPACE, A, &[PARACHUTE]),
        (SHIFT, LEFT_STICK, &[]),
        (CTRL, B, &[DIVE]),
        (b'F', Y, &[]),
        (b'Q', RIGHT_SHOULDER, &[]),
        (6, RIGHT_SHOULDER, &[]),
        (b'E', RIGHT, &[]),
        (0x09, LEFT_SHOULDER, &[]),
        (b'M', VIEW, &[MAP]),
        (0x1B, MENU, &[]),
        (b'P', MENU, &[]),
        (4, RIGHT_STICK, &[]),
        (0x0D, A, &[]),
        (0x08, B, &[]),
        (0x26, UP, &[]),
        (0x28, DOWN, &[]),
        (0x25, LEFT, &[]),
        (0x27, RIGHT, &[]),
        (b'X', 0, &[SWITCH_SHOULDER]),
        (b'G', 0, &[QUICK_THROW_AIM, DETONATE, SCOPED_DETONATE]),
        (b'C', 0, &[LOOK_BEHIND]),
        (b'V', 0, &[NEXT_CAMERA]),
        (b'Z', 0, &[RADAR]),
        (b'T', 0, &[PHONE_CAMERA]),
        (0xA4, 0, &[SWITCH_CHARACTER]),
        (0x14, 0, &[SPECIAL_ABILITY]),
        (5, 0, &[SPECIAL_ABILITY]),
        (WHEEL_DOWN_KEY, 0, &[NEXT_WEAPON]),
        (WHEEL_UP_KEY, 0, &[PREV_WEAPON]),
        (b'H', 0, &[]),
        (b'N', 0, &[]),
    ]);
    let shot = pad_of(&[b'W', b'D', LMB, RMB], foot);
    assert_eq!((shot.left_trigger, shot.right_trigger), (1.0, 1.0));
    assert!((shot.left_x - shot.left_y).abs() < 1e-6 && (shot.left_x.hypot(shot.left_y) - 1.0).abs() < 1e-6);
    assert_eq!(pad_of(&[b'W', b'S'], foot).left_y, 0.0);
}

#[test]
fn the_key_of_the_first_person_view_presses_nothing_and_is_none_of_a_menu() {
    for seat in [FOOT, VehicleSeat::Driver, VehicleSeat::Passenger, VehicleSeat::AircraftPilot] {
        let there = doing(seat);
        assert_eq!(keys(&[b'B'], there), Typed { first_person: true, ..keys(&[], there) }, "{seat:?}");
        for elsewhere in [Doing { menu: true, ..there }, Doing { wheel: true, ..there }] {
            assert!(!keys(&[b'B'], elsewhere).first_person, "{elsewhere:?}");
        }
    }
}

/// The wheel did nothing with the phone in the hand, nor at a telescope.
#[test]
fn the_wheel_zooms_the_phone_and_a_telescope() {
    let seen = [[true, true, true], [true, false, false], [false, true, false], [false, true, true], [false; 3]];
    let is = [Sight::Phone, Sight::Phone, Sight::Glass, Sight::None, Sight::None];
    assert_eq!(seen.map(Sight::of), is);
    for seat in [FOOT, VehicleSeat::Driver, VehicleSeat::Passenger] {
        let phone = Doing { sight: Sight::Phone, ..doing(seat) };
        each(phone, &[(WHEEL_UP_KEY, UP, &[]), (WHEEL_DOWN_KEY, DOWN, &[]), (0x26, UP, &[]), (0x0D, A, &[])]);
    }
    // Esc paused the game with the phone in the hand.
    for seat in [FOOT, VehicleSeat::Driver] {
        let phone = Doing { sight: Sight::Phone, ..doing(seat) };
        each(phone, &[(0x1B, B, &[]), (b'P', MENU, &[]), (0x08, B, &[])]);
        each(Doing { wheel: true, ..phone }, &[(0x1B, MENU, &[])]);
    }
    let glass = Doing { sight: Sight::Glass, ..doing(FOOT) };
    each(glass, &[(WHEEL_UP_KEY, 0, &[ZOOM_IN]), (WHEEL_DOWN_KEY, 0, &[ZOOM_OUT]), (0x26, UP, &[])]);
    for (key, zoom) in [(WHEEL_UP_KEY, ZOOM_IN), (WHEEL_DOWN_KEY, ZOOM_OUT)] {
        assert_eq!(keys(&[RMB, key], doing(FOOT)).pressed.as_slice(), &[zoom], "a scope");
    }
}

#[test]
fn the_keys_follow_the_pad_layout_chosen_in_the_title() {
    let of = |codes| Doing { layout: Layout::of(codes), ..Default::default() };
    assert_eq!(Layout::of([0; 5]), Layout::STANDARD, "nothing read yet");
    assert_eq!(Layout::of([0x3007, 0x3006, 0x300A, 0x3005, 0x300C]), Layout::STANDARD);
    each(of(CLASSIC), &[(b'R', B, &[]), (SPACE, X, &[PARACHUTE]), (SHIFT, A, &[]), (CTRL, LEFT_STICK, &[DIVE]), (0x0D, A, &[])]);
    // Southpaw: the same with left and right exchanged.
    let left = of([0x3007, 0x3006, 0x300D, 0x3005, 0x3009]);
    each(left, &[(b'R', X, &[]), (SHIFT, RIGHT_STICK, &[]), (b'Q', LEFT_SHOULDER, &[]), (0x09, RIGHT_SHOULDER, &[])]);
    let walks = pad_of(&[b'W', LMB], left);
    assert_eq!(walks, PadState { left_trigger: 1.0, right_y: 1.0, ..Default::default() });
}

#[test]
fn a_key_does_not_do_the_other_things_of_its_button() {
    let foot = doing(FOOT);
    let back = |held: &[u8], name| keys(held, foot).held_back.has(name);
    assert!(back(b"Q", QUICK_THROW_AIM) && back(b"Q", WEAPON_SUB_ACTION), "cover aims no grenade");
    assert!(!back(&[b'Q', RMB], WEAPON_SUB_ACTION));
    assert!(back(b"E", SWITCH_CHARACTER) && back(b"E", DETONATE));
    assert!(back(b"E", WEAPON_SPECIAL_TWO) && !back(&[b'E', RMB], WEAPON_SPECIAL_TWO));
    assert!(!back(b"EG", DETONATE) && keys(b"EG", foot).pressed.has(DETONATE), "its own key is down too");
    assert!(!back(&[b'E', 0x27], DETONATE), "the plain button is down too");
    assert_eq!(keys(&[0x27], foot).held_back, Few::default(), "the plain button does all it does");
    let car = doing(VehicleSeat::Driver);
    let aims = keys(&[RMB], doing(VehicleSeat::AircraftPilot)).held_back;
    assert!(aims.has(OPEN_WHEEL) && aims.has(TOGGLE_HOLSTER) && !aims.has(VEH_CAR_AIM));
    let wheel = keys(&[0x09], car).held_back;
    assert!(wheel.has(VEH_CAR_AIM) && !wheel.has(OPEN_WHEEL));
    assert_eq!(keys(&[0x09, RMB], car).held_back, Few::default());
    assert!(keys(&[LMB], car).held_back.has(VEH_HANDBRAKE_ALT));
    assert!(keys(b"Q", car).held_back.has(VEH_SHUFFLE));
}

/// The right mouse button in a car pressed the button of the weapon wheel: it
/// opened, we let go, it closed, and so on for as long as the player aimed.
#[test]
fn the_aim_of_a_car_is_no_button_and_a_wheel_on_the_screen_does_not_end_it() {
    for seat in [VehicleSeat::Driver, VehicleSeat::BoatDriver] {
        let (shut, open) = (doing(seat), Doing { wheel: true, ..doing(seat) });
        for now in [shut, open] {
            let aims = keys(&[RMB], now);
            assert_eq!(aims.pad, PadState::default(), "{seat:?}");
            assert!(aims.pressed.has(VEH_CAR_AIM) && aims.held_back == Few::default());
        }
        assert_eq!(keys(&[RMB], shut), keys(&[RMB], open));
        // The key that holds a wheel open ends the aim.
        for key in [0x09, b'Q'] {
            let chooses = keys(&[RMB, key], open);
            assert!(!chooses.pressed.has(VEH_CAR_AIM), "{key:#x}");
        }
    }
}

/// The title tells a tap when the button is up again: a short press of a key
/// did the other thing its button does.
#[test]
fn a_tap_is_held_back_until_the_title_has_seen_it_end() {
    let car = doing(VehicleSeat::Driver);
    let mut kept = HeldBack::default();
    let mut step = |held: &[u8], ms: u64| {
        let t = keys(held, car);
        kept.step(&t.held_back, &t.pressed, t.pad.buttons, ms * 1000)
    };
    assert!(step(b"Q", 0).has(VEH_SHUFFLE));
    assert!(step(&[b'Q', SPACE], 50).has(VEH_SHUFFLE));
    // The other key stays down: it says nothing about this one.
    assert!(step(&[SPACE], 60).has(VEH_SHUFFLE) && step(&[], 149).has(VEH_SHUFFLE));
    assert_eq!(step(&[], 150), Few::default());
    // The key that means it is not kept waiting: the plain button on the left.
    assert!(step(b"Q", 200).has(VEH_SHUFFLE) && step(&[], 210).has(VEH_SHUFFLE));
    assert!(!step(&[0x25], 220).has(VEH_SHUFFLE));
    // M is the map and not the camera, V is the camera.
    assert!(step(b"M", 400).has(NEXT_CAMERA) && step(&[], 410).has(NEXT_CAMERA) && !step(b"V", 420).has(NEXT_CAMERA));
}

#[test]
fn in_a_car_the_keys_are_pedals_and_the_mouse_fires() {
    let car = doing(VehicleSeat::Driver);
    let gas = pad_of(&[b'W', b'A', LMB], car);
    assert_eq!(gas, PadState { buttons: RIGHT_SHOULDER, right_trigger: 1.0, left_x: -1.0, ..Default::default() });
    assert_eq!(pad_of(&[b'S'], car).left_trigger, 1.0);
    assert_eq!(pad_of(&[SHIFT], car), PadState { left_y: 1.0, ..Default::default() });
    assert_eq!(pad_of(&[CTRL], car), PadState { left_y: -1.0, ..Default::default() });
    for seat in [VehicleSeat::Driver, VehicleSeat::BoatDriver] {
        each(doing(seat), &[
            (RMB, 0, VEHICLE_AIMS),
            (SPACE, A, &[VEH_JUMP]),
            (b'E', LEFT_STICK, &[]),
            (b'F', Y, &[]),
            (b'R', X, &[]),
            (b'C', RIGHT_STICK, &[]),
            (b'Q', LEFT, &[]),
            (0xBE, 0, &[NEXT_RADIO]),
            (0xBC, 0, &[PREV_RADIO]),
            (b'X', 0, &[VEH_DUCK]),
            (b'G', 0, &[QUICK_THROW_AIM, DETONATE, SCOPED_DETONATE]),
            (WHEEL_UP_KEY, 0, &[VEH_NEXT_WEAPON]),
            (b'V', 0, &[NEXT_CAMERA]),
            (b'M', VIEW, &[MAP]),
            (b'H', 0, &[]),
        ]);
        assert!(keys(b"H", doing(seat)).lights);
    }
    assert!(!keys(b"H", doing(FOOT)).lights);
}

#[test]
fn a_passenger_aims_as_on_foot_and_has_the_radio() {
    let seat = doing(VehicleSeat::Passenger);
    let shot = pad_of(&[LMB, RMB], seat);
    assert_eq!(shot, PadState { left_trigger: 1.0, right_trigger: 1.0, ..Default::default() });
    each(seat, &[(b'Q', LEFT, &[]), (b'E', RIGHT, &[]), (b'F', Y, &[]), (b'R', X, &[]), (b'X', 0, &[VEH_DUCK])]);
}

#[test]
fn in_the_air_there_are_throttle_pitch_roll_and_yaw() {
    let air = doing(VehicleSeat::AircraftPilot);
    for shift in [SHIFT, 0x68] {
        assert_eq!(pad_of(&[b'W', shift], air), PadState { right_trigger: 1.0, left_y: 1.0, ..Default::default() });
    }
    for ctrl in [CTRL, 0x65] {
        assert_eq!(pad_of(&[b'S', ctrl], air), PadState { left_trigger: 1.0, left_y: -1.0, ..Default::default() });
    }
    for (held, x) in [(b'Q', -1.0), (0x64, -1.0), (b'E', 1.0), (0x66, 1.0)] {
        assert_eq!(pad_of(&[held], air), PadState { left_x: x, ..Default::default() }, "{held:#x}");
    }
    each(air, &[
        (b'A', X, &[]),
        (b'D', B, &[]),
        (SPACE, RIGHT_SHOULDER, &[]),
        (LMB, RIGHT_SHOULDER, &[]),
        (RMB, LEFT_SHOULDER, &[]),
        (b'G', LEFT_STICK, &[]),
        (b'F', Y, &[]),
        (b'R', 0, &[]),
        (0x09, 0, &[FLY_NEXT_WEAPON]),
        (WHEEL_DOWN_KEY, 0, &[FLY_NEXT_WEAPON]),
    ]);
    let mut b = Bindings::default();
    b.set(Action::PitchBack, Keys::default());
    let forward = PadState { left_y: 1.0, ..Default::default() };
    assert_eq!(keys_with(&b, b"W", air).pad, forward, "no pitch keys: W is the stick");
}

#[test]
fn menus_and_the_wheel_have_plain_buttons_only() {
    for seat in [FOOT, VehicleSeat::Driver, VehicleSeat::AircraftPilot] {
        let menu = Doing { menu: true, ..doing(seat) };
        each(menu, &[
            (0x0D, A, &[]),
            (SPACE, A, &[]),
            (0x1B, B, &[]),
            (0x08, B, &[]),
            (0x09, LEFT_SHOULDER, &[]),
            (b'Q', RIGHT_SHOULDER, &[]),
            (b'R', X, &[]),
            (b'F', Y, &[]),
            (b'M', VIEW, &[]),
            (b'P', MENU, &[]),
            (CTRL, 0, &[]),
            (b'G', 0, &[]),
            (0x26, UP, &[]),
        ]);
        assert_eq!(pad_of(b"W", menu), PadState { left_y: 1.0, ..Default::default() });
        let wheel = Doing { wheel: true, ..doing(seat) };
        each(wheel, &[(b'Q', if seat == VehicleSeat::Driver { LEFT } else { RIGHT_SHOULDER }, &[]), (0x09, LEFT_SHOULDER, &[]), (b'G', 0, &[])]);
    }
    let car = Doing { wheel: true, ..doing(VehicleSeat::Driver) };
    assert_eq!(pad_of(&[LMB, RMB, b'W'], car), PadState { right_trigger: 1.0, ..Default::default() });
}

/// The radio's wheel closed and opened for as long as its key was held: open,
/// the key was read as on foot, where it is the cover.
#[test]
fn a_key_that_opened_a_wheel_in_a_car_keeps_it_open() {
    let b = Bindings::default();
    for seat in [VehicleSeat::Driver, VehicleSeat::BoatDriver, VehicleSeat::Passenger] {
        let open = Doing { wheel: true, ..doing(seat) };
        for (held, button) in [(b'Q', LEFT), (0x09, LEFT_SHOULDER)] {
            let (before, now) = (keys(&[held], doing(seat)), keys(&[held], open));
            assert_eq!((before.pad, now.pad), (buttons(button), buttons(button)), "{held:#x} {seat:?}");
            assert_eq!(before.held_back, now.held_back, "{held:#x} {seat:?}");
            assert_eq!(now.radio_wheel, held == b'Q');
        }
        // In the weapons' wheel the pictures name the plain buttons.
        let both = keys(&[0x09, b'Q'], open);
        assert_eq!((both.pad, both.radio_wheel), (buttons(LEFT_SHOULDER | RIGHT_SHOULDER), false));
    }
    let mut other = b;
    other.set(Action::Radio, Keys::of(&[b'T']));
    let open = Doing { wheel: true, ..doing(VehicleSeat::Driver) };
    assert_eq!(keys_with(&other, b"T", open).pad, buttons(LEFT));
    assert_eq!(keys_with(&other, b"Q", open).pad, buttons(RIGHT_SHOULDER));
}

#[test]
fn another_binding_moves_the_action_and_frees_the_key() {
    let mut b = Bindings::default();
    b.set(Action::Y, Keys::of(&[b'E']));
    b.set(Action::Interact, Keys::of(&[b'T']));
    let foot = doing(FOOT);
    assert_eq!(keys_with(&b, b"E", foot).pad, buttons(Y));
    assert_eq!(keys_with(&b, b"F", foot).pad, PadState::default());
    b.set(Action::Handbrake, Keys::of(&[b'E']));
    b.set(Action::Horn, Keys::default());
    assert_eq!(keys_with(&b, b"E", doing(VehicleSeat::Driver)).pad, buttons(A), "the car's own action wins");
}

#[test]
fn the_lights_are_a_tap_and_the_roof_is_held() {
    const MS: u64 = 1000;
    let mut key = TapOrHold::default();
    assert_eq!(key.step(false, 1000 * MS), None);
    assert_eq!((key.step(true, 1000 * MS), key.step(true, 1100 * MS)), (None, None));
    assert_eq!(key.step(false, 1110 * MS), Some(Tapped::Tap));
    assert_eq!((key.step(false, 1170 * MS), key.step(false, 1180 * MS)), (Some(Tapped::Tap), None));
    assert_eq!((key.step(true, 2000 * MS), key.step(true, 2300 * MS)), (None, Some(Tapped::Hold)));
    assert_eq!(key.step(false, 2400 * MS), None);
}

/// The first key of each control's picture.
fn pictured(b: &Bindings, doing: Doing, control: PadControl) -> Option<u8> {
    keys_of_buttons(b, doing).into_iter().find(|(c, _)| *c == control).map(|(_, keys)| keys[0])
}

#[test]
fn the_pictures_name_the_key_that_presses_the_button() {
    const SOUTHPAW: [u32; 5] = [0x3007, 0x3006, 0x300D, 0x3005, 0x3009];
    let b = Bindings::default();
    let seats = [FOOT, VehicleSeat::Driver, VehicleSeat::Passenger, VehicleSeat::AircraftPilot];
    let mut none = Vec::new();
    for codes in [[0; 5], CLASSIC, SOUTHPAW] {
        for (seat, menu) in seats.into_iter().map(|seat| (seat, false)).chain([(FOOT, true)]) {
            let at = Doing { seat, menu, layout: Layout::of(codes), ..Default::default() };
            let pictures = keys_of_buttons(&b, at);
            for (control, wanted) in [
                (PadControl::A, A),
                (PadControl::B, B),
                (PadControl::X, X),
                (PadControl::Y, Y),
                (PadControl::LeftShoulder, LEFT_SHOULDER),
                (PadControl::RightShoulder, RIGHT_SHOULDER),
                (PadControl::View, VIEW),
                (PadControl::Up, UP),
                (PadControl::Right, RIGHT),
            ] {
                let Some((_, keys)) = pictures.iter().find(|(c, _)| *c == control) else {
                    // The key of the button is another action's there: the
                    // pad's picture stays.
                    none.push((seat, control, codes));
                    continue;
                };
                for &key in keys {
                    assert_ne!(pad_of(&[key], at).buttons & wanted, 0, "{control:?} {key:#x} {seat:?}");
                }
            }
        }
    }
    // Space is the handbrake there, and R the title's B.
    assert_eq!(none, [(VehicleSeat::Driver, PadControl::X, CLASSIC)]);
}

#[test]
fn the_pictures_follow_the_layout_the_seat_and_the_file() {
    let b = Bindings::default();
    let foot = doing(FOOT);
    let of = |codes| Doing { layout: Layout::of(codes), ..Default::default() };
    assert_eq!(pictured(&b, foot, PadControl::X), Some(b'R'));
    assert_eq!(pictured(&b, of(CLASSIC), PadControl::X), Some(SPACE));
    assert_eq!(pictured(&b, foot, PadControl::LeftStickUp), Some(b'W'));
    assert_eq!(pictured(&b, foot, PadControl::RightStickUp), None, "the mouse looks");
    let left = of([0x3007, 0x3006, 0x300D, 0x3005, 0x3009]);
    assert_eq!(pictured(&b, left, PadControl::RightStickUp), Some(b'W'));
    assert_eq!((pictured(&b, left, PadControl::LeftTrigger), pictured(&b, left, PadControl::LeftShoulder)), (Some(LMB), Some(b'Q')));
    let car = doing(VehicleSeat::Driver);
    assert_eq!(pictured(&b, car, PadControl::RightTrigger), Some(b'W'));
    assert_eq!((pictured(&b, car, PadControl::A), pictured(&b, car, PadControl::Left)), (Some(SPACE), Some(b'Q')));
    let mut other = b;
    other.set(Action::Y, Keys::of(&[b'T']));
    assert_eq!((pictured(&b, foot, PadControl::Y), pictured(&other, foot, PadControl::Y)), (Some(b'F'), Some(b'T')));
}

#[test]
fn the_pictures_are_worked_out_when_something_changes() {
    let mut b = Bindings::default();
    // Its own, not the program's: other tests poll meanwhile.
    let mut pictured = Pictured::default();
    assert!(pictured.take(&b, doing(FOOT)));
    let keys = pictured.keys.clone();
    assert!(keys.iter().all(|keys| !keys.is_empty()));
    assert!(!pictured.take(&b, doing(FOOT)));
    b.set(Action::Y, Keys::of(&[b'T']));
    assert!(pictured.take(&b, doing(FOOT)));
    assert_ne!(pictured.keys, keys);
}

#[test]
fn letters_are_places_and_the_window_keeps_its_alt_keys() {
    // The key above S on a French keyboard prints Z.
    let french = [KeyState { scan_code: 0x11, virtual_key: b'Z', ..Default::default() }];
    assert!(key_down(&french, b'W') && !key_down(&french, b'Z'));
    assert!(key_down(&[key(0xA5)], 0x12) && !key_down(&[key(0xA5)], 0xA4));
    for alone in [0x09, 0x0D] {
        assert!(key_down(&[key(alone)], alone));
        assert!(!key_down(&[key(alone), key(0xA4)], alone));
    }
}

#[test]
fn the_typed_pad_and_a_real_one_play_together() {
    let (hub, _) = fake_with(true);
    let real = PadState { buttons: B, left_x: -0.5, ..Default::default() };
    let typed = Some(PadState { buttons: A, left_x: 1.0, ..Default::default() });
    let routing = InputRouting { one_pad: true, pads_only: false, menu_open: false, scripted: false };
    let overlay = PadOverlay { typed, ..Default::default() };
    hub.publish(routing, [Some(real), None, None, None], &[key(b'W')], None, overlay);
    let r = current(hub, GAMEPAD_KIND, FALLBACK).unwrap();
    // The stand-in W is not read beside the bindings.
    assert_eq!(pad(r), PadState { buttons: A | B, left_x: 1.0, ..Default::default() });
    release(r);
}

#[test]
fn a_notch_of_the_wheel_is_one_short_press() {
    const MS: u64 = 1000;
    let mut w = WheelKeys::default();
    w.turn(60);
    assert_eq!(w.held(false, 1000 * MS), None);
    w.turn(60);
    assert_eq!(w.held(false, 1000 * MS), Some(WHEEL_UP_KEY));
    assert_eq!(w.held(false, 1069 * MS), Some(WHEEL_UP_KEY));
    w.turn(-240);
    assert_eq!(w.held(false, 1070 * MS), None);
    assert_eq!(w.held(false, 1110 * MS), Some(WHEEL_DOWN_KEY));
    assert_eq!(w.held(false, 1180 * MS), None);
    assert_eq!(w.held(false, 1220 * MS), Some(WHEEL_DOWN_KEY));
    assert_eq!((w.held(false, 1300 * MS), w.held(false, 9000 * MS)), (None, None));
    w.turn(100);
    w.turn(-100);
    assert_eq!(w.held(false, 9000 * MS), None, "back again is no notch");
}

/// After a quick turn the weapons went on one way, up to two seconds, while
/// the player already turned the other.
#[test]
fn the_wheel_turned_back_goes_back() {
    const MS: u64 = 1000;
    let mut w = WheelKeys::default();
    w.turn(960);
    assert_eq!(w.held(false, 1000 * MS), Some(WHEEL_UP_KEY));
    w.turn(-120);
    assert_eq!((w.held(false, 1069 * MS), w.held(false, 1070 * MS)), (Some(WHEEL_UP_KEY), None), "a press ends first");
    assert_eq!(w.held(false, 1110 * MS), Some(WHEEL_DOWN_KEY));
    assert_eq!((w.held(false, 1180 * MS), w.held(false, 9000 * MS)), (None, None));
}

/// The zoom went on for up to two seconds after the wheel had stopped, and
/// turning back had to wait for it.
#[test]
fn the_zoom_ends_with_the_wheel_and_turns_with_it() {
    const MS: u64 = 1000;
    let mut w = WheelKeys::default();
    assert_eq!(w.held(true, 1000 * MS), None);
    for at in [1000, 1040, 1080, 1120] {
        w.turn(240);
        assert_eq!(w.held(true, at * MS), Some(WHEEL_UP_KEY));
    }
    assert_eq!(w.held(true, 1269 * MS), Some(WHEEL_UP_KEY), "held without a gap");
    assert_eq!(w.held(true, 1270 * MS), None, "nothing is left of eight notches");
    w.turn(120);
    assert_eq!(w.held(true, 2000 * MS), Some(WHEEL_UP_KEY));
    w.turn(-120);
    assert_eq!(w.held(true, 2010 * MS), Some(WHEEL_DOWN_KEY), "back at once");
}

/// Letting go of the aim right after a zoom must not change the weapon, nor
/// must a quick turn through the weapons zoom when the player aims.
#[test]
fn a_notch_is_a_zoom_or_a_weapon_never_both() {
    const MS: u64 = 1000;
    let mut w = WheelKeys::default();
    w.turn(360);
    assert_eq!(w.held(false, 1000 * MS), Some(WHEEL_UP_KEY));
    assert_eq!((w.held(true, 1010 * MS), w.held(true, 1200 * MS)), (None, None));
    w.turn(-120);
    assert_eq!(w.held(true, 2000 * MS), Some(WHEEL_DOWN_KEY));
    assert_eq!((w.held(false, 2010 * MS), w.held(false, 2200 * MS)), (None, None));
    w.turn(-120);
    assert_eq!(w.held(false, 2300 * MS), Some(WHEEL_DOWN_KEY));
}

#[test]
fn the_mouse_pushes_the_stick_to_its_edge_and_it_stays() {
    let at = push_stick((0.0, 0.0), (50, 0), 0.008);
    assert!((at.0 - 0.4).abs() < 1e-6 && at.1 == 0.0);
    assert_eq!(push_stick(at, (0, 0), 0.008), at);
    let edge = push_stick(at, (0, -900), 0.008);
    assert!((edge.0.hypot(edge.1) - 1.0).abs() < 1e-6 && edge.1 > 0.9);
}

#[test]
fn the_click_that_brings_the_window_to_the_front_is_known_once() {
    let click = FrontClick::new();
    let (activate, down, up, focus_lost) = (0x21, 0x201, 0x202, 0x08);
    assert!(!click.sees(down, 0));
    assert!(!click.sees(activate, 0x0201_0001));
    assert!(click.sees(down, 0));
    assert!(!click.sees(up, 0) && !click.sees(down, 0));
    click.sees(activate, 0x0201_0002);
    assert!(!click.sees(down, 0), "a click on the title bar");
    click.sees(activate, 0x0201_0001);
    click.sees(focus_lost, 0);
    assert!(!click.sees(down, 0));
}

/// A click in a menu came as the left button's message while the poll saw the
/// right one, and was taken back at once.
#[test]
fn the_mouse_for_the_left_hand_has_one_left_button() {
    let (left, right, side) = (1 << 1, 1 << 2, 1 << 5);
    for (down, exchanged) in [(left, right), (right, left), (left | side, right | side), (left | right, left | right), (side, side)] {
        assert_eq!((as_windows_names(down, true), as_windows_names(down, false)), (exchanged, down));
    }
}

#[test]
fn a_mouse_at_rest_did_not_move() {
    assert_eq!(client_motion(NO_CLIENT_XY, 5, 5), (0, 0));
    assert_eq!(client_motion(pack_client_xy(-3, 9), -3, 9), (0, 0));
    assert_eq!(client_motion(pack_client_xy(-3, 9), 1, 7), (4, -2));
}
