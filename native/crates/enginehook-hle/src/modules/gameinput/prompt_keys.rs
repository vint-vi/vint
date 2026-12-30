//! The key each button picture names: the one that presses that button now,
//! with the player's bindings, the pad layout chosen in the title and what
//! the player is doing. The poll works it out when one of these changes; the
//! pictures read the result.
//!
//! A text may name a control of another place than the player's: a page about
//! flying is read while the title counts a menu as open, or on foot. The keys
//! of these controls are worked out beside those of the moment ([`Meant`]).
//!
//! One button means many controls to the title, and some of them have a key of
//! their own here: the button's key holds them back (`presses.rs`). For a text
//! that names one of these the button is not enough ([`own_control`]). Nor is it
//! for the button that reloads and hits: an interaction on it has another key
//! (`offered.rs`).

use enginehook_keys::bindings::{ACTIONS, Action, Bindings, MOUSE_MOVES, Meant, NO_PICTURE};

use super::*;

/// Of the keys of one button: those of the place's own actions come first,
/// then those named after the button, then the others as the file has them.
const NAMED_FIRST: [Action; 21] = [
    Action::A,
    Action::B,
    Action::X,
    Action::Y,
    Action::Lb,
    Action::Rb,
    Action::Ls,
    Action::Rs,
    Action::Menu,
    Action::View,
    Action::PadUp,
    Action::PadDown,
    Action::PadLeft,
    Action::Interact,
    Action::PadRight,
    Action::Aim,
    Action::Fire,
    Action::Left,
    Action::Right,
    Action::Back,
    Action::Forward,
];

/// The stick that looks keeps its own picture: the mouse is what moves it.
/// In a scene of its own [`Running::picture`] says so, and for a text the
/// control it names: [`Meant::Mouse`], [`Meant::RightStick`].
const LOOKS: [Action; 5] =
    [Action::LookUp, Action::LookDown, Action::LookLeft, Action::LookRight, Action::MouseStick];

/// The buttons, triggers and stick directions of `pad`.
fn pressed_on(pad: PadState) -> impl Iterator<Item = PadControl> {
    use PadControl as C;
    let button = move |bit: u32| pad.buttons & bit != 0;
    [
        (C::A, button(A)),
        (C::B, button(B)),
        (C::X, button(X)),
        (C::Y, button(Y)),
        (C::LeftShoulder, button(LEFT_SHOULDER)),
        (C::RightShoulder, button(RIGHT_SHOULDER)),
        (C::LeftStick, button(LEFT_STICK)),
        (C::RightStick, button(RIGHT_STICK)),
        (C::Menu, button(MENU)),
        (C::View, button(VIEW)),
        (C::Up, button(UP)),
        (C::Down, button(DOWN)),
        (C::Left, button(LEFT)),
        (C::Right, button(RIGHT)),
        (C::LeftTrigger, pad.left_trigger > 0.5),
        (C::RightTrigger, pad.right_trigger > 0.5),
        (C::LeftStickUp, pad.left_y > 0.5),
        (C::LeftStickDown, pad.left_y < -0.5),
        (C::LeftStickLeft, pad.left_x < -0.5),
        (C::LeftStickRight, pad.left_x > 0.5),
        (C::RightStickUp, pad.right_y > 0.5),
        (C::RightStickDown, pad.right_y < -0.5),
        (C::RightStickLeft, pad.right_x < -0.5),
        (C::RightStickRight, pad.right_x > 0.5),
    ]
    .into_iter()
    .filter_map(|(control, pressed)| pressed.then_some(control))
}

