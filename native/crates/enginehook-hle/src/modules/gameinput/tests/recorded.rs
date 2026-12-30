//! Short sequences of polls through the scenes, line by line with what came
//! out. The lines were taken from the modules each scene had before the table,
//! and hold it to the same: a press and a release, the wheel, a pause, a gap
//! between two steps, the end.

use enginehook_keys::bindings::Action;

use super::*;

/// Milliseconds since the poll before, what the title is at, the keys held,
/// notches of the wheel, and what the scene makes of it.
type Poll = (u64, &'static str, &'static str, i32, &'static str);

const WEIGHTS_AND_DRILL: &[Poll] = &[
    (8, "weights", "", 0, ""),
    (8, "weights", "Aim", 0, "triggers 1.000 0.000"),
    (8, "weights", "Aim Fire", 0, "triggers 1.000 1.000"),
    (40, "weights", "", 0, "triggers 0.900 0.900"),
    (40, "weights", "", 0, "triggers 0.800 0.800"),
    (8, "weights", "Aim", 0, "triggers 1.000 0.780"),
    (8, "weights", "Aim", -4, "triggers 0.800 0.760"),
    (40, "weights", "Aim", 0, "triggers 0.800 0.660"),
    (40, "weights", "", 0, "triggers 0.700 0.560"),
    (8, "nothing", "Aim", 0, "triggers 1.000 0.540"),
    (8, "pause", "Aim", 0, ""),
    (500, "weights", "", 0, ""),
    (8, "pair", "Aim", 0, "triggers 1.000 0.000"),
    (200, "pair", "Aim", 0, ""),
    (8, "drill", "Aim", 0, "triggers 0.020 0.000"),
    (40, "drill", "Aim", 0, "triggers 0.036 0.000"),
    (500, "pair", "Aim Fire", 0, "triggers 0.056 1.000"),
    (40, "drill", "Fire", 3, "triggers 0.182 1.000"),
    (40, "pair", "Aim Fire", 5, "triggers 0.448 1.000"),
    (40, "pair", "Aim", 0, "triggers 0.448 0.000"),
    (16, "pair", "", 0, "triggers 0.438 0.000"),
    (200, "nothing", "", 0, ""),
    (8, "nothing", "Aim", 0, ""),
];

/// The mouse has pushed its stick to 0.6 right and 0.2 down.
const LOCK: &[Poll] = &[
    (8, "nothing", "Left", 0, "left -1.000 0.000"),
    (8, "both sticks", "", 0, "right 0.600 -0.200"),
    (8, "both sticks", "Left", 0, "left 0.000 -1.000, right 0.600 -0.200"),
    (40, "both sticks", "Left", 0, "left -0.063 -0.998, right 0.600 -0.200"),
    (500, "both sticks", "Left", 0, "left -0.141 -0.990, right 0.600 -0.200"),
    (8, "both sticks", "", 0, "left -0.141 -0.990, right 0.600 -0.200"),
    (40, "both sticks", "Left Right", 0, "left -0.141 -0.990, right 0.600 -0.200"),
    (40, "keys' stick", "Right", 0, "left -0.078 -0.997"),
    (40, "nothing", "Right", 0, "left -0.016 -1.000"),
    (40, "one stick", "", 0, "left 0.600 -0.200"),
    (8, "one stick", "Right", 0, "left 1.000 0.000"),
    (200, "nothing", "", 0, ""),
    (8, "both sticks", "", 0, "right 0.600 -0.200"),
];

/// The mouse alone moves the stick that walks; keys that are down go before it.
const CRANK: &[Poll] = &[
    (8, "nothing", "", 0, ""),
    (8, "crank", "", 0, "left 0.600 -0.200"),
    (8, "crank", "Right", 0, "left 1.000 0.000"),
    (8, "crank", "", 0, "left 0.600 -0.200"),
    (200, "crank and look", "", 0, ""),
    (200, "crank and menu", "", 0, ""),
    (200, "crank to leave", "", 0, ""),
    (8, "crank", "", 0, "left 0.600 -0.200"),
];

/// Turned round and round: the right stick by the mouse while the keys walk, the
/// left one by a key, a turn a second.
const TURNS: &[Poll] = &[
    (8, "turn right stick", "Right", 0, "left 1.000 0.000, right 0.600 -0.200"),
    (200, "nothing", "", 0, ""),
    (8, "turn left stick", "Right", 0, "left 0.000 -1.000"),
    (50, "turn left stick", "Right", 0, "left 0.309 -0.951"),
    (50, "turn left stick", "Right", 0, "left 0.588 -0.809"),
    (50, "turn left stick", "Left", 0, "left 0.309 -0.951"),
    (200, "look at a thing", "Right", 0, "left 1.000 0.000"),
    (8, "follow", "", 0, "right 0.600 -0.200"),
    (200, "follow and look", "", 0, ""),
];

const ROD: &[Poll] = &[
    (8, "nothing", "Reel", 0, ""),
    (8, "turn", "", 0, ""),
    (8, "turn", "Reel", 0, "steer 0.000 1.000 by 12.4, rest out"),
    (290, "turn", "Reel", 0, "steer 0.000 1.000 by 12.4, rest out"),
    (10, "turn", "Reel", 0, "steer 0.000 1.000 by 12.4, rest out keep"),
    (8, "turn", "ReelOut", 0, "steer 0.000 1.000 by -12.4, rest keep"),
    (8, "turn", "Reel ReelOut", 0, "rest out keep"),
    (8, "nothing", "Reel", 0, "rest keep"),
    (500, "nothing", "Reel", 0, "rest keep"),
    (8, "nothing", "", 0, ""),
    (8, "hold", "Reel", 0, "press in, rest out"),
    (8, "hold", "ReelOut", 0, "press in out"),
    (8, "tilt", "Reel", 0, "steer 0.000 0.800 by 0.0, rest out"),
    (8, "tilt", "ReelOut", 0, "steer 0.000 -0.800 by 0.0"),
    (8, "tilt", "", 0, ""),
];

fn asked(at: &str) -> AskedNow {
    use Asked as Q;
    let (left, right) = ([(Q::LockLeftAcross, 0x3010), (Q::LockLeftUp, 0x3011)], [(Q::LockRightAcross, 0x3012), (Q::LockRightUp, 0x3013)]);
    let pair = [(Q::LeftPull, 1), (Q::RightPull, 1)];
    let reel = [(Q::ReelAcross, 0x3012), (Q::ReelDown, 0x3013)];
    let crank = [(Q::MoveAcross, 0x3010), (Q::MoveUp, 0x3011)];
    let (controls, reel) = match at {
        "turn right stick" => (vec![(Q::TurnRightAcross, 0x3012), (Q::TurnRightUp, 0x3013)], 0),
        "turn left stick" => (vec![(Q::TurnLeftAcross, 0x3010), (Q::TurnLeftUp, 0x3011)], 0),
        "look at a thing" => (vec![(Q::TurnLeftAcross, 0x3010), (Q::TurnLeftUp, 0x3011), (Q::InspectAcross, 0x3012)], 0),
        "follow" => (vec![(Q::FollowAcross, 0x3012), (Q::FollowUp, 0x3013)], 0),
        "follow and look" => (vec![(Q::FollowAcross, 0x3012), (Q::FollowUp, 0x3013), (Q::LookAcross, 0x3012)], 0),
        "crank" => (crank.to_vec(), 0),
        "crank and look" => ([&crank[..], &[(Q::LookAcross, 0x3012)]].concat(), 0),
        "crank and menu" => ([&crank[..], &[(Q::MenuLeft, 1)]].concat(), 0),
        "crank to leave" => ([&crank[..], &[(Q::Quit, 1)]].concat(), 0),
        "nothing" | "pause" => (vec![], 0),
        "weights" => ([&pair[..], &[(Q::Quit, 1)]].concat(), 0),
        "drill" => ([&pair[..], &[(Q::LeftAction, 1)]].concat(), 0),
        "pair" => (pair.to_vec(), 0),
        "both sticks" => ([left, right].concat(), 0),
        "keys' stick" => (left.to_vec(), 0),
        "one stick" => (vec![(Q::LockOneAcross, 0x3010)], 0),
        "turn" => (reel.to_vec(), 1),
        "hold" => (reel.to_vec(), 2),
        "tilt" => (reel.to_vec(), 3),
        _ => panic!("{at}"),
    };
    let mut asked = AskedNow { reel, ..AskedNow::default() };
    for (control, code) in controls {
        asked.controls[control as usize] = code;
    }
    asked
}

/// What is not at rest.
fn told(does: &Typed) -> String {
    let PadState { left_trigger, right_trigger, left_x, left_y, right_x, right_y, .. } = does.pad;
    let two = |name: &str, [a, b]: [f32; 2]| (a != 0.0 || b != 0.0).then(|| format!("{name} {a:.3} {b:.3}"));
    let names = |name: &str, few: &Few| {
        let all = [(REEL_IN, "in"), (REEL_OUT_TOO, "out"), (KEEP_FISH, "keep")];
        let named: Vec<&str> = all.into_iter().filter(|&(control, _)| few.has(control)).map(|(_, name)| name).collect();
        (!named.is_empty()).then(|| format!("{name} {}", named.join(" ")))
    };
    let parts = [
        two("triggers", [left_trigger, right_trigger]),
        two("left", [left_x, left_y]),
        two("right", [right_x, right_y]),
        two("steer", does.steer.from).map(|from| format!("{from} by {:.1}", does.steer.degrees_a_frame)),
        names("press", &does.pressed),
        names("rest", &does.held_back),
    ];
    parts.into_iter().flatten().collect::<Vec<_>>().join(", ")
}

/// What the keys do anyway: they walk.
fn walking(held: &dyn Fn(Action) -> bool) -> Typed {
    let one = |action| f32::from(u8::from(held(action)));
    let pad = PadState { left_x: one(Action::Right) - one(Action::Left), ..PadState::default() };
    Typed { pad, ..Typed::default() }
}

fn play(family: &Family, polls: &[Poll]) {
    let (mut hands, mut now) = (SceneHands::default(), 1_000_000);
    for (i, &(ms, at, keys, notches, expected)) in polls.iter().enumerate() {
        now += ms * 1000;
        hands.find(family, true, at == "pause", &asked(at), now);
        let held = |action: Action| keys.split(' ').any(|key| key == format!("{action:?}"));
        let mut does = walking(&held);
        hands.put(&HandsNow { held: &held, mouse: (0.6, -0.2), notches, southpaw: false, now }, &mut does);
        assert_eq!(told(&does), expected, "poll {i}: {at}, {keys}");
    }
}

#[test]
fn weights_and_drill_as_recorded() {
    play(&TRIGGERS, WEIGHTS_AND_DRILL);
}

#[test]
fn locks_as_recorded() {
    play(&LOCKS, LOCK);
}

#[test]
fn the_mouse_turns_a_crank_where_it_has_nothing_else_to_do() {
    play(&LOCKS, CRANK);
}

#[test]
fn a_stick_is_turned_round_by_the_mouse_or_a_key() {
    play(&LOCKS, TURNS);
}

#[test]
fn the_rod_as_recorded() {
    play(&RODS, ROD);
}
