// VINT, 2026-12-30. Renderer controls shared with the launcher.
/// Presentation scheduler selected by the launcher at startup. A legacy
/// EngineHook settings file keeps its original deadline policy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u8)]
pub enum FramePacing {
    #[default]
    EngineHook,
    Immediate,
    Smooth,
    SmoothPlus,
}

impl FramePacing {
    pub const ALL: [Self; 4] = [Self::EngineHook, Self::Immediate, Self::Smooth, Self::SmoothPlus];

    pub const fn key(self) -> &'static str {
        match self {
            Self::EngineHook => "enginehook",
            Self::Immediate => "immediate",
            Self::Smooth => "smooth",
            Self::SmoothPlus => "smooth+",
        }
    }
}

/// Optional synthesized inputs for FSR 4. Preserve any masks the title supplied.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FsrMasks {
    #[default]
    Off,
    Reactive,
    Composition,
    Both,
}

impl FsrMasks {
    pub const ALL: [Self; 4] = [Self::Off, Self::Reactive, Self::Composition, Self::Both];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Reactive => "reactive",
            Self::Composition => "composition",
            Self::Both => "both",
        }
    }
}

/// The launcher requests a denoiser only on specific lighting passes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum RayScope {
    #[default]
    Auto = 0,
    Opaque = 1,
    Water = 2,
    Glass = 4,
    All = 7,
}

impl RayScope {
    pub const ALL: [Self; 5] = [Self::Auto, Self::Opaque, Self::Water, Self::Glass, Self::All];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Opaque => "opaque",
            Self::Water => "water",
            Self::Glass => "glass",
            Self::All => "all",
        }
    }
}

/// Same wire names and shader IDs as the regular VINT path.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u32)]
pub enum HdrMapper {
    #[default]
    Game = 0,
    VanillaPlus = 1,
    PhotopicDrt = 2,
    PsychoV = 3,
    Neutral = 5,
}

impl HdrMapper {
    pub const ALL: [Self; 5] = [Self::Game, Self::VanillaPlus, Self::PhotopicDrt, Self::PsychoV, Self::Neutral];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Game => "game",
            Self::VanillaPlus => "vanilla plus",
            Self::PhotopicDrt => "photopic",
            Self::PsychoV => "psychov",
            Self::Neutral => "neutral",
        }
    }
}
