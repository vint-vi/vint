//! The choice of the character: Alt shows it, and two keys, one for each
//! character, are the title's one button that takes the other one.

use enginehook_keys::bindings::{ACTIONS, Action, Bindings, Keys, Meant, When};

use super::*;

const ALT: u8 = 0xA4;
const TAB: u8 = 0x09;
const MOUSE4: u8 = 5;
const MOUSE5: u8 = 6;
const JASON: u32 = 0x072B_3FF4;
const LUCIA: u32 = 0xD058_819F;
const SEATS: [VehicleSeat; 5] = [
    VehicleSeat::None,
    VehicleSeat::Driver,
    VehicleSeat::BoatDriver,
    VehicleSeat::Passenger,
    VehicleSeat::AircraftPilot,
];

/// The polls as the host takes them: whom the title would switch to, where
/// the player sits, and the keys down in each poll.
struct Polls {
    b: Bindings,
    partner: u32,
    seat: VehicleSeat,
    keys: ChoiceKeys,
}

impl Polls {
    fn new(partner: u32, seat: VehicleSeat) -> Polls {
        Polls { b: Bindings::default(), partner, seat, keys: ChoiceKeys::default() }
    }

    fn poll(&mut self, held: &[u8]) -> Typed {
        let states: Vec<KeyState> = held.iter().filter(|&&k| k >= 8).map(|&k| key(k)).collect();
        let down = |k: u8| if is_mouse_button(k) { held.contains(&k) } else { key_down(&states, k) };
        let shown = self.b.keys(Action::SwitchCharacter).iter().any(down);
        let choice = Choice { shown, partner: Partner::of(self.partner) };
        self.keys.step(&self.b, shown, down);
        typed(&self.b, |k| down(k) && !self.keys.waits(k), Doing { seat: self.seat, choice, ..Default::default() })
    }

    /// Alt, then `chosen` with it.
    fn choose(&mut self, chosen: u8) -> Typed {
        self.poll(&[]);
        self.poll(&[ALT]);
        self.poll(&[ALT, chosen])
    }
}

/// The panel's control on `button`.
fn chosen(button: u32) -> Option<u32> {
    [(RIGHT_SHOULDER, CHOOSE_OTHER), (A, CHOOSE_A), (B, CHOOSE_B), (X, CHOOSE_X), (Y, CHOOSE_Y)]
        .into_iter()
        .find_map(|(on, name)| (on == button).then_some(name))
}

/// `name` alone is chosen, if any.
fn chooses(does: &Typed, name: Option<u32>, about: &str) {
    for choice in CHOICES {
        assert_eq!((does.pressed.has(choice), does.held_back.has(choice)), (name == Some(choice), name != Some(choice)), "{about} {choice:#x}");
    }
}

/// The choice stays on the screen and `buttons` alone are pressed.
fn only_chooses(does: &Typed, buttons: u32, about: &str) {
    assert_eq!(does.pad, PadState { buttons, ..Default::default() }, "{about}");
    assert!(does.pressed.has(SWITCH_CHARACTER), "{about}");
    assert_eq!(does.pressed.as_slice().len(), 1 + usize::from(buttons != 0), "{about}");
    chooses(does, chosen(buttons), about);
    assert!(!does.held_back.has(SWITCH_CHARACTER) && !does.lights && !does.first_person, "{about}");
}

#[test]
fn each_character_has_a_side_button_and_a_letter_everywhere() {
    for seat in SEATS {
        for (partner, takes) in [(JASON, [b'Q', MOUSE4]), (LUCIA, [b'E', MOUSE5])] {
            for key in [b'Q', MOUSE4, b'E', MOUSE5] {
                let wanted = if takes.contains(&key) { RIGHT_SHOULDER } else { 0 };
                only_chooses(&Polls::new(partner, seat).choose(key), wanted, &format!("{seat:?} {partner:#x} {key:#x}"));
            }
        }
    }
}

