//! The interactions on the button that reloads: F does them, R reloads and
//! hits and leaves them out. A prompt "Threaten" said R, which also punched.

use enginehook_keys::bindings::{Action, Bindings, Keys, Meant};

use super::*;

const LOCKON_NEG: u32 = control("INTERACT_LOCKON_NEG");
const SPACE: u8 = 0x20;
const ALT: u8 = 0xA4;
const CLASSIC: Layout = Layout { reload: B, jump: X, sprint: A, crouch: LEFT_STICK, southpaw: false };
/// The title's codes of the buttons.
const ON_RIGHT: u32 = 0x3001;
const ON_Y: u32 = 0x3004;
const ON_B: u32 = 0x3005;
const ON_X: u32 = 0x3007;

/// What the title shows: a control on a button, and the buttons of other
/// prompts.
fn shows(name: u32, code: u32, others: &[u32], layout: Layout) -> Offered {
    let mut codes = [0; 16];
    codes[INTERACTIONS.iter().position(|&n| n == name).expect("one of the interactions")] = code;
    let buttons = others.iter().chain([&code]).fold(0, |all, code| all | 1 << (code - 0x3000));
    Offered::of((codes, buttons), layout)
}

/// The two layouts with a prompt on the button that reloads.
fn layouts() -> [(Layout, u32); 2] {
    [(Layout::STANDARD, ON_X), (CLASSIC, ON_B)]
}

fn does(b: &Bindings, keys: &[u8], doing: Doing) -> Typed {
    typed(b, |key| keys.iter().any(|&k| same_key(key, k) || key == k), doing)
}

fn drawn(b: &Bindings, doing: Doing, meant: Meant, button: PadControl) -> Option<u8> {
    let mut pictured = Pictured::default();
    pictured.take(b, doing);
    pictured.keys[meant as usize].iter().find(|(c, _)| *c == button).and_then(|(_, keys)| keys.first().copied())
}

fn on_screen(code: u32) -> PadControl {
    if code == ON_X { PadControl::X } else { PadControl::B }
}

#[test]
fn the_key_of_y_does_the_shown_interaction_and_no_more() {
    let b = Bindings::default();
    for (layout, code) in layouts() {
        for &name in INTERACTIONS {
            let doing = Doing { offered: shows(name, code, &[], layout), layout, ..Default::default() };
            let f = does(&b, b"F", doing);
            assert_eq!((f.pad.buttons, f.pressed.as_slice()), (0, &[name][..]), "{layout:?} {name:#x}");
            let r = does(&b, b"R", doing);
            assert_eq!((r.pad.buttons, r.pressed.as_slice()), (layout.reload, &[][..]), "{layout:?} {name:#x}");
            assert_eq!(r.held_back.as_slice(), [name], "{layout:?} {name:#x}");
            let both = does(&b, b"RF", doing);
            assert!(both.pressed.has(name) && !both.held_back.has(name) && both.pad.buttons == layout.reload);
            assert_eq!(drawn(&b, doing, Meant::Now, on_screen(code)), Some(b'F'), "{layout:?} {name:#x}");
        }
    }
}

#[test]
fn without_a_prompt_on_that_button_nothing_changes() {
    let b = Bindings::default();
    for (layout, code) in layouts() {
        let plain = Doing { layout, ..Default::default() };
        // The one on X where X jumps is Space's, as it was.
        let elsewhere = if code == ON_X { ON_B } else { ON_X };
        let doing = Doing { offered: shows(control("CONTEXT_X"), elsewhere, &[ON_Y], layout), ..plain };
        for keys in [b"F", b"R", b"E", b"X"] {
            assert_eq!(does(&b, keys, doing), does(&b, keys, plain));
        }
        assert_eq!(does(&b, b"F", plain).pad.buttons, Y);
        assert!(does(&b, b"R", plain).held_back.as_slice().is_empty());
        assert_eq!(drawn(&b, doing, Meant::Now, PadControl::Y), Some(b'F'));
    }
}

/// A person can be spoken to and threatened, or greeted and danced with.
#[test]
fn beside_a_prompt_on_y_the_key_is_the_next_free_one() {
    let b = Bindings::default();
    for (layout, code) in layouts() {
        for (others, key, pressed) in [(&[ON_Y][..], b'E', RIGHT), (&[ON_Y, ON_RIGHT], b'X', 0)] {
            let doing = Doing { offered: shows(LOCKON_NEG, code, others, layout), layout, ..Default::default() };
            let does_it = does(&b, &[key], doing);
            assert_eq!((does_it.pad.buttons, does_it.pressed.as_slice()), (0, &[LOCKON_NEG][..]));
            let f = does(&b, b"F", doing);
            assert_eq!((f.pad.buttons, f.pressed.as_slice()), (Y, &[][..]), "F keeps its own");
            assert_eq!(drawn(&b, doing, Meant::Now, on_screen(code)), Some(key));
            assert_eq!(drawn(&b, doing, Meant::Now, PadControl::Y), Some(b'F'));
            let plain = does(&b, &[key], Doing { layout, ..Default::default() });
            assert_eq!(plain.pad.buttons, pressed, "without the prompt");
        }
    }
}

