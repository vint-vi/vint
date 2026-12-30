//! Which of the title's graphics settings a game would start with that nobody
//! tested: those whose value in force is not the one the title ships. The
//! launcher asks this before Play, the log says it at each start.

use crate::group::Group;
use crate::knobs::KNOBS;
use crate::model::Settings;
use crate::profiles::{self, Profile};

/// What differs from the title's own graphics.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Untested {
    /// The rows of [`KNOBS`]; never empty.
    pub rows: Vec<usize>,
    /// The preset they are, when they are all of one.
    pub preset: Option<Profile>,
}

impl Untested {
    /// For the log: `preset=ps5-pro rows=hair hair_memory`.
    pub fn told(&self) -> String {
        let rows: Vec<&str> = self.rows.iter().map(|index| KNOBS[*index].key).collect();
        format!("preset={} rows={}", self.preset.map_or("none", Profile::key), rows.join(" "))
    }
}

impl Settings {
    /// The title's graphics that are not as the title ships them; `None`: all
    /// are. The value in force decides, not the way it was chosen. The port's
    /// own settings and the title's sound do not count, nor a row this version
    /// does nothing with.
    pub fn untested(&self) -> Option<Untested> {
        let rows: Vec<usize> = (KNOBS.iter().enumerate())
            .filter(|(index, knob)| {
                let counts = knob.state.adjustable() && knob.group != Group::Audio;
                counts && self.title[*index].is_some() && profiles::in_force(*index, self.title[*index]) != profiles::in_force(*index, None)
            })
            .map(|(index, _)| index)
            .collect();
        (!rows.is_empty()).then(|| Untested { preset: self.profile(), rows })
    }

    /// Gives the rows of [`Settings::untested`] back to the title, and only
    /// those.
    pub fn leave_untested(&mut self) {
        let Some(untested) = self.untested() else { return };
        for index in untested.rows {
            self.title[index] = None;
        }
        self.console_profile = None;
    }
}

#[cfg(test)]
mod tests;
