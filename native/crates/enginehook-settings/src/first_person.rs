//! How wide the title's first person view sees.

/// Degrees across a 16:9 picture on foot, no aim held.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FirstPersonFov {
    /// As the title has it, about 84.
    #[default]
    Title,
    Deg90,
    Deg95,
    Deg100,
    Deg105,
    Deg110,
    Deg120,
}

impl FirstPersonFov {
    pub const ALL: [FirstPersonFov; 7] = [
        FirstPersonFov::Title,
        FirstPersonFov::Deg90,
        FirstPersonFov::Deg95,
        FirstPersonFov::Deg100,
        FirstPersonFov::Deg105,
        FirstPersonFov::Deg110,
        FirstPersonFov::Deg120,
    ];

    /// The value in the settings file.
    pub const fn key(self) -> &'static str {
        match self {
            FirstPersonFov::Title => "title",
            FirstPersonFov::Deg90 => "90",
            FirstPersonFov::Deg95 => "95",
            FirstPersonFov::Deg100 => "100",
            FirstPersonFov::Deg105 => "105",
            FirstPersonFov::Deg110 => "110",
            FirstPersonFov::Deg120 => "120",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            FirstPersonFov::Title => enginehook_text::t::F10_FOV_GAME.get(),
            // Seven texts at most a language.
            _ => enginehook_text::kept(enginehook_text::m::f10_fov_degrees(self.degrees())),
        }
    }

    /// The degrees chosen; 0: the title's own.
    pub const fn degrees(self) -> u8 {
        match self {
            FirstPersonFov::Title => 0,
            FirstPersonFov::Deg90 => 90,
            FirstPersonFov::Deg95 => 95,
            FirstPersonFov::Deg100 => 100,
            FirstPersonFov::Deg105 => 105,
            FirstPersonFov::Deg110 => 110,
            FirstPersonFov::Deg120 => 120,
        }
    }
}
