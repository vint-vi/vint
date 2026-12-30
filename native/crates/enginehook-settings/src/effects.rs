//! The screen effects the title draws, which the port can leave out. They are
//! no settings of the title: four change the title's programs before they are
//! translated, one changes its code at boot. `on` keeps the effect, `off`
//! leaves it out (next launch).

use enginehook_text::t;

/// One screen effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Effect {
    /// The blur of what is out of focus (program: the blur circle's size is 0).
    DepthOfField,
    /// The darker corners the final composite draws (program: its own way without).
    Vignette,
    /// The dark gradient at the screen's edges (program: multiplies by 1).
    DarkEdges,
    /// The air that shimmers over heat (program: its own way without).
    HeatHaze,
    /// The darker corners while aiming or moving fast (code at boot).
    AimVignette,
}

impl Effect {
    pub const ALL: [Effect; 5] = [
        Effect::DepthOfField,
        Effect::Vignette,
        Effect::DarkEdges,
        Effect::HeatHaze,
        Effect::AimVignette,
    ];

    /// The key in the settings file.
    pub const fn key(self) -> &'static str {
        match self {
            Effect::DepthOfField => "effect_depth_of_field",
            Effect::Vignette => "effect_vignette",
            Effect::DarkEdges => "effect_dark_edges",
            Effect::HeatHaze => "effect_heat_haze",
            Effect::AimVignette => "effect_aim_vignette",
        }
    }

    /// On without a key: kept as the title draws it. The dark border all around
    /// the screen (the vignette and the dark edges) is left out unless asked for.
    pub const fn default_on(self) -> bool {
        !matches!(self, Effect::Vignette | Effect::DarkEdges)
    }

    /// The name a window shows.
    pub fn label(self) -> &'static str {
        let text = match self {
            Effect::DepthOfField => t::F10_EFFECT_DEPTH_OF_FIELD,
            Effect::Vignette => t::F10_EFFECT_VIGNETTE,
            Effect::DarkEdges => t::F10_EFFECT_DARK_EDGES,
            Effect::HeatHaze => t::F10_EFFECT_HEAT_HAZE,
            Effect::AimVignette => t::F10_EFFECT_AIM_VIGNETTE,
        };
        text.get()
    }

    /// One line of help.
    pub fn about(self) -> &'static str {
        let text = match self {
            Effect::DepthOfField => t::F10_EFFECT_DEPTH_OF_FIELD_ABOUT,
            Effect::Vignette => t::F10_EFFECT_VIGNETTE_ABOUT,
            Effect::DarkEdges => t::F10_EFFECT_DARK_EDGES_ABOUT,
            Effect::HeatHaze => t::F10_EFFECT_HEAT_HAZE_ABOUT,
            Effect::AimVignette => t::F10_EFFECT_AIM_VIGNETTE_ABOUT,
        };
        text.get()
    }

    pub(crate) fn by_key(key: &str) -> Option<Effect> {
        Effect::ALL.into_iter().find(|effect| effect.key() == key)
    }
}

/// Which screen effects are kept on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Effects([bool; Effect::ALL.len()]);

impl Default for Effects {
    fn default() -> Self {
        Effects(Effect::ALL.map(Effect::default_on))
    }
}

impl Effects {
    /// Every effect removed.
    pub const NONE: Effects = Effects([false; Effect::ALL.len()]);

    pub fn on(&self, effect: Effect) -> bool {
        self.0[effect as usize]
    }

    pub fn set(&mut self, effect: Effect, on: bool) {
        self.0[effect as usize] = on;
    }

    /// These switches with `effect` on.
    pub fn with(mut self, effect: Effect) -> Self {
        self.set(effect, true);
        self
    }
}
