use enginehook_keys::bindings::{Action, Bindings, Keys};

use super::*;

const NONE: [bool; 6] = [false; 6];
const PAIR: [bool; 6] = [true, true, false, false, false, false];
const WEIGHTS: [bool; 6] = [true, true, true, false, false, false];
const DRILL: [bool; 6] = [true, true, false, true, false, false];
const SECOND: u64 = 1_000_000;

/// The title has these on: both triggers, what leaves a minigame, and the
/// three that only the drill has beside them.
fn asked([left, right, quit, action, across, up]: [bool; 6]) -> AskedNow {
    use Asked as Q;
    let mut asked = AskedNow::default();
    for (control, on) in [
        (Q::LeftPull, left),
        (Q::RightPull, right),
        (Q::Quit, quit),
        (Q::LeftAction, action),
        (Q::MoveAcross, across),
        (Q::MoveUp, up),
    ] {
        asked.controls[control as usize] = u32::from(on);
    }
    asked
}

/// One poll with the button of each trigger down or not.
fn put(hands: &mut SceneHands, held: [bool; 2], notches: i32, now: u64, pad: &mut PadState) {
    let held = |action| (action == Action::Aim && held[LT]) || (action == Action::Fire && held[RT]);
    let mut does = Typed { pad: *pad, ..Default::default() };
    hands.put(&HandsNow { held: &held, mouse: (0.0, 0.0), notches, southpaw: false, now }, &mut does);
    *pad = does.pad;
}

fn at(controls: [bool; 6], now: u64) -> SceneHands {
    let mut hands = SceneHands::default();
    assert!(!hands.find(&TRIGGERS, true, false, &asked(controls), now));
    hands
}

/// Polls of 10 ms for `ms` with these buttons down: the triggers after it.
fn pull(hands: &mut SceneHands, held: [bool; 2], from: u64, ms: u64) -> [f32; 2] {
    let mut pad = PadState::default();
    for poll in 1..=ms / 10 {
        put(hands, held, 0, from + poll * 10_000, &mut pad);
    }
    round(pad)
}

fn round(pad: PadState) -> [f32; 2] {
    [pad.left_trigger, pad.right_trigger].map(|v| (v * 1000.0).round() / 1000.0)
}

#[test]
fn a_task_is_known_by_the_controls_that_are_on() {
    assert!(at(WEIGHTS, SECOND).runs().is_some() && at(DRILL, SECOND).runs().is_some());
    for marker in 3..6 {
        let mut on = PAIR;
        on[marker] = true;
        assert!(at(on, SECOND).runs().is_some());
    }
    assert!(at(PAIR, SECOND).runs().is_none(), "another scene that reads both triggers");
    assert!(at([true, false, true, true, true, true], SECOND).runs().is_none(), "one trigger alone");
    assert!(!SceneHands::default().find(&TRIGGERS, false, false, &asked(WEIGHTS), SECOND));
}

#[test]
fn a_weight_is_lifted_at_once_and_let_down_gradually() {
    let mut hands = at(WEIGHTS, SECOND);
    assert_eq!(pull(&mut hands, [true, true], SECOND, 10), [1.0, 1.0]);
    assert_eq!(pull(&mut hands, [true, true], SECOND + 10_000, 2000), [1.0, 1.0]);
    // Each side alone.
    assert_eq!(pull(&mut hands, [true, false], 4 * SECOND, 200)[0], 1.0);
    let half = pull(&mut hands, [true, false], 4 * SECOND + 200_000, 10)[1];
    assert!((0.35..0.6).contains(&half), "{half}");
    assert_eq!(pull(&mut hands, [true, true], 4 * SECOND + 210_000, 10), [1.0, 1.0], "a new press is whole");
    assert_eq!(pull(&mut hands, [false; 2], 5 * SECOND, 450), [0.0, 0.0]);
}

#[test]
fn the_drill_turns_at_once_and_is_pushed_by_degrees() {
    let mut hands = at(DRILL, SECOND);
    pull(&mut hands, [false; 2], SECOND, 10);
    assert_eq!(pull(&mut hands, [false, true], SECOND + 10_000, 10), [0.0, 1.0]);
    assert_eq!(pull(&mut hands, [true, true], SECOND + 20_000, 1000), [0.4, 1.0]);
    assert_eq!(pull(&mut hands, [false, true], SECOND + 1_020_000, 500), [0.1, 1.0]);
    assert_eq!(pull(&mut hands, [true, false], SECOND + 1_520_000, 3000), [1.0, 0.0]);
    // The poll after a gap is no jump: 50 ms at most.
    assert_eq!(pull(&mut hands, [false; 2], 60 * SECOND, 10), [0.97, 0.0]);
}

