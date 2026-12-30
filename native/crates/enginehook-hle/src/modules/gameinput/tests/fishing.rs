use enginehook_keys::bindings::{Action, Bindings, Keys, Meant};

use super::*;

const SPACE: u8 = 0x20;
const SHIFT: u8 = 0x10;
const SECOND: u64 = 1_000_000;
const IN: [bool; 2] = [true, false];
const OUT: [bool; 2] = [false, true];
const WAYS: [Reel; 3] = [Reel::Turn, Reel::Hold, Reel::Tilt];

/// By the title's setting for the reel.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Reel {
    Turn = 1,
    Hold,
    Tilt,
}

fn asked(reel: u32) -> AskedNow {
    let mut asked = AskedNow { reel, ..AskedNow::default() };
    if reel != 0 {
        asked.controls[Asked::ReelAcross as usize] = 0x3012;
        asked.controls[Asked::ReelDown as usize] = 0x3013;
    }
    asked
}

fn rod(reel: Option<Reel>) -> Option<Running> {
    RODS.find(&asked(reel.map_or(0, |reel| reel as u32)), None)
}

fn at(reel: Option<Reel>) -> Doing {
    let mut doing = Doing::default();
    doing.scenes[OF_RODS] = rod(reel);
    doing
}

/// One poll: which way it turns, what is pressed, what is held back.
fn poll(hands: &mut SceneHands, reel: Option<Reel>, keys: [bool; 2], now: u64) -> (i32, Vec<u32>, Vec<u32>) {
    hands.find(&RODS, true, false, &asked(reel.map_or(0, |reel| reel as u32)), now);
    let held = |action| action == Action::Reel && keys[0] || action == Action::ReelOut && keys[1];
    let mut does = Typed::default();
    hands.put(&HandsNow { held: &held, mouse: (0.3, 0.2), notches: 2, southpaw: false, now }, &mut does);
    assert_eq!(does.pad, PadState::default(), "the pad stays as the keys have it");
    let Steer { controls, from: [across, down], degrees_a_frame } = does.steer;
    let way = match (reel, does.pressed.as_slice()) {
        (Some(Reel::Turn), []) if down != 0.0 => {
            assert_eq!((across, down, degrees_a_frame.abs()), (0.0, 1.0, 12.4));
            degrees_a_frame.signum() as i32
        }
        (Some(Reel::Tilt), []) if down != 0.0 => {
            assert_eq!((across, down.abs(), degrees_a_frame), (0.0, 0.8, 0.0));
            down.signum() as i32
        }
        (Some(Reel::Hold), [REEL_IN]) => 1,
        (Some(Reel::Hold), [REEL_IN, REEL_OUT_TOO]) => -1,
        _ => 0,
    };
    let steers = way != 0 && reel != Some(Reel::Hold);
    assert_eq!(controls, if steers { REEL_CONTROLS } else { [0; 2] });
    assert!(steers || does.steer == Steer::default(), "the stick is the pad's");
    (way, does.pressed.as_slice().to_vec(), does.held_back.as_slice().to_vec())
}

#[test]
fn the_title_says_whether_a_rod_is_out_and_how_it_reels() {
    let row = |i: usize| Some(Running::plain(&RODS.scenes[i]));
    assert_eq!([0, 1, 2, 3, 4].map(|asks| RODS.find(&asked(asks), None)), [None, row(0), row(1), row(2), None]);
}

#[test]
fn one_key_reels_in_and_the_other_lets_out() {
    for reel in WAYS {
        let mut hands = SceneHands::default();
        let holds = reel == Reel::Hold;
        let pressed = |names: &[u32]| if holds { names.to_vec() } else { vec![] };
        // The button of Space would turn the title's own reeling round.
        assert_eq!(poll(&mut hands, Some(reel), IN, SECOND), (1, pressed(&[REEL_IN]), vec![REEL_OUT_TOO]));
        assert_eq!(poll(&mut hands, Some(reel), [false; 2], SECOND + 1), (0, vec![], vec![]), "let go");
        assert_eq!(poll(&mut hands, Some(reel), OUT, SECOND + 2), (-1, pressed(&[REEL_IN, REEL_OUT_TOO]), vec![]));
        assert_eq!(poll(&mut hands, Some(reel), [true; 2], SECOND + 3).0, 0, "both");
    }
}

