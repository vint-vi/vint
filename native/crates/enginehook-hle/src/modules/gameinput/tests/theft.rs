use enginehook_keys::bindings::{Action, Bindings, Keys, MOUSE_MOVES};

use super::*;

const LEFT_AXES: [u32; 2] = [0x3010, 0x3011];
const RIGHT_AXES: [u32; 2] = [0x3012, 0x3013];
const OFF: [u32; 2] = [0; 2];
/// Which stick the mouse has, and which the two keys.
type Task = (Option<Stick>, Option<Stick>);
const BOTH: Task = (Some(Stick::Right), Some(Stick::Left));
const ONE: Task = (Some(Stick::Right), None);
const MOUSE: (f32, f32) = (0.6, 0.8);
const SECOND: u64 = 1_000_000;

fn asked(left: [u32; 2], right: [u32; 2], single: [u32; 2]) -> AskedNow {
    use Asked as Q;
    let mut asked = AskedNow::default();
    let controls = [Q::LockLeftAcross, Q::LockLeftUp, Q::LockRightAcross, Q::LockRightUp, Q::LockOneAcross, Q::LockOneUp];
    for (control, code) in controls.into_iter().zip([left, right, single].concat()) {
        asked.controls[control as usize] = code;
    }
    asked
}

fn task(left: [u32; 2], right: [u32; 2], single: [u32; 2]) -> Option<Task> {
    LOCKS.find(&asked(left, right, single), None).map(|running| (running.mouse, running.keys))
}

/// The title's controls in this task.
fn asked_in((mouse, keys): Task) -> AskedNow {
    let axes = |stick| match stick {
        Some(Stick::Left) => LEFT_AXES,
        Some(Stick::Right) => RIGHT_AXES,
        None => OFF,
    };
    asked(axes(keys), axes(mouse), OFF)
}

fn find(hands: &mut SceneHands, ours: bool, task: Option<Task>, now: u64) -> Option<Task> {
    let asked = task.map_or(asked(OFF, OFF, OFF), asked_in);
    hands.find(&LOCKS, ours, false, &asked, now);
    hands.runs().map(|running| (running.mouse, running.keys))
}

/// One poll in this task; `turn`: the keys that go left and right are down.
fn put(hands: &mut SceneHands, task: Task, southpaw: bool, mouse: (f32, f32), turn: [bool; 2], now: u64, pad: &mut PadState) {
    assert_eq!(find(hands, true, Some(task), now), Some(task));
    let held = |action| (action == Action::Left && turn[0]) || (action == Action::Right && turn[1]);
    let mut does = Typed { pad: *pad, ..Default::default() };
    hands.put(&HandsNow { held: &held, mouse, notches: 0, southpaw, now }, &mut does);
    *pad = does.pad;
}

fn fresh() -> SceneHands {
    SceneHands::default()
}

/// What the default keys walk with.
fn walking(southpaw: bool) -> PadState {
    let walk = PadState { left_y: 1.0, buttons: A, ..Default::default() };
    if southpaw { swapped(walk) } else { walk }
}

fn sticks(pad: PadState) -> [f32; 4] {
    [pad.left_x, pad.left_y, pad.right_x, pad.right_y].map(|v| (v * 1000.0).round() / 1000.0)
}

/// Polls of 10 ms for `ms` with these keys down.
fn turn(hands: &mut SceneHands, keys: [bool; 2], from: u64, ms: u64) -> PadState {
    let mut pad = PadState::default();
    for poll in 1..=ms / 10 {
        pad = PadState::default();
        put(hands, BOTH, false, MOUSE, keys, from + poll * 10_000, &mut pad);
    }
    pad
}

#[test]
fn the_task_is_known_by_the_controls_that_are_on() {
    assert_eq!(task(OFF, OFF, OFF), None);
    assert_eq!(task(LEFT_AXES, RIGHT_AXES, OFF), Some(BOTH));
    assert_eq!(task([0, 0x3011], [0x3012, 0], OFF), Some(BOTH), "one axis of a stick is enough");
    assert_eq!(task(LEFT_AXES, OFF, OFF), Some((None, Some(Stick::Left))));
    assert_eq!(task(OFF, RIGHT_AXES, OFF), Some(ONE));
    assert_eq!(task(OFF, OFF, RIGHT_AXES), Some(ONE));
    let southpaw = (Some(Stick::Left), None);
    assert_eq!(task(OFF, OFF, LEFT_AXES), Some(southpaw), "the title's layout has it on the other stick");
    assert_eq!(task([0x3005, 0], OFF, [0xF000, 0]), None, "no stick");
}

#[test]
fn it_ends_with_the_task_a_menu_or_a_pad() {
    let mut hands = fresh();
    assert_eq!(find(&mut hands, true, None, 5 * SECOND), None);
    assert_eq!(find(&mut hands, true, Some(BOTH), 5 * SECOND), Some(BOTH));
    turn(&mut hands, [true, false], 5 * SECOND, 500);
    // A frame between two steps does not let go of the sticks.
    assert_eq!(find(&mut hands, true, None, 5 * SECOND + 50_000), Some(BOTH));
    assert_eq!(find(&mut hands, true, Some(ONE), 5 * SECOND + 60_000), Some(ONE));
    assert_eq!(find(&mut hands, true, None, 5 * SECOND + 170_000), None);
    // The next one starts with the stick at rest.
    find(&mut hands, true, Some(BOTH), 9 * SECOND);
    assert_eq!(sticks(turn(&mut hands, [false; 2], 9 * SECOND, 10))[..2], [0.0, 0.0]);
    // A pad in use, or a menu: at once, and nothing is found.
    assert_eq!(find(&mut hands, false, Some(BOTH), 9 * SECOND + 1), None);
    assert_eq!(find(&mut hands, true, None, 9 * SECOND + 2), None);
}