/// The narrowest stage of the title's drill is 0.76 with 0.08 to spare on both
/// sides: a hand has the time to let go in it, and the wheel has steps in it.
#[test]
fn the_push_can_be_stopped_in_the_narrowest_stage() {
    let mut hands = at(DRILL, SECOND);
    pull(&mut hands, [true, true], SECOND, 10);
    let inside = (1..300_u64)
        .filter(|n| (0.68..=0.84).contains(&pull(&mut hands, [true, true], SECOND + n * 10_000, 10)[LT]))
        .count();
    assert!((35..=45).contains(&inside), "{inside} polls of 10 ms");
}

#[test]
fn the_wheel_sets_the_trigger_pressed_last_and_it_stays_there() {
    // At the drill it is the push, whichever was pressed last.
    for (controls, first, set) in [(WEIGHTS, [true, false], 1), (DRILL, [true, false], LT), (DRILL, [false, true], LT)] {
        let mut hands = at(controls, SECOND);
        pull(&mut hands, first, SECOND, 3000);
        pull(&mut hands, [true, true], 4 * SECOND, 3000);
        let with = |level: f32| std::array::from_fn(|i| if i == set { level } else { 1.0 });
        let mut pad = PadState::default();
        put(&mut hands, [true, true], -6, 7 * SECOND, &mut pad);
        assert_eq!(round(pad), with(0.7));
        assert_eq!(pull(&mut hands, [true, true], 7 * SECOND, 1000), with(0.7));
        put(&mut hands, [true, true], 40, 8 * SECOND + 10_000, &mut pad);
        assert_eq!(round(pad), [1.0, 1.0]);
        // At rest the wheel pulls nothing.
        assert_eq!(pull(&mut hands, [false; 2], 9 * SECOND, 2000), [0.0; 2]);
        put(&mut hands, [false; 2], 5, 11 * SECOND + 10_000, &mut pad);
        assert_eq!(round(pad), [0.0; 2]);
    }
}

#[test]
fn the_drill_lasts_as_long_as_the_pair_also_through_a_pause() {
    let mut hands = at(DRILL, SECOND);
    assert!(!hands.find(&TRIGGERS, true, false, &asked(PAIR), 2 * SECOND) && hands.runs().is_some(), "its own control went off");
    pull(&mut hands, [true, false], 2 * SECOND, 1000);
    assert!(!hands.find(&TRIGGERS, true, true, &asked(NONE), 3 * SECOND));
    assert!(hands.runs().is_none(), "the clicks are the menu's");
    let mut pad = PadState { left_trigger: 0.25, ..Default::default() };
    put(&mut hands, [true; 2], 0, 3 * SECOND, &mut pad);
    assert_eq!(pad.left_trigger, 0.25);
    assert!(!hands.find(&TRIGGERS, true, false, &asked(PAIR), 9 * SECOND) && hands.runs().is_some());
    let after = pull(&mut hands, [true, false], 9 * SECOND, 10);
    assert!(after[LT] < 0.1 && after[1] == 0.0, "{after:?}");
}

#[test]
fn its_end_is_told_once() {
    let mut hands = at(WEIGHTS, SECOND);
    assert!(!hands.find(&TRIGGERS, true, false, &asked(NONE), SECOND + 50_000) && hands.runs().is_some(), "a frame between two steps");
    assert!(hands.find(&TRIGGERS, true, false, &asked(NONE), SECOND + 150_000) && hands.runs().is_none());
    assert!(!hands.find(&TRIGGERS, true, false, &asked(NONE), SECOND + 160_000));
    // A pad in use or a vehicle: at once.
    let mut hands = at(WEIGHTS, SECOND);
    assert!(hands.find(&TRIGGERS, false, false, &asked(WEIGHTS), SECOND + 1) && hands.runs().is_none());
}