/// Without an answer of the title both are its one button.
#[test]
fn both_keys_switch_while_the_title_does_not_say_to_whom() {
    for partner in [0, 0x1234] {
        for key in [b'Q', MOUSE4, b'E', MOUSE5] {
            only_chooses(&Polls::new(partner, VehicleSeat::None).choose(key), RIGHT_SHOULDER, "not told");
        }
    }
}

#[test]
fn the_other_choices_have_keys_beside_these() {
    for seat in SEATS {
        for (key, button) in [(b'X', X), (b'F', Y), (b'G', B), (b'T', A)] {
            only_chooses(&Polls::new(LUCIA, seat).choose(key), button, &format!("{seat:?} {key:#x}"));
        }
    }
}

/// Who walks or drives goes on, and Alt alone does what it did.
#[test]
fn the_other_keys_go_on_while_the_choice_is_shown() {
    let mut polls = Polls::new(LUCIA, VehicleSeat::None);
    only_chooses(&polls.poll(&[ALT]), 0, "alone");
    let walks = polls.poll(&[ALT, b'W', 0x20]);
    assert_eq!((walks.pad.left_y, walks.pad.buttons), (1.0, A));
}

/// Jump, reload, crouch, the handbrake, the turn of an aircraft and every shot
/// are on a button of the panel. They go on and choose nothing.
#[test]
fn a_button_pressed_for_something_else_chooses_nothing() {
    let b = Bindings::default();
    let classic = Layout { reload: B, jump: X, sprint: A, crouch: LEFT_STICK, southpaw: false };
    for seat in SEATS {
        for layout in [Layout::STANDARD, classic, Layout { southpaw: true, ..Layout::STANDARD }] {
            let plain = Doing { seat, layout, ..Default::default() };
            let doing = Doing { choice: Choice { shown: true, partner: Partner::Lucia }, ..plain };
            let own = |key: u8| ACTIONS.iter().any(|a| a.when == When::Choosing && a.default.contains(key));
            for key in (1..=0xFE).filter(|&key| key != ALT && key != 0x0D && !own(key)) {
                let with = |doing| typed(&b, |k| same_key(k, key) || k == ALT || k == 0x12, doing);
                let (does, does_alone) = (with(doing), with(plain));
                chooses(&does, None, &format!("{seat:?} {layout:?} {key:#x}"));
                assert_eq!(does.pad, does_alone.pad, "goes on: {seat:?} {layout:?} {key:#x}");
            }
            // With one of its keys it does choose, whatever else is down.
            let asks = typed(&b, |k| matches!(k, 0x12 | 0x20 | b'T'), doing);
            chooses(&asks, Some(CHOOSE_A), "T beside Space");
        }
    }
}

/// The panel must not see the button of a jump as the choice closes, and a
/// short press of a key of the choice counts at once.
#[test]
fn the_panels_controls_rest_a_little_longer_than_the_choice() {
    let mut polls = Polls::new(LUCIA, VehicleSeat::None);
    let mut rest = HeldBack::default();
    let mut poll = |held: &[u8], now: u64| {
        let does = polls.poll(held);
        (does, rest.step(&does.held_back, &does.pressed, does.pad.buttons, now))
    };
    assert!(poll(&[ALT, 0x20], 0).1.has(CHOOSE_A));
    let (does, rest_now) = poll(&[0x20], 10_000);
    assert!(does.pad.buttons == A && rest_now.has(CHOOSE_A), "Alt up first");
    assert!(!poll(&[0x20], 200_000).1.has(CHOOSE_A));
    poll(&[ALT], 300_000);
    let (does, rest_now) = poll(&[ALT, b'T'], 310_000);
    assert!(does.pressed.has(CHOOSE_A) && !rest_now.has(CHOOSE_A));
}

/// By its own control: the button would open the weapon wheel or aim.
#[test]
fn the_partners_weapon_is_taken_without_the_button() {
    for seat in SEATS {
        let does = Polls::new(LUCIA, seat).choose(b'C');
        assert_eq!(does.pad, PadState::default(), "{seat:?}");
        assert_eq!(does.pressed.as_slice().len(), 2, "no look behind: {seat:?}");
        chooses(&does, Some(CHOOSE_LB), "C");
    }
}