/// What each key does alone (pure), the best keys first; `looks`: with those
/// that move the right stick.
fn tried_keys(b: &Bindings, doing: Doing, looks: bool) -> Vec<(u8, Typed)> {
    let place = doing.place();
    let chosen = ACTIONS.iter().map(|a| a.action).filter(|&action| doing.choice.takes(action));
    let own = ACTIONS.iter().filter(|a| a.when.only_in(place)).map(|a| a.action);
    let all = chosen.chain(own).chain(NAMED_FIRST).chain(ACTIONS.iter().map(|a| a.action)).filter(|a| looks || !LOOKS.contains(a));
    let mut tried: Vec<(u8, Typed)> = Vec::new();
    for key in all.flat_map(|action| b.keys(action).iter()) {
        if !tried.iter().any(|&(before, _)| before == key) {
            tried.push((key, typed(b, |bound| bound == key || same_key(bound, key), doing)));
        }
    }
    tried
}

/// The keys of each button, the best first.
pub(super) fn keys_of_buttons(b: &Bindings, doing: Doing) -> Vec<(PadControl, Vec<u8>)> {
    // An interaction has the reload button's picture, and the key that does it
    // keeps its other pictures.
    let mut found = buttons_of(&tried_keys(b, Doing { offered: Offered::default(), ..doing }, false));
    if let Some((_, action)) = doing.offers(b).filter(|(offered, _)| offered.named != 0) {
        let button = pressed_on(PadState { buttons: doing.layout.reload, ..Default::default() });
        for button in button {
            found.retain(|(control, _)| *control != button);
            found.push((button, b.keys(action).iter().collect()));
        }
    }
    // This choice has no button of its own to be found by. In the southpaw
    // layout its button is also the one that switches.
    let takes: Vec<u8> = choice_keys(b, Action::TakeWeapon).collect();
    if doing.choice.shown && !doing.layout.southpaw && !takes.is_empty() {
        found.retain(|(control, _)| *control != PadControl::LeftShoulder);
        found.push((PadControl::LeftShoulder, takes));
    }
    for scene in doing.scenes.into_iter().flatten() {
        scene.picture(b, doing.layout.southpaw, &mut found);
    }
    found
}

fn buttons_of(tried: &[(u8, Typed)]) -> Vec<(PadControl, Vec<u8>)> {
    let mut found: Vec<(PadControl, Vec<u8>)> = Vec::new();
    for &(key, does) in tried {
        for control in pressed_on(does.pad) {
            match found.iter_mut().find(|(c, _)| *c == control) {
                Some((_, keys)) => keys.push(key),
                None => found.push((control, vec![key])),
            }
        }
    }
    found
}

/// The keys of `action` on the button that reloads, for a text that names one
/// of that button's controls; without a key, the button's own.
fn on_the_reload_button(b: &Bindings, doing: Doing, action: Option<Action>) -> Vec<(PadControl, Vec<u8>)> {
    let keys: Vec<u8> = action.into_iter().flat_map(|action| b.keys(action).iter()).collect();
    if keys.is_empty() {
        return keys_of_buttons(b, doing);
    }
    pressed_on(PadState { buttons: doing.layout.reload, ..Default::default() }).map(|button| (button, keys.clone())).collect()
}

/// The mouse for every direction of both sticks: the pad layout says which of
/// the two looks.
fn moved_by_mouse() -> Vec<(PadControl, Vec<u8>)> {
    use PadControl as C;
    [
        C::RightStickUp,
        C::RightStickDown,
        C::RightStickLeft,
        C::RightStickRight,
        C::LeftStickUp,
        C::LeftStickDown,
        C::LeftStickLeft,
        C::LeftStickRight,
    ]
    .map(|direction| (direction, vec![MOUSE_MOVES]))
    .to_vec()
}

/// The buttons that a control with a key of its own may be on.
const SINGLE: [PadControl; 16] = {
    use PadControl as C;
    [
        C::A,
        C::B,
        C::X,
        C::Y,
        C::LeftShoulder,
        C::RightShoulder,
        C::LeftTrigger,
        C::RightTrigger,
        C::LeftStick,
        C::RightStick,
        C::Menu,
        C::View,
        C::Up,
        C::Down,
        C::Left,
        C::Right,
    ]
};