#[test]
fn the_wheel_changes_no_weapon_meanwhile() {
    let mut wheel = WheelKeys::default();
    wheel.turn(300);
    assert_eq!((wheel.notches(), wheel.notches()), (2, 0));
    assert_eq!(wheel.held(false, SECOND), None);
    wheel.turn(60);
    assert_eq!(wheel.notches(), 1, "half a notch is kept");
}

#[test]
fn the_pictures_are_the_two_mouse_buttons_in_every_layout() {
    let mut b = Bindings::default();
    b.set(Action::Aim, Keys::of(&[b'T']));
    for codes in [[0; 5], [0x3007, 0x3006, 0x300D, 0x3005, 0x3009]] {
        for controls in [WEIGHTS, DRILL] {
            let mut scenes = Doing::default().scenes;
            scenes[OF_TRIGGERS] = TRIGGERS.find(&asked(controls), None);
            assert!(scenes[OF_TRIGGERS].is_some());
            let found = keys_of_buttons(&b, Doing { scenes, layout: Layout::of(codes), ..Default::default() });
            let of = |control| found.iter().filter(|(c, _)| *c == control).map(|(_, keys)| keys.clone()).collect::<Vec<_>>();
            assert_eq!((of(PadControl::LeftTrigger), of(PadControl::RightTrigger)), (vec![vec![b'T']], vec![vec![1]]));
        }
    }
}

const PART_WAY: [bool; 6] = [true, true, false, true, true, true];

/// The title counts the time a trigger spends around a quarter of the way, with
/// a fifth of it to spare.
#[test]
fn a_trigger_can_be_held_part_of_the_way_on_foot_and_at_the_wheel() {
    for (seat, [left, right]) in [
        (VehicleSeat::None, [Action::Aim, Action::Fire]),
        (VehicleSeat::Driver, [Action::Back, Action::Forward]),
        (VehicleSeat::BoatDriver, [Action::Back, Action::Forward]),
    ] {
        let family = for_triggers(seat).unwrap();
        let mut hands = SceneHands::default();
        assert!(!hands.find(family, true, false, &asked(PART_WAY), SECOND));
        assert_eq!(hands.scene().unwrap().scene.pulls().collect::<Vec<_>>(), [left, right]);
        let mut now = SECOND;
        let mut poll = |down: &[Action], notches| {
            now += 10_000;
            let whole = if down.contains(&right) { 1.0 } else { 0.0 };
            let mut does = Typed { pad: PadState { right_trigger: whole, ..Default::default() }, ..Default::default() };
            let held = |action| down.contains(&action);
            hands.put(&HandsNow { held: &held, mouse: (0.0, 0.0), notches, southpaw: false, now }, &mut does);
            does.pad
        };
        let inside = |pad: PadState| (0.05..=0.45).contains(&pad.right_trigger);
        // Held, it goes through the room; one notch of the wheel stops it there.
        assert!((0..50).filter(|_| inside(poll(&[right], 0))).count() > 30, "{seat:?}");
        assert!(inside(poll(&[right], 1)) && (0..300).all(|_| inside(poll(&[right], 0))), "{seat:?}");
        // So do short presses, with no wheel: 0.1 s down, 0.1 s up.
        assert!((0..300).all(|i| inside(poll(&[right][..i / 10 % 2], 0))), "{seat:?}");
        // The other one is the other key's.
        assert_eq!(poll(&[right], 0).left_trigger, 0.0);
        assert!(poll(&[left], 0).left_trigger > 0.0, "{seat:?}");
    }
    assert!(for_triggers(VehicleSeat::Passenger).is_none() && for_triggers(VehicleSeat::AircraftPilot).is_none());
}

/// Whoever drives with the pair on, or with the marks of the drill, keeps the
/// pedals as they are.
#[test]
fn nothing_but_that_scene_changes_the_pedals() {
    for controls in [NONE, PAIR, WEIGHTS, DRILL] {
        assert!(PEDALS.find(&asked(controls), None).is_none());
    }
    let found = PEDALS.find(&asked(PART_WAY), None);
    let mut scenes = Doing::default().scenes;
    scenes[OF_TRIGGERS] = found;
    let doing = Doing { seat: VehicleSeat::Driver, scenes, ..Default::default() };
    let pictures = keys_of_buttons(&Bindings::default(), doing);
    for (control, key) in [(PadControl::LeftTrigger, b'S'), (PadControl::RightTrigger, b'W')] {
        assert!(pictures.contains(&(control, vec![key])), "{control:?}");
    }
}
