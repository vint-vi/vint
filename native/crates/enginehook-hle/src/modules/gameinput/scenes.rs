//! The scenes of the title that need something of their own from keyboard and
//! mouse: the title made them for the sticks and the triggers of a pad, where a
//! key is only up or down. A row each: the controls that tell it, what the
//! hands move in it, what the mouse wheel does. `scene_hands.rs` plays the
//! rows; the pictures of the prompts follow from them.
//!
//! For a new scene: its controls in [`Asked`], if they are not there, and a row
//! in the family that fits. Elsewhere nothing changes: the other keys go on
//! doing what they do.
//!
//! How the drill and the weights are told apart, and the way back of the
//! drill's push, are those of other ports: see NOTICE.

use enginehook_keys::bindings::Action;

use super::Asked as Q;
use super::*;

/// A pad's trigger.
pub(super) const LT: usize = 0;
pub(super) const RT: usize = 1;

/// Of the way of a trigger, a second: there with the press, gone with it.
pub(super) const AT_ONCE: f32 = f32::INFINITY;

/// What a hand moves in a scene.
#[derive(Debug)]
pub(super) enum Gives {
    /// A key pulls a trigger: so much of the way a second while it is held,
    /// and back once it is let go.
    Trigger { trigger: usize, key: Action, down: f32, back: f32 },
    /// The mouse pushes the stick that moves one of these controls now. It
    /// stays where it was pushed.
    Mouse { of: &'static [Asked] },
    /// The keys that go left and right turn that stick round its edge, unless
    /// the mouse has it. It stays where it was let go, and they do not walk.
    Edge { of: &'static [Asked], degrees_a_second: f32 },
    /// One key moves it one way, the other one back; both or none, not at all.
    Either { keys: [Action; 2], moves: Moves },
}

/// What [`Gives::Either`] moves. The sticks are the one that looks, and are
/// moved in the title's own frames: some it reads by how far they turned since
/// the last one.
#[derive(Clone, Copy, Debug)]
pub(super) enum Moves {
    /// Round the edge, from down to the left.
    Circle { of: [Asked; 2], degrees_a_frame: f32 },
    /// Down and up, so far of the way.
    Tilt { of: [Asked; 2], level: f32 },
    /// The title's controls that each key presses; `on`: the button the title
    /// names for the first.
    Press { controls: [&'static [u32]; 2], on: PadControl },
}

/// Controls at rest while one of the keys, held since a scene was on, has been
/// down for so long: what the key means elsewhere.
#[derive(Debug)]
pub(super) struct Hold {
    pub(super) keys: &'static [Action],
    pub(super) after_us: u64,
    /// Also once the scene is over, until the keys are let go.
    pub(super) outlasts: bool,
    pub(super) controls: &'static [u32],
}

/// Which trigger the mouse wheel sets, a step a notch. It changes no weapon.
#[derive(Clone, Copy, Debug)]
pub(super) enum Wheel {
    PressedLast,
    Always(usize),
}

#[derive(Debug)]
pub(super) struct Scene {
    /// For the log.
    pub(super) name: &'static str,
    /// It is on while all of these are, and one of `any` if there are some. With
    /// neither, while a stick it gives to a hand is.
    pub(super) all: &'static [Asked],
    pub(super) any: &'static [Asked],
    /// Never while one of these is.
    pub(super) without: &'static [Asked],
    /// Once on, it is on as long as these are.
    pub(super) lasts: &'static [Asked],
    /// Only while the reel asks for this ([`TitleControls::reel_asks`]); 0:
    /// whatever it asks for.
    pub(super) reel: u32,
    pub(super) gives: &'static [Gives],
    pub(super) wheel: Option<Wheel>,
    pub(super) holds: &'static [Hold],
}

/// What a row does not say.
const PLAIN: Scene =
    Scene { name: "", all: &[], any: &[], without: &[], lasts: &[], reel: 0, gives: &[], wheel: None, holds: &[] };

/// Scenes of which one is on at a time: the first that fits.
#[derive(Debug)]
pub(super) struct Family {
    pub(super) scenes: &'static [Scene],
    /// One step of a scene may give way to the next with a frame of neither.
    pub(super) gap_us: u64,
}

const A_FRAME_US: u64 = 100_000;

/// While the title is played, in no menu and no wheel; a pause ends them.
///
/// The locks and wires of a car: each stick has to be brought to a spot and to
/// stay there. A step asks for one or both. A crank asks for one stick, turned
/// along a part of its edge or round and round.
pub(super) static LOCKS: Family = Family {
    gap_us: A_FRAME_US,
    scenes: &[
        Scene {
            name: "the lock, the wires or the key of a car",
            gives: &[
                // A quarter turn a second. A finger lets go some 50 ms early or
                // late: that is 5 degrees here, and a short tap moves about as
                // much. Half the edge takes two seconds.
                Gives::Edge { of: &[Q::LockLeftAcross, Q::LockLeftUp], degrees_a_second: 90.0 },
                Gives::Mouse { of: &[Q::LockRightAcross, Q::LockRightUp, Q::LockOneAcross, Q::LockOneUp] },
            ],
            ..PLAIN
        },
        // The title counts the time the stick is less than 45 degrees from a
        // spot that goes from up on the right to down on the right, or back. One
        // key alone is 45 degrees from both ends, and that is not less. The keys
        // go on moving the stick, the mouse does while none is down. Other tasks
        // with these two controls want one of them only and let the player look
        // round: the mouse is the camera's there.
        Scene {
            name: "a stick turned part of the way round",
            all: &[Q::MoveAcross, Q::MoveUp],
            without: &[Q::LookAcross, Q::MenuLeft, Q::Quit, Q::LeftAction],
            gives: &[Gives::Mouse { of: &[Q::MoveAcross, Q::MoveUp] }],
            ..PLAIN
        },
        // The title wants the stick near its edge and some 12 degrees further
        // each time, with less than 0.75 s of rest. The player walks meanwhile
        // with the other one, and there is no camera to turn.
        Scene {
            name: "the right stick turned round and round",
            all: &[Q::TurnRightAcross, Q::TurnRightUp],
            gives: &[Gives::Mouse { of: &[Q::TurnRightAcross, Q::TurnRightUp] }],
            ..PLAIN
        },
        // The same with the stick that walks, which stands still for it: a key
        // held turns it once a second, one each way. Where a thing is looked at
        // from all sides the two controls are on for something else.
        Scene {
            name: "the left stick turned round and round",
            all: &[Q::TurnLeftAcross, Q::TurnLeftUp],
            without: &[Q::InspectAcross, Q::MoveAcross],
            gives: &[Gives::Edge { of: &[Q::TurnLeftAcross, Q::TurnLeftUp], degrees_a_second: 360.0 }],
            ..PLAIN
        },
        // A spot goes round and the stick has to point at it. A context of play
        // has the two as well, with the camera.
        Scene {
            name: "a stick that follows a spot round",
            all: &[Q::FollowAcross, Q::FollowUp],
            without: &[Q::LookAcross],
            gives: &[Gives::Mouse { of: &[Q::FollowAcross, Q::FollowUp] }],
            ..PLAIN
        },
    ],
};

/// The title gives each trigger a level and some room on both sides, and counts
/// only the time spent inside: a first round wants a quarter of the way. A whole
/// pull counts for nothing and later spoils the round. A second and a bit brings
/// a held key through the widest room; short presses or the wheel keep it there.
const PART_WAY: Scene = Scene {
    name: "triggers held part of the way",
    all: &[Q::LeftPull, Q::RightPull, Q::LeftAction, Q::MoveAcross, Q::MoveUp],
    lasts: &[Q::LeftPull, Q::RightPull],
    wheel: Some(Wheel::PressedLast),
    ..PLAIN
};

/// On foot, also where the title counts them as a menu; they wait through a
/// pause, and a button still held as they end does not fire.
pub(super) static TRIGGERS: Family = Family {
    gap_us: A_FRAME_US,
    scenes: &[
        Scene {
            gives: &[
                Gives::Trigger { trigger: LT, key: Action::Aim, down: 0.4, back: 0.3 },
                Gives::Trigger { trigger: RT, key: Action::Fire, down: 0.4, back: 0.3 },
            ],
            ..PART_WAY
        },
        // The right trigger turns the drill. The title wants 0.75 to 0.8 of the
        // way there and takes a whole pull for as good. The left one pushes,
        // from 0.1 of the way to 0.9 as the hole gets deeper, with 0.08 to 0.2
        // to spare, and too far stops the drill. The narrowest stage has 0.16
        // of it: 0.4 s to let go.
        Scene {
            name: "the drill for safes",
            all: &[Q::LeftPull, Q::RightPull],
            any: &[Q::LeftAction, Q::MoveAcross, Q::MoveUp],
            // Its own controls may go off while a trigger is pulled.
            lasts: &[Q::LeftPull, Q::RightPull],
            gives: &[
                Gives::Trigger { trigger: LT, key: Action::Aim, down: 0.4, back: 0.6 },
                Gives::Trigger { trigger: RT, key: Action::Fire, down: AT_ONCE, back: AT_ONCE },
            ],
            wheel: Some(Wheel::Always(LT)),
            ..PLAIN
        },
        // "Hold both to lift and gradually release to lower": a lift counts at
        // the very end of the trigger, and the way back takes 0.4 s. Other
        // scenes have the pair without the control that leaves.
        Scene {
            name: "weights",
            all: &[Q::LeftPull, Q::RightPull, Q::Quit],
            gives: &[
                Gives::Trigger { trigger: LT, key: Action::Aim, down: AT_ONCE, back: 2.5 },
                Gives::Trigger { trigger: RT, key: Action::Fire, down: AT_ONCE, back: 2.5 },
            ],
            wheel: Some(Wheel::PressedLast),
            ..PLAIN
        },
    ],
};

/// The same at the wheel of a car or a boat, where the keys of the pedals are
/// the triggers.
pub(super) static PEDALS: Family = Family {
    gap_us: A_FRAME_US,
    scenes: &[Scene {
        gives: &[
            Gives::Trigger { trigger: LT, key: Action::Back, down: 0.4, back: 0.3 },
            Gives::Trigger { trigger: RT, key: Action::Forward, down: 0.4, back: 0.3 },
        ],
        ..PART_WAY
    }],
};

/// The scenes for the triggers where the player is; the two families share a
/// place in [`FAMILIES`].
pub(super) fn for_triggers(seat: VehicleSeat) -> Option<&'static Family> {
    match seat {
        VehicleSeat::None => Some(&TRIGGERS),
        VehicleSeat::Driver | VehicleSeat::BoatDriver => Some(&PEDALS),
        VehicleSeat::Passenger | VehicleSeat::AircraftPilot => None,
    }
}

const REEL_KEYS: [Action; 2] = [Action::Reel, Action::ReelOut];
const REEL: [Asked; 2] = [Q::ReelAcross, Q::ReelDown];

const ROD: Scene = Scene {
    name: "a fishing rod",
    all: &REEL,
    holds: &[
        // The key that reels in is by default the one that keeps a caught fish,
        // in another pad layout the other one is: it must not answer a question
        // that comes up while it reels.
        Hold { keys: &REEL_KEYS, after_us: 300_000, outlasts: true, controls: &[KEEP_FISH] },
        // Its button would turn the title's own reeling round.
        Hold { keys: &[Action::Reel], after_us: 0, outlasts: false, controls: &[REEL_OUT_TOO] },
    ],
    ..PLAIN
};

/// Wherever the title has a rod out, also where it counts that as a menu of its
/// own. A row for each way of its setting for the reel. The fish, the pull of
/// the line and the time to let go stay the title's.
pub(super) static RODS: Family = Family {
    gap_us: 0,
    scenes: &[
        // The title takes 1 to 90 degrees a frame, 15.5 for the full speed: this
        // is 0.8 of it, on the console a stick turned round once a second.
        Scene {
            reel: 1,
            gives: &[Gives::Either { keys: REEL_KEYS, moves: Moves::Circle { of: REEL, degrees_a_frame: 12.4 } }],
            ..ROD
        },
        Scene {
            reel: 2,
            gives: &[Gives::Either {
                keys: REEL_KEYS,
                moves: Moves::Press { controls: [&[REEL_IN], &[REEL_IN, REEL_OUT_TOO]], on: PadControl::X },
            }],
            ..ROD
        },
        Scene {
            reel: 3,
            gives: &[Gives::Either { keys: REEL_KEYS, moves: Moves::Tilt { of: REEL, level: 0.8 } }],
            ..ROD
        },
    ],
};

/// Every family, [`PEDALS`] in the place of [`TRIGGERS`]. One scene of each may
/// be on.
pub(super) static FAMILIES: [&Family; 3] = [&LOCKS, &TRIGGERS, &RODS];
pub(super) const OF_LOCKS: usize = 0;
pub(super) const OF_TRIGGERS: usize = 1;
pub(super) const OF_RODS: usize = 2;
