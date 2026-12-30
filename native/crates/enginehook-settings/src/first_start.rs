//! What a new player starts with.

use crate::model::{Field, Fsr4Model, InternalResolution, Settings, Upscaler};

/// The F10 status line of a first start on a card without FSR 4 INT8 Lite.
pub const NO_FSR4: enginehook_text::Text = enginehook_text::t::F10_NO_FSR4;

/// The F10 status line of a first start whose own upscaler refused.
pub const OWN_REFUSED: enginehook_text::Text = enginehook_text::t::F10_OWN_REFUSED;

/// What a first start finds behind the FSR 4 calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Found {
    /// The card runs FSR 4 INT8 Lite, by the FidelityFX DLL's own checks.
    Lite,
    /// The user's own upscaler, and it starts on this card.
    Own,
    /// The user's own upscaler, and it does not start.
    OwnRefused,
    /// The shipped DLLs on a card without FSR 4 INT8 Lite.
    Nothing,
}

impl Found {
    /// What the menu says about it, when the title's own upscaler is chosen.
    pub const fn note(self) -> Option<enginehook_text::Text> {
        match self {
            Found::Lite | Found::Own => None,
            Found::OwnRefused => Some(OWN_REFUSED),
            Found::Nothing => Some(NO_FSR4),
        }
    }
}

/// The rows of the picture that nobody has chosen yet: the game's next start
/// decides them, because only it has asked the card. The file says so in place
/// of a value ([`crate::file`]), and the values here mean nothing until then.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Undecided(u8);

impl Undecided {
    pub const NONE: Undecided = Undecided(0);
    pub const ALL: Undecided = Undecided((1 << Undecided::ROWS.len()) - 1);

    /// The rows a first start decides, with their keys in the file.
    const ROWS: [(Field, &'static str); 4] = [
        (Field::Internal, "internal_resolution"),
        (Field::Upscaler, "upscaler"),
        (Field::RenderScale, "render_scale"),
        (Field::Fsr4Model, "fsr4_model"),
    ];

    fn bit(field: Field) -> u8 {
        Undecided::ROWS.iter().position(|row| row.0 == field).map_or(0, |at| 1 << at)
    }

    /// The row of the file's `key`, when a first start decides it.
    pub(crate) fn by_key(key: &str) -> Option<Field> {
        Undecided::ROWS.iter().find(|row| row.1 == key).map(|row| row.0)
    }

    /// Whether a first start decides `field` at all.
    pub fn covers(field: Field) -> bool {
        Undecided::bit(field) != 0
    }

    pub fn has(self, field: Field) -> bool {
        self.0 & Undecided::bit(field) != 0
    }

    pub fn any(self) -> bool {
        self != Undecided::NONE
    }

    pub(crate) fn insert(&mut self, field: Field) {
        self.0 |= Undecided::bit(field);
    }

    /// Somebody chose `field`.
    pub(crate) fn remove(&mut self, field: Field) {
        self.0 &= !Undecided::bit(field);
    }
}

impl Settings {
    /// A new player's, until the first start has decided them.
    pub fn before_first_start() -> Settings {
        Settings { undecided: Undecided::ALL, ..Settings::default() }
    }

    /// Leaves `field` to the next start; the upscaler with its scale and its
    /// model, which are one answer of the card's.
    pub fn leave_to_first_start(&mut self, field: Field) {
        let default = Settings::default();
        match field {
            Field::Internal => self.internal = default.internal,
            Field::Upscaler => {
                self.upscaler = default.upscaler;
                self.leave_to_first_start(Field::RenderScale);
                self.leave_to_first_start(Field::Fsr4Model);
            }
            Field::RenderScale => self.render_scale = default.render_scale,
            Field::Fsr4Model => self.fsr4_model = default.fsr4_model,
            _ => return,
        }
        self.undecided.insert(field);
    }

    /// Whether what is still open hangs on the card: not behind an upscaler
    /// the player chose that every card runs.
    pub fn asks_the_card(&self) -> bool {
        let due = self.undecided;
        due.has(Field::Upscaler) || self.upscaler == Upscaler::Temporal && due.has(Field::Fsr4Model)
    }

    /// Decides what is still open ([`Settings::undecided`]) for a main monitor
    /// of `monitor` pixels ([`crate::monitor::pixels`]) with `found` behind the
    /// FSR 4 calls (`None`: not asked, [`Settings::asks_the_card`]); what the
    /// player chose stays. FSR 4 INT8 Lite, or the user's own upscaler, at the
    /// largest output the monitor shows whole, from at most 2560x1440; without
    /// them the title's own upscaler, at most to 2560x1440.
    pub fn decide(&mut self, monitor: Option<(u32, u32)>, found: Option<Found>) {
        let due = std::mem::take(&mut self.undecided);
        let runs = matches!(found, Some(Found::Lite | Found::Own));
        let without = if due.has(Field::Upscaler) { !runs } else { self.upscaler != Upscaler::Temporal };
        if due.has(Field::Internal) {
            let largest = InternalResolution::largest_on(monitor);
            self.internal = if without { largest.min(InternalResolution::P1440) } else { largest };
        }
        if due.has(Field::Upscaler) {
            self.upscaler = if without { Upscaler::Rockstar } else { Upscaler::Temporal };
        }
        if due.has(Field::RenderScale) {
            // AMD's Quality; its Performance at 5K, which is 2560x1440 as at 4K.
            self.render_scale = if self.internal == InternalResolution::P2880 { 50 } else { 67 };
        }
        if due.has(Field::Fsr4Model) {
            // The user's own upscaler chooses its model by itself.
            self.fsr4_model = if found == Some(Found::Lite) { Fsr4Model::Int8Lite } else { Fsr4Model::Auto };
        }
        self.keep_drawable();
    }

    /// The settings of a first start with nothing chosen before it
    /// ([`Settings::decide`]). Everything else is [`Settings::default`].
    pub fn first_start(monitor: Option<(u32, u32)>, found: Found) -> Settings {
        let mut first = Settings::before_first_start();
        first.decide(monitor, Some(found));
        first
    }
}

#[cfg(test)]
#[path = "first_start_tests.rs"]
mod tests;