#[test]
fn a_key_still_down_as_alt_goes_up_does_nothing_until_it_is_let_go() {
    for seat in SEATS {
        for key in [b'Q', MOUSE4, b'E', MOUSE5, b'X', b'F', b'G', b'T', b'C'] {
            let mut polls = Polls::new(LUCIA, seat);
            polls.choose(key);
            for _ in 0..3 {
                assert_eq!(polls.poll(&[key]), Typed::default(), "{seat:?} {key:#x}");
            }
            polls.poll(&[]);
            let alone = Polls::new(LUCIA, seat).poll(&[key]);
            assert_eq!(polls.poll(&[key]), alone, "its own again: {seat:?} {key:#x}");
        }
        let mut polls = Polls::new(LUCIA, seat);
        for held in [&[ALT][..], &[ALT, b'T'], &[ALT, b'T'], &[b'T'], &[]] {
            assert!(!polls.poll(held).pressed.has(PHONE_CAMERA), "WAiNK stays shut: {seat:?} {held:x?}");
        }
        assert_ne!(Polls::new(LUCIA, seat).poll(b"E"), Typed::default(), "{seat:?}");
    }
}

/// Who holds the horn, a roll or the cover and then Alt has chosen nobody.
#[test]
fn a_key_down_before_alt_chooses_only_once_pressed_again() {
    for seat in SEATS {
        let mut polls = Polls::new(LUCIA, seat);
        polls.poll(b"E");
        only_chooses(&polls.poll(&[ALT, b'E']), 0, "down before");
        polls.poll(&[ALT]);
        only_chooses(&polls.poll(&[ALT, b'E']), RIGHT_SHOULDER, "pressed again");
    }
}

/// Alt+Enter changes the window. The polls give the title no Enter from the
/// moment both are down until it is up, whichever goes first.
#[test]
fn enter_with_alt_is_the_windows_alone() {
    const ENTER: u8 = 0x0D;
    for alt in [ALT, 0xA5] {
        let mut muted = super::super::host::Muted::default();
        let mut title = |held: &[u8]| {
            let held: Vec<(u8, u32)> = held.iter().map(|&k| (k, 0)).collect();
            muted.update(&held, false);
            muted.at_the_window(&held);
            held.iter().map(|&(k, _)| k).filter(|&k| !muted.has(k)).collect::<Vec<u8>>()
        };
        assert_eq!(title(&[ENTER]), [ENTER], "alone it confirms");
        for _ in 0..2 {
            assert_eq!(title(&[alt]), [alt]);
            assert_eq!(title(&[alt, ENTER, b'W']), [alt, b'W']);
            assert!(title(&[ENTER]).is_empty(), "Alt up first");
            assert!(title(&[ENTER]).is_empty());
            assert!(title(&[]).is_empty());
            assert_eq!(title(&[ENTER]), [ENTER], "pressed again");
            // Down before Alt.
            assert_eq!(title(&[alt, ENTER]), [alt]);
            assert_eq!(title(&[alt]), [alt], "Enter up first");
        }
    }
    for seat in SEATS {
        only_chooses(&Polls::new(LUCIA, seat).choose(ENTER), 0, "Alt and Enter");
        // With another key for the choice Enter does not ask the partner either.
        let mut polls = Polls::new(LUCIA, seat);
        polls.b.set(Action::SwitchCharacter, Keys::of(b"U"));
        only_chooses(&polls.poll(&[b'U', ENTER]), 0, "the key of A");
        assert_eq!(polls.poll(&[ENTER]).pad.buttons, A, "without the choice");
    }
}

/// Without the window no key is down; Tab is the window's with Alt.
#[test]
fn a_window_left_with_alt_down_has_chosen_nobody() {
    for seat in SEATS {
        let mut polls = Polls::new(LUCIA, seat);
        for held in [&[ALT][..], &[ALT, TAB], &[], &[], &[ALT, TAB], &[TAB]] {
            let does = polls.poll(held);
            assert_eq!(does.pad.buttons & (RIGHT_SHOULDER | X | Y | B), 0, "{seat:?} {held:x?}");
        }
    }
}