#[test]
fn with_no_rod_the_keys_do_only_what_they_do_elsewhere() {
    let mut hands = SceneHands::default();
    for keys in [IN, OUT, [true; 2]] {
        for now in [SECOND, 5 * SECOND] {
            assert_eq!(poll(&mut hands, None, keys, now), (0, vec![], vec![]));
        }
    }
    let b = Bindings::default();
    let [plain, rod] = [None, Some(Reel::Turn)].map(|reel| {
        [SPACE, SHIFT, b'A', b'R', 1, 2].map(|key| typed(&b, |bound| bound == key, at(reel)))
    });
    assert_eq!(plain, rod, "the buttons stay: Space keeps a fish, the mouse casts and hooks");
    assert_eq!(rod[0].pad.buttons, A);
}

/// A tap answers whether to keep the fish; the key still held from reeling
/// does not, also when the rod's controls go off with the catch.
#[test]
fn a_key_that_reels_does_not_answer_for_the_caught_fish() {
    let mut hands = SceneHands::default();
    let keeps = |(_, _, held_back): (i32, Vec<u32>, Vec<u32>)| !held_back.contains(&KEEP_FISH);
    let turn = Some(Reel::Turn);
    assert!(keeps(poll(&mut hands, turn, IN, SECOND)));
    assert!(keeps(poll(&mut hands, turn, IN, SECOND + 299_999)));
    assert!(!keeps(poll(&mut hands, turn, IN, SECOND + 300_000)));
    assert!(!keeps(poll(&mut hands, None, IN, 5 * SECOND)));
    assert!(keeps(poll(&mut hands, turn, [false; 2], 5 * SECOND + 1)));
    assert!(keeps(poll(&mut hands, turn, IN, 5 * SECOND + 2)), "pressed anew");
}

#[test]
fn the_pictures_are_the_keys_of_the_reel() {
    use PadControl as C;
    let mut b = Bindings::default();
    let southpaw = Layout::of([0x3007, 0x3006, 0x300D, 0x3005, 0x3009]);
    let of = |b: &Bindings, reel, layout, control| {
        let found = keys_of_buttons(b, Doing { layout, ..at(reel) });
        let all: Vec<_> = found.into_iter().filter(|(c, _)| *c == control).map(|(_, keys)| keys).collect();
        assert!(all.len() < 2, "{control:?} twice");
        all.into_iter().next().unwrap_or_default()
    };
    for (layout, [up, down, left, right]) in [
        (Layout::STANDARD, [C::RightStickUp, C::RightStickDown, C::RightStickLeft, C::RightStickRight]),
        (southpaw, [C::LeftStickUp, C::LeftStickDown, C::LeftStickLeft, C::LeftStickRight]),
    ] {
        let stick = |reel| [up, down, left, right].map(|control| of(&b, reel, layout, control));
        let none = Vec::new;
        assert_eq!(stick(None), [none(), none(), none(), none()]);
        assert_eq!(stick(Some(Reel::Turn)), [none(), none(), vec![SPACE], vec![SHIFT]]);
        assert_eq!(stick(Some(Reel::Tilt)), [vec![SHIFT], vec![SPACE], none(), none()]);
        assert_eq!(of(&b, Some(Reel::Hold), layout, C::X), [SPACE]);
        assert_eq!(of(&b, None, layout, C::X), [b'R']);
        // To cast and to strike, and to keep the fish.
        let trigger = if layout.southpaw { C::LeftTrigger } else { C::RightTrigger };
        assert_eq!(of(&b, Some(Reel::Turn), layout, trigger), [1]);
        assert!(of(&b, Some(Reel::Turn), layout, C::A).contains(&SPACE));
    }
    b.set(Action::Reel, Keys::of(&[b'T']));
    b.set(Action::ReelOut, Keys::default());
    assert_eq!(of(&b, Some(Reel::Turn), Layout::STANDARD, C::RightStickLeft), [b'T']);
    assert_eq!(of(&b, Some(Reel::Turn), Layout::STANDARD, C::RightStickRight), [0_u8; 0]);
    // A text names it by the way the reel is asked for.
    let mut pictured = Pictured::default();
    pictured.take(&b, at(Some(Reel::Tilt)));
    let text = &pictured.keys[Meant::of(b"INPUT_MINIGAME_FISHING_RIGHT_AXI") as usize];
    assert_eq!(text[..], [(C::RightStickDown, vec![b'T'])]);
}