#[test]
fn the_players_own_keys_do_it_and_are_drawn() {
    let mut b = Bindings::default();
    b.set(Action::Y, Keys::of(b"1"));
    b.set(Action::Reload, Keys::of(b"2"));
    let doing = Doing { offered: shows(LOCKON_NEG, ON_X, &[], Layout::STANDARD), ..Default::default() };
    assert_eq!(does(&b, b"1", doing).pressed.as_slice(), [LOCKON_NEG]);
    assert_eq!(does(&b, b"2", doing).held_back.as_slice(), [LOCKON_NEG]);
    assert_eq!(drawn(&b, doing, Meant::Now, PadControl::X), Some(b'1'));
    assert_eq!(drawn(&b, doing, Meant::Hit, PadControl::X), Some(b'2'));
    // Without a key for Y the next one, and with none at all the button's.
    b.set(Action::Y, Keys::default());
    assert_eq!(does(&b, b"E", doing).pressed.as_slice(), [LOCKON_NEG]);
    b.set(Action::Interact, Keys::default());
    b.set(Action::Shoulder, Keys::default());
    let r = does(&b, b"2", doing);
    assert_eq!((r.pad.buttons, r.held_back.as_slice()), (X, &[][..]));
    assert_eq!(drawn(&b, doing, Meant::Now, PadControl::X), Some(b'2'));
}

/// A key bound to the button itself does whatever the button does.
#[test]
fn a_key_for_the_x_button_goes_on_doing_all_of_it() {
    let mut b = Bindings::default();
    b.set(Action::X, Keys::of(b"U"));
    let doing = Doing { offered: shows(LOCKON_NEG, ON_X, &[], Layout::STANDARD), ..Default::default() };
    for keys in [&b"U"[..], b"UR"] {
        let u = does(&b, keys, doing);
        assert_eq!((u.pad.buttons, u.held_back.as_slice()), (X, &[][..]));
    }
}

#[test]
fn menus_wheels_vehicles_and_the_choice_of_the_character_stay_as_they_are() {
    let b = Bindings::default();
    let offered = shows(LOCKON_NEG, ON_X, &[], Layout::STANDARD);
    let choice = Choice { shown: true, partner: Partner::Lucia };
    for plain in [
        Doing { menu: true, ..Default::default() },
        Doing { wheel: true, ..Default::default() },
        Doing { choice, ..Default::default() },
        Doing { seat: VehicleSeat::Driver, ..Default::default() },
        Doing { seat: VehicleSeat::Passenger, ..Default::default() },
        Doing { seat: VehicleSeat::AircraftPilot, ..Default::default() },
    ] {
        let doing = Doing { offered, ..plain };
        for keys in [&b"F"[..], b"R", b"E", b"X", &[SPACE], &[ALT, b'R'], &[ALT, b'F']] {
            assert_eq!(does(&b, keys, doing), does(&b, keys, plain), "{plain:?} {keys:x?}");
        }
        for button in [PadControl::X, PadControl::Y, PadControl::Right] {
            assert_eq!(drawn(&b, doing, Meant::Now, button), drawn(&b, plain, Meant::Now, button), "{plain:?}");
        }
    }
}

/// The prompt goes as its interaction begins, with the key still down.
#[test]
fn a_key_does_until_it_is_let_go_what_it_did_as_it_went_down() {
    let b = Bindings::default();
    let shown = shows(LOCKON_NEG, ON_X, &[], Layout::STANDARD);
    let mut keys = OfferedKeys::default();
    let mut poll = |offered: Offered, held: &[u8]| {
        let offered = keys.step(&b, offered, |key| held.contains(&key));
        does(&b, held, Doing { offered, ..Default::default() })
    };
    poll(shown, b"");
    assert!(poll(shown, b"F").pressed.has(LOCKON_NEG));
    let after = poll(Offered::default(), b"F");
    assert!(after.pressed.has(LOCKON_NEG) && after.pad.buttons == 0, "no vehicle is entered");
    poll(Offered::default(), b"");
    assert_eq!(poll(Offered::default(), b"F").pad.buttons, Y, "pressed again");
    // A prompt that comes while F is down does not take it.
    assert_eq!(poll(shown, b"F").pad.buttons, Y);
    poll(shown, b"");
    // Nor does R begin the interaction, whether it comes or goes.
    assert!(poll(shown, b"R").held_back.has(LOCKON_NEG));
    assert!(poll(Offered::default(), b"R").held_back.has(LOCKON_NEG));
    poll(Offered::default(), b"");
    assert!(poll(Offered::default(), b"R").held_back.as_slice().is_empty());
    let came = poll(shown, b"R");
    assert!(came.held_back.has(LOCKON_NEG) && came.pad.buttons == X);
}

#[test]
fn a_text_names_the_key_of_the_control_it_is_about() {
    let b = Bindings::default();
    for (layout, code) in layouts() {
        let plain = Doing { layout, ..Default::default() };
        let shown = Doing { offered: shows(LOCKON_NEG, code, &[], layout), ..plain };
        let beside = Doing { offered: shows(LOCKON_NEG, code, &[ON_Y], layout), ..plain };
        for (doing, key) in [(plain, b'F'), (shown, b'F'), (beside, b'E')] {
            for text in ["INPUT_INTERACT_LOCKON_NEG|PromptId=1", "INPUT_INTERACT_NEG", "INPUT_SHOVE~ to push"] {
                assert_eq!(drawn(&b, doing, Meant::of(text.as_bytes()), on_screen(code)), Some(key), "{text}");
            }
            for text in ["INPUT_RELOAD", "INPUT_MELEE_ATTACK~ to hit", "INPUT_MELEE_ATTACK_HOLD_ON", "INPUT_THROW_CANCEL"] {
                assert_eq!(drawn(&b, doing, Meant::of(text.as_bytes()), on_screen(code)), Some(b'R'), "{text}");
            }
        }
    }
}

#[test]
fn the_interactions_fit_where_they_are_asked_for() {
    assert!(INTERACTIONS.len() <= 16);
    assert_eq!((INTERACTIONS[0], LOCKON_NEG), (0x424B_D2D2, 0x26A1_8F47));
}