#[test]
fn the_players_own_keys_choose_and_the_key_that_shows_never_does() {
    let mut polls = Polls::new(LUCIA, VehicleSeat::None);
    polls.b.set(Action::ToLucia, Keys::of(&[b'1', b'2']));
    for key in [b'1', b'2'] {
        only_chooses(&polls.choose(key), RIGHT_SHOULDER, "its own");
    }
    let mut polls = Polls::new(JASON, VehicleSeat::None);
    polls.b.set(Action::SwitchCharacter, Keys::of(b"Q"));
    polls.b.set(Action::Rb, Keys::default());
    only_chooses(&polls.poll(b"Q"), 0, "Q shows");
    only_chooses(&polls.poll(&[b'Q', MOUSE4]), RIGHT_SHOULDER, "and does not choose");
}

/// The panel and the title's texts name the letter; a text is read before Alt
/// is down, in any seat and also on a page.
#[test]
fn the_pictures_name_the_letter_that_chooses() {
    let b = Bindings::default();
    for seat in SEATS {
        for (partner, key) in [(JASON, b'Q'), (LUCIA, b'E')] {
            let choice = Choice { shown: false, partner: Partner::of(partner) };
            let there = Doing { seat, choice, ..Default::default() };
            let shown = Doing { choice: Choice { shown: true, ..choice }, ..there };
            let first = |keys: &[(PadControl, Vec<u8>)], button| keys.iter().find(|(c, _)| *c == button).map(|(_, keys)| keys[0]);
            // No text of the choice names A: one that does is about a task.
            assert_eq!(first(&keys_of_buttons(&b, shown), PadControl::A), Some(b'T'), "the panel {seat:?}");
            assert_eq!(first(&keys_of_buttons(&b, shown), PadControl::LeftShoulder), Some(b'C'), "the panel {seat:?}");
            assert_ne!(first(&keys_of_buttons(&b, there), PadControl::LeftShoulder), Some(b'C'), "{seat:?}");
            assert!(keys_of_buttons(&b, shown).iter().all(|(_, keys)| !keys.contains(&0x0D)), "{seat:?}");
            assert_ne!(first(&keys_of_buttons(&b, there), PadControl::A), Some(b'T'), "{seat:?}");
            for (control, button, key) in [
                ("INPUT_SCRIPT_RB", PadControl::RightShoulder, key),
                ("INPUT_SCRIPT_RLEFT", PadControl::X, b'X'),
                ("INPUT_SCRIPT_RUP", PadControl::Y, b'F'),
                ("INPUT_SCRIPT_RRIGHT", PadControl::B, b'G'),
            ] {
                assert_eq!(first(&keys_of_buttons(&b, shown), button), Some(key), "the panel {seat:?} {control}");
                for page in [false, true] {
                    let mut pictured = Pictured::default();
                    pictured.take(&b, there);
                    pictured.take(&b, Doing { menu: page, ..there });
                    let text = &pictured.keys[Meant::of(control.as_bytes()) as usize];
                    assert_eq!(first(text, button), Some(key), "a text {seat:?} {control} {page}");
                }
            }
        }
    }
}

/// WAiNK has a key that is not the phone's: a message on the screen changes
/// what the phone's control opens, and that one is not pressed.
#[test]
fn waink_and_the_phone_have_a_key_each() {
    let on = |key: u8, seat| Polls::new(0, seat).poll(&[key]);
    let waink = on(b'T', VehicleSeat::None);
    assert_eq!((waink.pad, waink.pressed.as_slice()), (PadState::default(), &[PHONE_CAMERA][..]));
    let phone = on(0x26, VehicleSeat::None);
    assert_eq!((phone.pad.buttons, phone.pressed.as_slice()), (UP, &[][..]));
    assert_eq!(ACTIONS.iter().filter(|a| a.default.contains(b'T') && a.when != When::Choosing).count(), 1);
}
