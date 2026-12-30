//! The consoles' own settings as one quick choice.
//!
//! The values are the title's own for each console, a fixed table
//! (`profiles_table.rs`).

use crate::knobs::{KNOB_COUNT, KNOBS};
use crate::model::Settings;

#[path = "profiles_table.rs"]
mod table;

/// A console the title has a preset for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Profile {
    SeriesS,
    SeriesX,
    Ps5,
    Ps5Pro,
}

/// The console the title runs as here: its preset is what "Title's own" means.
pub const RUNNING: Profile = Profile::SeriesX;

impl Profile {
    pub const ALL: [Profile; 4] = [Profile::SeriesS, Profile::SeriesX, Profile::Ps5, Profile::Ps5Pro];

    pub const fn label(self) -> &'static str {
        match self {
            Profile::SeriesS => "Xbox Series S",
            Profile::SeriesX => "Xbox Series X",
            Profile::Ps5 => "PS5",
            Profile::Ps5Pro => "PS5 Pro",
        }
    }

    /// The settings file's value.
    pub const fn key(self) -> &'static str {
        match self {
            Profile::SeriesS => "series-s",
            Profile::SeriesX => "series-x",
            Profile::Ps5 => "ps5",
            Profile::Ps5Pro => "ps5-pro",
        }
    }

    /// The choice of each row that can be set, by [`KNOBS`] index; `None`: the
    /// console's preset does not name it, so it stays the title's own. A row
    /// whose value is not one of its choices is left out.
    pub fn choices(self) -> Vec<(usize, Option<u8>)> {
        let rows = KNOBS.iter().enumerate().filter(|(_, knob)| knob.state.adjustable());
        rows.filter_map(|(index, knob)| match value(self, index) {
            None => Some((index, None)),
            Some(bits) => knob.kind.choice_of_bits(bits).map(|choice| (index, Some(choice))),
        })
        .collect()
    }

    /// The rows the console's preset names that [`Settings::set_profile`] leaves
    /// alone: this version does nothing with them, or the value is not one of
    /// the row's choices. A row another setting of ours decides is not one.
    pub fn left_out(self) -> Vec<usize> {
        let rows = KNOBS.iter().enumerate().filter(|(_, knob)| !matches!(knob.state, crate::group::State::Elsewhere(..)));
        rows.filter(|(index, knob)| {
            value(self, *index).is_some_and(|bits| !knob.state.adjustable() || knob.kind.choice_of_bits(bits).is_none())
        })
        .map(|(index, _)| index)
        .collect()
    }
}

/// The table's rows by [`KNOBS`] index.
static BY_KNOB: [[Option<u32>; Profile::ALL.len()]; KNOB_COUNT] = by_knob(table::ROWS);

/// Puts each row where its setting is, found by name. A name no setting has
/// stops the build (the index runs past the end).
const fn by_knob(rows: &[table::Row]) -> [[Option<u32>; Profile::ALL.len()]; KNOB_COUNT] {
    let mut out = [[None; Profile::ALL.len()]; KNOB_COUNT];
    let mut row = 0;
    while row < rows.len() {
        let mut index = 0;
        while !same(KNOBS[index].key.as_bytes(), rows[row].0.as_bytes()) {
            index += 1;
        }
        out[index] = rows[row].1;
        row += 1;
    }
    out
}

const fn same(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut at = 0;
    while at < a.len() {
        if a[at] != b[at] {
            return false;
        }
        at += 1;
    }
    true
}

/// The raw value `profile`'s preset gives row `index`; `None`: it does not name
/// it.
fn value(profile: Profile, index: usize) -> Option<u32> {
    BY_KNOB.get(index)?[profile as usize]
}

/// The value the title's preset for this console gives row `index`; `None` when
/// it names none.
pub fn shipped(index: usize) -> Option<u32> {
    value(RUNNING, index)
}

/// The value row `index` has in the game with `choice`: the choice's, else what
/// the title ships for it. `None`: left to the title, and no table names what
/// that is.
pub(crate) fn in_force(index: usize, choice: Option<u8>) -> Option<u32> {
    let knob = &KNOBS[index];
    choice.and_then(|choice| knob.kind.bits(choice)).or_else(|| shipped(index)).or(knob.own).or_else(|| knob.kind.noted_default())
}

impl Settings {
    /// Sets every row that can be set to what `profile`'s console runs, and a
    /// row its preset does not name to the title's own. Resolution, frame cap
    /// and every other setting of the port stay. Answers the rows the preset
    /// names that could not be set ([`Profile::left_out`]).
    pub fn set_profile(&mut self, profile: Profile) -> Vec<usize> {
        for (index, choice) in profile.choices() {
            self.title[index] = choice;
        }
        self.console_profile = Some(profile);
        profile.left_out()
    }

    /// The console these settings are the same as: the chosen one while its rows
    /// match, else the first that does. `None`: none of them.
    pub fn profile(&self) -> Option<Profile> {
        let chosen = self.console_profile.into_iter();
        chosen.chain([RUNNING]).chain(Profile::ALL).find(|profile| self.is_like(*profile))
    }

    /// A row left to the title counts as what the title ships for it.
    fn is_like(&self, profile: Profile) -> bool {
        profile.choices().into_iter().all(|(index, choice)| in_force(index, self.title[index]) == in_force(index, choice))
    }
}

#[cfg(test)]
#[path = "profiles_tests.rs"]
mod tests;
