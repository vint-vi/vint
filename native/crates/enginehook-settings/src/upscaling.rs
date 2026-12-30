//! The picture choice while the title runs (output resolution, upscaler,
//! render scale, FSR 4 model): which one runs, which one the menu asks for, and when it may be handed over.
//!
//! No clock and no thread of its own: the hub calls it under its lock and
//! gives it the time.

use std::time::{Duration, Instant};

use crate::model::{Fsr4Model, InternalResolution, Settings, Upscaler};

/// How long the rows rest before a choice is handed over: stepping past
/// values must not pause the game for each of them.
pub const SETTLE: Duration = Duration::from_secs(1);

/// The four rows that make the choice. They are handed over, taken and
/// refused together: the output never waits while the upscaler changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Upscaling {
    pub output: InternalResolution,
    pub upscaler: Upscaler,
    pub render_scale: u8,
    pub fsr4_model: Fsr4Model,
}

impl Upscaling {
    pub fn of(settings: &Settings) -> Upscaling {
        Upscaling {
            output: settings.internal,
            upscaler: settings.upscaler,
            render_scale: settings.render_scale,
            fsr4_model: settings.fsr4_model,
        }
    }

    pub(crate) fn put(self, settings: &mut Settings) {
        settings.internal = self.output;
        settings.upscaler = self.upscaler;
        settings.render_scale = self.render_scale;
        settings.fsr4_model = self.fsr4_model;
    }

    /// Whether both draw the same: the scale and the model count under FSR 4
    /// only.
    pub fn same_picture(self, other: Upscaling) -> bool {
        self.output == other.output
            && self.upscaler == other.upscaler
            && (self.upscaler != Upscaler::Temporal || self == other)
    }
}

/// The choice of a running title.
pub(crate) struct Live {
    running: Upscaling,
    /// The rows ask for another choice since this time.
    changed: Option<Instant>,
    /// Handed to the title, not taken yet.
    asked: Option<Upscaling>,
    /// The menu's line: why a choice waits or was refused.
    pub(crate) note: Option<String>,
}

impl Live {
    /// The boot's choice runs.
    pub(crate) fn new(settings: &Settings) -> Live {
        Live { running: Upscaling::of(settings), changed: None, asked: None, note: None }
    }

    /// What the title runs.
    pub(crate) fn running(&self) -> Upscaling {
        self.running
    }

    /// One of the four rows changed.
    pub(crate) fn change(&mut self, settings: &Settings, now: Instant) {
        let wanted = Upscaling::of(settings);
        self.note = None;
        self.changed = None;
        if !wanted.same_picture(self.asked.unwrap_or(self.running)) {
            self.changed = Some(now);
        }
    }

    /// Whether a choice waits to be handed over.
    pub(crate) fn waits(&self) -> bool {
        self.changed.is_some()
    }

    /// Hands the choice over, once it is settled and the last one was taken.
    pub(crate) fn take(&mut self, settings: &Settings, menu_open: bool, now: Instant) -> bool {
        let Some(since) = self.changed else { return false };
        if self.asked.is_some() || (menu_open && now.duration_since(since) < SETTLE) {
            return false;
        }
        self.changed = None;
        self.note = None;
        self.asked = Some(Upscaling::of(settings));
        true
    }

    /// The title runs the choice handed over.
    pub(crate) fn taken(&mut self) {
        if let Some(asked) = self.asked.take() {
            self.running = asked;
        }
    }

    /// The choice handed over cannot run: the rows go back to the running
    /// one, unless the user already moved on. Answers whether they did.
    pub(crate) fn refused(&mut self, settings: &mut Settings, why: &str, name: &str, now: Instant) -> bool {
        let Some(asked) = self.asked.take() else { return false };
        if Upscaling::of(settings) != asked {
            self.change(settings, now);
            return false;
        }
        self.running.put(settings);
        self.changed = None;
        self.note = Some(enginehook_text::m::f10_status_not_applied(why, name));
        true
    }
}

#[cfg(test)]
#[path = "upscaling_tests.rs"]
mod tests;