#[test]
fn with_two_sticks_the_keys_turn_one_and_the_mouse_has_the_other() {
    let mut hands = fresh();
    let at_rest = sticks(turn(&mut hands, [false; 2], SECOND, 100));
    assert_eq!(at_rest, [0.0, 0.0, 0.6, 0.8]);
    let first = turn(&mut hands, [false, true], 2 * SECOND, 10);
    assert_eq!(sticks(first), [0.0, -1.0, 0.6, 0.8], "from straight down");
    // A quarter a second, up its own side.
    let right = turn(&mut hands, [false, true], 2 * SECOND + 10_000, 1000);
    assert_eq!(sticks(right)[..2], [1.0, 0.0]);
    let kept = turn(&mut hands, [false; 2], 4 * SECOND, 3000);
    assert_eq!(sticks(kept)[..2], [1.0, 0.0], "it stays where it was let go");
    assert_eq!(sticks(turn(&mut hands, [true; 2], 8 * SECOND, 500))[..2], [1.0, 0.0], "both keys");
    // The poll after a pause is no jump: 50 ms of turning at most.
    let mut pad = PadState::default();
    put(&mut hands, BOTH, false, MOUSE, [true, false], 20 * SECOND, &mut pad);
    assert!(pad.left_x > 0.99 && pad.left_y < 0.0 && pad.left_y > -0.09, "{pad:?}");
    let left = turn(&mut hands, [true, false], 20 * SECOND, 1950);
    assert_eq!(sticks(left)[..2], [-1.0, 0.0]);
}

#[test]
fn walking_keys_do_not_push_the_sticks_of_the_hands() {
    for southpaw in [false, true] {
        let mut pad = walking(southpaw);
        put(&mut fresh(), BOTH, southpaw, MOUSE, [false; 2], SECOND, &mut pad);
        assert_eq!((sticks(pad), pad.buttons), ([0.0, 0.0, 0.6, 0.8], A), "{southpaw}");
    }
    // The keys alone: the mouse has no stick.
    let mut pad = walking(false);
    put(&mut fresh(), (None, Some(Stick::Left)), false, MOUSE, [false; 2], SECOND, &mut pad);
    assert_eq!(sticks(pad), [0.0; 4]);
}

#[test]
fn with_one_stick_the_mouse_has_it_and_the_keys_still_walk() {
    let placed = |task, southpaw| {
        let mut pad = walking(southpaw);
        put(&mut fresh(), task, southpaw, MOUSE, [true, false], SECOND, &mut pad);
        sticks(pad)
    };
    assert_eq!(placed(ONE, false), [0.0, 1.0, 0.6, 0.8]);
    assert_eq!(placed((Some(Stick::Left), None), true), [0.6, 0.8, 0.0, 1.0]);
    // The keys of the look stick push it, as they do elsewhere.
    let mut pad = PadState { right_x: 1.0, ..Default::default() };
    put(&mut fresh(), ONE, false, MOUSE, [false; 2], SECOND, &mut pad);
    assert_eq!(sticks(pad), [0.0, 0.0, 1.0, 0.0]);
}

#[test]
fn the_pictures_are_the_mouse_and_the_two_keys_while_it_runs() {
    use PadControl as C;
    let mut b = Bindings::default();
    b.set(Action::Right, Keys::of(&[b'F']));
    let pictures = |task: Option<Task>, layout| {
        let mut scenes = Doing::default().scenes;
        scenes[OF_LOCKS] = task.map(|task| LOCKS.find(&asked_in(task), None).unwrap());
        let found = keys_of_buttons(&b, Doing { scenes, layout, ..Default::default() });
        move |control| found.iter().find(|(c, _)| *c == control).map(|(_, keys)| keys.clone())
    };
    let southpaw = Layout::of([0x3007, 0x3006, 0x300D, 0x3005, 0x3009]);
    let mouse = Some(vec![MOUSE_MOVES]);
    for layout in [Layout::STANDARD, southpaw] {
        let of = pictures(Some(BOTH), layout);
        for direction in [C::RightStickUp, C::RightStickDown, C::RightStickLeft, C::RightStickRight] {
            assert_eq!(of(direction), mouse);
        }
        assert_eq!((of(C::LeftStickLeft), of(C::LeftStickRight)), (Some(vec![b'A']), Some(vec![b'F'])));
        assert_eq!((of(C::LeftStickUp), of(C::LeftStickDown)), (None, None));
        assert!(of(C::Y).is_some(), "the buttons keep their keys");
    }
    let one = pictures(Some(ONE), Layout::STANDARD);
    assert_eq!((one(C::RightStickUp), one(C::LeftStickUp)), (mouse.clone(), Some(vec![b'W'])));
    let other = pictures(Some((Some(Stick::Left), None)), southpaw);
    assert_eq!((other(C::LeftStickUp), other(C::RightStickUp)), (mouse, Some(vec![b'W'])));
    let without = pictures(None, Layout::STANDARD);
    assert_eq!((without(C::RightStickUp), without(C::LeftStickUp)), (None, Some(vec![b'W'])));
}