/// The place the player is in, or was in before the menu.
const HERE: Option<VehicleSeat> = None;
/// For a control of any place that has no key in this one.
const ELSEWHERE: &[Option<VehicleSeat>] = &[HERE, Some(VehicleSeat::None), Some(VehicleSeat::Driver)];
const ON_FOOT: &[Option<VehicleSeat>] = &[Some(VehicleSeat::None)];

/// The title's control that `meant` is, and where to look for its keys: the
/// first place that has one.
fn own_control(meant: Meant) -> Option<(u32, &'static [Option<VehicleSeat>])> {
    Some(match meant {
        Meant::Now
        | Meant::Flying
        | Meant::Riding
        | Meant::OnFoot
        | Meant::Choosing
        | Meant::Mouse
        | Meant::RightStick
        | Meant::Reel
        | Meant::Interaction
        | Meant::Hit => {
            return None;
        }
        Meant::SwitchCharacter => (SWITCH_CHARACTER, ELSEWHERE),
        Meant::SpecialAbility | Meant::SpecialAbilityToo => (SPECIAL_ABILITY, ELSEWHERE),
        Meant::WeaponWheel => (OPEN_WHEEL, ELSEWHERE),
        Meant::Radar => (RADAR, ELSEWHERE),
        Meant::Throw => (QUICK_THROW_AIM, ON_FOOT),
        Meant::SwapWeapon => (QUICK_SWAP, ON_FOOT),
        Meant::Shoulder => (SWITCH_SHOULDER, ON_FOOT),
        Meant::Dive => (DIVE, ON_FOOT),
        Meant::Parachute => (PARACHUTE, ON_FOOT),
        Meant::VehicleDuck => (VEH_DUCK, &[Some(VehicleSeat::Driver)]),
    })
}

/// The keys that press the title's control `name` when it is on `button`: its
/// own first, then the button's that do not hold it back. A pad presses both
/// sticks for the special ability: the key of one stick does not do it.
fn keys_of_control(tried: &[(u8, Typed)], name: u32, button: PadControl) -> Vec<u8> {
    let own = |does: &Typed| does.pressed.has(name);
    let by_button = |does: &Typed| {
        let one_of_two = name == SPECIAL_ABILITY && matches!(button, PadControl::LeftStick | PadControl::RightStick);
        !one_of_two && !own(does) && !does.held_back.has(name) && pressed_on(does.pad).any(|control| control == button)
    };
    let first = tried.iter().filter(|(_, does)| own(does));
    first.chain(tried.iter().filter(|(_, does)| by_button(does))).map(|&(key, _)| key).collect()
}

/// The keys of the one control `meant` is, on each button; `playing`: what the
/// player does, or did before the menu.
fn keys_of_one(
    b: &Bindings,
    playing: Doing,
    meant: Meant,
    tried: &mut Vec<(VehicleSeat, Vec<(u8, Typed)>)>,
) -> Vec<(PadControl, Vec<u8>)> {
    let Some((name, places)) = own_control(meant) else { return Vec::new() };
    let mut keys_at = |seat: VehicleSeat, button: PadControl| {
        let at = tried.iter().position(|(there, _)| *there == seat).unwrap_or_else(|| {
            tried.push((seat, tried_keys(b, Doing { seat, ..playing }, false)));
            tried.len() - 1
        });
        keys_of_control(&tried[at].1, name, button)
    };
    let mut found = Vec::new();
    for button in SINGLE {
        let mut places = places.iter().map(|place| place.unwrap_or(playing.seat));
        if let Some(keys) = places.find_map(|seat| Some(keys_at(seat, button)).filter(|keys| !keys.is_empty())) {
            // Its picture stands in the place of the first button.
            let drawn = if meant == Meant::SpecialAbilityToo { vec![NO_PICTURE] } else { keys };
            found.push((button, drawn));
        }
    }
    found
}

