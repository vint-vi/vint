//! The keys that choose while the title shows the choice of the character: as
//! long as the key of that choice is held, a few keys are the title's buttons
//! for it and nothing else ([`When::Choosing`]). One key belongs to each of
//! the two characters, though the title has one button that takes the other
//! one: whom it takes is the title's own answer.

use enginehook_keys::bindings::{ACTIONS, Action, Bindings, When};

use super::*;

/// The controls the panel of the choice reads. A key that presses one of their
/// buttons for something else, a jump or a shot, does not choose with it.
pub(super) const CHOICES: [u32; 6] = [CHOOSE_OTHER, CHOOSE_A, CHOOSE_B, CHOOSE_X, CHOOSE_Y, CHOOSE_LB];

/// Whom the title would switch to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Partner {
    /// Not told, or neither of the two.
    #[default]
    Unknown,
    Jason,
    Lucia,
}

impl Partner {
    /// By the hash of the character's name; 0: nobody.
    pub(super) fn of(hash: u32) -> Partner {
        const JASON: u32 = hashed(&["player_jason"]);
        const LUCIA: u32 = hashed(&["player_lucia"]);
        match hash {
            JASON => Partner::Jason,
            LUCIA => Partner::Lucia,
            _ => Partner::Unknown,
        }
    }
}

/// The choice as it is on the screen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Choice {
    pub(super) shown: bool,
    pub(super) partner: Partner,
}

impl Choice {
    /// Whether the key of `action` does something now: that of the character
    /// already played does not. With no answer from the title both keys are
    /// its one button.
    pub(super) fn takes(self, action: Action) -> bool {
        self.shown
            && match action {
                Action::ToJason => self.partner != Partner::Lucia,
                Action::ToLucia => self.partner != Partner::Jason,
                _ => action.about().when == When::Choosing,
            }
    }

    /// Whether `key` belongs to the choice now, and to nothing else.
    pub(super) fn has(self, b: &Bindings, key: u8) -> bool {
        self.shown && keys(b).any(|k| same_key(k, key) || same_key(key, k))
    }
}

/// The keys of a choice, without one that shows it: that one only shows.
pub(super) fn choice_keys(b: &Bindings, action: Action) -> impl Iterator<Item = u8> + '_ {
    let shows = |key: u8| b.keys(Action::SwitchCharacter).iter().any(|k| same_key(k, key) || same_key(key, k));
    b.keys(action).iter().filter(move |&key| !shows(key))
}

fn keys(b: &Bindings) -> impl Iterator<Item = u8> + '_ {
    ACTIONS.iter().filter(|a| a.when == When::Choosing).flat_map(|a| choice_keys(b, a.action))
}

/// A key means what it meant as it went down. One of the choice that is down
/// while the choice comes or goes does nothing until it is let go: it neither
/// chooses by chance nor does its other action after.
#[derive(Debug, Default)]
pub(super) struct ChoiceKeys {
    shown: bool,
    wait: Vec<u8>,
}

impl ChoiceKeys {
    /// Takes a poll: whether the choice is shown and which keys are down.
    pub(super) fn step(&mut self, b: &Bindings, shown: bool, down: impl Fn(u8) -> bool) {
        self.wait.retain(|&key| down(key));
        if std::mem::replace(&mut self.shown, shown) != shown {
            self.wait.extend(keys(b).filter(|&key| down(key)));
        }
    }

    pub(super) fn waits(&self, key: u8) -> bool {
        self.wait.iter().any(|&k| same_key(k, key) || same_key(key, k))
    }
}
