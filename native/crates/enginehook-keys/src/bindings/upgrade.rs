//! A keys file of older defaults.
//!
//! One of `Format = 2` or `3` only lacks lines: it gets them, and its own stay.
//! But one: R for the partner in danger was the default of `Format = 3`. With
//! Alt, which shows the choice, R belongs to the drivers' overlays.
//!
//! One from before that has no such line. Its lines were all written with the
//! defaults of that time, so a line that still has them is no choice of the
//! player: it gets today's default. A line with other keys is kept, and its
//! keys are taken away from the actions that would share them only now.

use super::{ACTIONS, About, Action, Bindings, Keys, When, file_text, format_line, is_line_of, key_code, with_keys};

/// The defaults the first files were written with.
const FIRST: &[(Action, &str)] = &[
    (Action::Forward, "W"),
    (Action::Back, "S"),
    (Action::Left, "A"),
    (Action::Right, "D"),
    (Action::Fire, "Mouse1"),
    (Action::Aim, "Mouse2"),
    (Action::A, "Shift,Enter"),
    (Action::B, "R,Backspace"),
    (Action::X, "Space,X"),
    (Action::Y, "F"),
    (Action::Lb, "Tab"),
    (Action::Rb, "Q,Mouse5"),
    (Action::Ls, "Ctrl"),
    (Action::Rs, "C,Mouse3"),
    (Action::Focus, "CapsLock,Mouse4"),
    (Action::Menu, "Esc"),
    (Action::View, "V"),
    (Action::PadUp, "Up"),
    (Action::PadDown, "Down"),
    (Action::PadLeft, "Left"),
    (Action::PadRight, "E,Right"),
    (Action::LookUp, "I"),
    (Action::LookDown, "K"),
    (Action::LookLeft, "J"),
    (Action::LookRight, "L"),
    (Action::MouseStick, "Alt"),
    (Action::Handbrake, "Space"),
    (Action::Horn, "N"),
    (Action::LeanForward, "Shift"),
    (Action::LeanBack, "Ctrl"),
    (Action::PitchForward, "Shift"),
    (Action::PitchBack, "Ctrl"),
    (Action::YawLeft, "Q"),
    (Action::YawRight, "E"),
    (Action::AirFire, "Space"),
    (Action::Gear, "G"),
];

fn first_default(action: Action) -> Option<Keys> {
    let (_, keys) = FIRST.iter().find(|(a, _)| *a == action)?;
    Some(Keys::of(&keys.split(',').filter_map(key_code).collect::<Vec<_>>()))
}

/// Whether the key `held` is the one `bound`: a plain Shift, Ctrl or Alt is
/// either of the two.
#[must_use]
pub fn same_key(bound: u8, held: u8) -> bool {
    bound == held || matches!((bound, held), (0x10, 0xA0 | 0xA1) | (0x11, 0xA2 | 0xA3) | (0x12, 0xA4 | 0xA5))
}

fn touches(keys: &Keys, key: u8) -> bool {
    keys.iter().any(|k| same_key(k, key) || same_key(key, k))
}

/// The text of a file of the first defaults with today's; `None`: the file
/// knows today's already.
#[must_use]
pub fn upgraded(old: &str) -> Option<String> {
    match old.lines().find_map(format_line) {
        None => {}
        Some(2 | 3) => return Some(with_new_lines(old)),
        Some(_) => return None,
    }
    // A line that is not there, or cannot be read, reads as today's default.
    let read = Bindings::parse(old).0;
    let chosen = |action: Action| {
        let keys = *read.keys(action);
        first_default(action).is_some_and(|first| keys != first && keys != action.about().default).then_some(keys)
    };
    let mut new = Bindings::default();
    for about in ACTIONS {
        let keys = chosen(about.action).unwrap_or_else(|| {
            let first = first_default(about.action).unwrap_or_default();
            let free = |key: &u8| {
                // The keys of the rod and of the choice are beside the others.
                matches!(about.when, When::Fishing | When::Choosing)
                    || touches(&first, *key) || !ACTIONS.iter().any(|a| chosen(a.action).is_some_and(|keys| touches(&keys, *key)))
            };
            Keys::of(&about.default.iter().filter(free).collect::<Vec<_>>())
        });
        new.set(about.action, keys);
    }
    Some(file_text(&new))
}

/// `old` of `Format = 2` or `3` with a line for every action it does not name. A key
/// it uses at the same time for something else is not in the new line.
fn with_new_lines(old: &str) -> String {
    let named = |about: &&About| old.lines().any(|line| is_line_of(line, about));
    let read = Bindings::parse(old).0;
    let mut new = String::new();
    for line in old.lines() {
        new += if format_line(line).is_some() { "Format = 4" } else { line };
        new.push('\n');
    }
    for about in ACTIONS.iter().filter(|about| !named(about)) {
        let taken = |key: u8| {
            ACTIONS.iter().filter(named).any(|a| a.when.meets(about.when) && touches(read.keys(a.action), key))
        };
        let free: Vec<u8> = about.default.iter().filter(|&key| !taken(key)).collect();
        new = with_keys(&new, about.action, Keys::of(&free));
    }
    let danger = Action::PartnerInDanger.about();
    let today = |key| danger.default.contains(key);
    let taken = ACTIONS.iter().filter(|a| a.action != danger.action && a.when.meets(danger.when)).any(|a| read.keys(a.action).iter().any(today));
    if *read.keys(danger.action) == Keys::of(b"R") && !taken {
        new = with_keys(&new, danger.action, danger.default);
    }
    new
}
