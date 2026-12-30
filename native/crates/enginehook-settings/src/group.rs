//! How the two interfaces (the F10 menu and the launcher) sort and mark the
//! settings of [`crate::knobs::KNOBS`]: the group a setting is listed under,
//! and what the running title does with it.

use enginehook_text::{Text, t};

use crate::knobs::Knob;
use crate::model::Field;

/// The heading a setting is listed under. The order here is the order shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    Light,
    Shadows,
    RayTracing,
    Reflections,
    Water,
    /// Fog and air.
    Air,
    World,
    Textures,
    /// Hair and particles.
    Hair,
    /// Camera effects.
    Camera,
    Population,
    /// The title's artificial intelligence.
    Ai,
    Physics,
    Audio,
    /// The work of the graphics card itself (queues, shading rate).
    Gpu,
    /// Screen, window and the rest of the system.
    System,
    /// The port's own switches of [`crate::effects`]; no title setting.
    ScreenEffects,
}

impl Group {
    pub const ALL: [Group; 17] = [
        Group::Light,
        Group::Shadows,
        Group::RayTracing,
        Group::Reflections,
        Group::Water,
        Group::Air,
        Group::World,
        Group::Textures,
        Group::Hair,
        Group::Camera,
        Group::Population,
        Group::Ai,
        Group::Physics,
        Group::Audio,
        Group::Gpu,
        Group::System,
        Group::ScreenEffects,
    ];

    pub fn label(self) -> &'static str {
        let text = match self {
            Group::Light => t::F10_GROUP_LIGHT,
            Group::Shadows => t::F10_GROUP_SHADOWS,
            Group::RayTracing => t::F10_GROUP_RAY_TRACING,
            Group::Reflections => t::F10_GROUP_REFLECTIONS,
            Group::Water => t::F10_GROUP_WATER,
            Group::Air => t::F10_GROUP_AIR,
            Group::World => t::F10_GROUP_WORLD,
            Group::Textures => t::F10_GROUP_TEXTURES,
            Group::Hair => t::F10_GROUP_HAIR,
            Group::Camera => t::F10_GROUP_CAMERA,
            Group::Population => t::F10_GROUP_POPULATION,
            Group::Ai => t::F10_GROUP_AI,
            Group::Physics => t::F10_GROUP_PHYSICS,
            Group::Audio => t::F10_GROUP_AUDIO,
            Group::Gpu => t::F10_GROUP_GPU,
            Group::System => t::F10_GROUP_SYSTEM,
            Group::ScreenEffects => t::F10_GROUP_SCREEN_EFFECTS,
        };
        text.get()
    }
}

/// Where a setting is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Page {
    /// The safe and useful ones.
    Graphics,
    /// The first section of the Advanced page: they work, with a risk.
    Advanced,
    /// Its second section, closed at first: shown with the title's value and
    /// the reason, never changed.
    Unsupported,
}

impl Page {
    /// The place of `knob`, from its own fields.
    pub const fn of(knob: &Knob) -> Page {
        match knob.state {
            State::NoEffect(_) | State::Locked(_) => Page::Unsupported,
            State::Works | State::Elsewhere(..) if knob.advanced.is_some() => Page::Advanced,
            State::Works | State::Elsewhere(..) => Page::Graphics,
        }
    }
}

/// What the running title does with a setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// The title reads it.
    Works,
    /// This version of the title does nothing with it: shown, not changed. The
    /// text says why, one menu line.
    NoEffect(Text),
    /// The port's own setting decides this: selecting the row leads there. The
    /// text says so, one menu line.
    Elsewhere(Field, Text),
    /// It cannot be changed. The text says why, one menu line.
    Locked(Text),
}

impl State {
    /// Whether the user can choose a value.
    pub const fn adjustable(self) -> bool {
        matches!(self, State::Works)
    }

    /// Why the row is not an ordinary one, one menu line.
    pub fn why(self) -> Option<&'static str> {
        match self {
            State::Works => None,
            State::NoEffect(why) | State::Elsewhere(_, why) | State::Locked(why) => Some(why.get()),
        }
    }
}