impl Doing {
    /// What the player does where a control of `meant` is pressed; `seat`: the
    /// last one outside of a menu, which hides it.
    pub(super) fn where_meant(self, meant: Meant, seat: VehicleSeat) -> Doing {
        use VehicleSeat as S;
        let there = match (meant, if self.menu { seat } else { self.seat }) {
            (Meant::Now | Meant::Mouse | Meant::RightStick | Meant::Reel, _) => return self,
            (Meant::Flying, _) => S::AircraftPilot,
            (Meant::Riding, S::None) => S::Driver,
            (Meant::Riding, sits) => sits,
            // The choice is shown wherever the player sits.
            (Meant::Choosing, sits) => {
                let choice = Choice { shown: true, ..self.choice };
                return Doing { seat: sits, wheel: false, menu: false, scenes: Default::default(), choice, ..self };
            }
            (_, _) => S::None,
        };
        // In play the keys of the moment hold for whoever has the control;
        // beside a pilot they are a passenger's.
        let has_it = self.seat == there || meant == Meant::OnFoot || meant == Meant::Flying && self.seat == S::Passenger;
        if !self.menu && has_it {
            return self;
        }
        Doing { seat: there, wheel: false, menu: false, scenes: Default::default(), choice: Choice::default(), offered: Offered::default(), ..self }
    }
}

type Pictures = [Vec<(PadControl, Vec<u8>)>; Meant::ALL.len()];

#[derive(Default)]
pub(super) struct Pictured {
    /// What `keys` was worked out for.
    of: Option<(Bindings, Doing)>,
    /// The last seat outside of a menu.
    seat: VehicleSeat,
    pub(super) keys: Pictures,
}

impl Pictured {
    /// Takes a poll's bindings and situation; whether the keys are others now.
    pub(super) fn take(&mut self, b: &Bindings, doing: Doing) -> bool {
        if self.of.as_ref().is_some_and(|(bindings, was)| *was == doing && bindings == b) {
            return false;
        }
        if !doing.menu {
            self.seat = doing.seat;
        }
        let playing = Doing { seat: self.seat, wheel: false, menu: false, scenes: Default::default(), choice: Choice::default(), offered: Offered::default(), ..doing };
        let mut tried = Vec::new();
        let keys = Meant::ALL.map(|meant| match meant {
            Meant::Mouse => moved_by_mouse(),
            Meant::RightStick => buttons_of(&tried_keys(b, doing, true)),
            // Read with no rod out, a text is about the turning.
            Meant::Reel => {
                let mut found = Vec::new();
                doing.scenes[OF_RODS].unwrap_or(Running::plain(&RODS.scenes[0])).picture(b, doing.layout.southpaw, &mut found);
                found
            }
            Meant::Interaction => on_the_reload_button(b, playing, doing.offered.action(b)),
            Meant::Hit => on_the_reload_button(b, playing, Some(Action::Reload)),
            _ if meant.one_control() => keys_of_one(b, playing, meant, &mut tried),
            _ => keys_of_buttons(b, doing.where_meant(meant, self.seat)),
        });
        self.of = Some((*b, doing));
        let changed = self.keys != keys;
        self.keys = keys;
        changed
    }
}

static PICTURED: Mutex<Pictured> = Mutex::new(Pictured { of: None, seat: VehicleSeat::None, keys: [const { Vec::new() }; Meant::ALL.len()] });
static CHANGES: AtomicU32 = AtomicU32::new(0);

/// Takes a poll's bindings and situation. One poll thread calls it.
pub(super) fn picture_keys(b: &Bindings, doing: Doing) {
    if lock(&PICTURED).take(b, doing) {
        CHANGES.fetch_add(1, Ordering::Release);
    }
}

/// The keys of each button now, for each of [`Meant::ALL`]; none before the
/// first poll.
pub fn prompt_keys() -> [Vec<(PadControl, Vec<u8>)>; Meant::ALL.len()] {
    lock(&PICTURED).keys.clone()
}

/// Another number whenever [`prompt_keys`] says something else.
pub fn prompt_key_changes() -> u32 {
    CHANGES.load(Ordering::Acquire)
}
