//! The interactions the title puts on the button that reloads and hits. A pad
//! has no other button left for them; here they get the key of the other
//! interactions, and the key that reloads leaves them out: neither does by
//! chance what the other is for. This holds while the title shows a prompt for
//! one of them, on foot.

use enginehook_keys::bindings::{Action, Bindings};

use super::*;

macro_rules! interactions {
    ($($name:literal)* @hash: $($hash:literal)*) => {
        /// The title's controls of interactions that are on the button that
        /// reloads in one of its pad layouts. Those of its menus, of its shops
        /// and of the scripts' own scenes are not here: nothing is hit there.
        pub const INTERACTIONS: &[u32] = &[$(control($name),)* $($hash,)*];
    };
}

interactions! {
    // They follow the button that reloads.
    "INTERACT_NEG" "INTERACT_LOCKON_NEG" "SHOVE"
    // On X in every layout.
    "CONTEXT_X" "CARRIABLE_BREAK_FREE" "EMOTE_GREET"
    // On B in every layout.
    "CONTEXT_B" "HOGTIE" "INTERACT_LOCKON_TRACK_ANIMAL" "EMOTE_TAUNT"
    // Their names are not known. The first three follow the button that
    // reloads, the next two are on X, the last one on B.
    @hash: 0xA9F2_F468 0x264C_5A8E 0xAB8C_1145 0x28CA_46BF 0x71D6_0860 0xBD4D_8186
}

/// What the title's prompts offer, as far as these keys go.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Offered {
    /// A bit for each of [`INTERACTIONS`] that has a prompt on the button that
    /// reloads: the key of [`Offered::action`] presses them.
    pub(super) named: u32,
    /// Those the key that reloads must not press.
    pub(super) kept: u32,
    /// A prompt is on Y, one is on the D-pad's right.
    pub(super) y: bool,
    pub(super) right: bool,
}

impl Offered {
    /// From [`TitleControls::offered`].
    pub(super) fn of((codes, buttons): ([u32; 16], u32), layout: Layout) -> Offered {
        let on = |button: u32| (0..16).any(|i| buttons & 1 << i != 0 && pad_button(0x3000 + i) == button);
        let named = (codes.iter().zip(INTERACTIONS).enumerate())
            .filter(|&(_, (&code, _))| pad_button(code) == layout.reload)
            .fold(0, |all, (i, _)| all | 1 << i);
        Offered { named, kept: named, y: on(Y), right: on(RIGHT) }
    }

    /// The action whose key does them: that of Y as for other interactions. If
    /// Y has a prompt too, the next key that has none.
    pub(super) fn action(self, b: &Bindings) -> Option<Action> {
        [(self.y, Action::Y), (self.right, Action::Interact), (false, Action::Shoulder)]
            .into_iter()
            .find(|&(taken, action)| !taken && !b.keys(action).is_empty())
            .map(|(_, action)| action)
    }

    /// The names of the controls in `bits`.
    pub(super) fn names(bits: u32) -> impl Iterator<Item = u32> {
        INTERACTIONS.iter().enumerate().filter(move |(i, _)| bits & 1 << i != 0).map(|(_, &name)| name)
    }
}

/// A key means what it meant as it went down. The prompt goes away as soon as
/// its interaction begins: a key still down would then enter a vehicle, or hit.
#[derive(Debug, Default)]
pub(super) struct OfferedKeys(Offered);

impl OfferedKeys {
    /// Takes a poll: what the title offers and which keys are down.
    pub(super) fn step(&mut self, b: &Bindings, offered: Offered, down: impl Fn(u8) -> bool) -> Offered {
        let held = [Action::Y, Action::Interact, Action::Shoulder, Action::Reload];
        if held.into_iter().any(|action| b.keys(action).iter().any(&down)) {
            self.0.kept |= offered.kept;
        } else {
            self.0 = offered;
        }
        self.0
    }
}
