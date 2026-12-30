// VINT, 2026-12-30. Map the native renderer to VINT's on-screen display.
//! The settings the user chooses: the port's own (frame cap, present mode,
//! internal resolution, performance overlay) and the title's quality levels.
//!
//! A title level of `None` is "the title's own": the port asks nothing for
//! that member, or, once this run asked it, the title's own value read
//! before the first ask (`hub`).

use enginehook_text::t;

pub use crate::cap::FpsCap;
use crate::effects::Effect;
pub use crate::first_person::FirstPersonFov;
pub use crate::texture_detail::TextureDetail;
use crate::knobs::{KNOB_COUNT, KNOBS};
use crate::profiles::Profile;

/// When a change of a setting takes effect.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Applies {
    /// On the next frame (overlay) or the title's next settings update
    /// (title levels, through the title's own request).
    Now,
    /// At the next launch: the value is an install-time fact of a seam.
    NextLaunch,
    /// Saved, but no seam reads it yet (its integration is pending): the
    /// menu says so instead of promising an effect.
    NotWired,
    /// At the title's frame reset: the render thread applies the change at a
    /// frame boundary and makes the renderer's targets again (a short
    /// pause). A title member goes there through the title's request, the
    /// upscaler choice through [`crate::upscaling`].
    TitleReset,
}

/// How the chain presents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresentMode {
    /// Interval 0 with `ALLOW_TEARING`: lowest latency, VRR when the display
    /// has it.
    TearingVrr,
    /// Interval 1: waits for vertical blank.
    Vsync,
}

impl PresentMode {
    pub const ALL: [PresentMode; 2] = [PresentMode::TearingVrr, PresentMode::Vsync];

    pub const fn key(self) -> &'static str {
        match self {
            PresentMode::TearingVrr => "tearing",
            PresentMode::Vsync => "vsync",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PresentMode::TearingVrr => t::F10_PRESENT_WITHOUT_VSYNC.get(),
            PresentMode::Vsync => t::F10_PRESENT_VSYNC.get(),
        }
    }
}

/// The output resolution: the client the window is made at and the image
/// the player sees (`enginehook_contract::display::client`). The title
/// renders at it, or at the render scale of it under a scaling upscaler
/// ([`Settings::render_size`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum InternalResolution {
    /// 1920x1080.
    P1080,
    /// 2560x1440.
    P1440,
    /// 3840x2160.
    P2160,
    /// 5120x2880.
    P2880,
}

impl InternalResolution {
    /// From the smallest to the largest.
    pub const ALL: [InternalResolution; 4] =
        [InternalResolution::P1080, InternalResolution::P1440, InternalResolution::P2160, InternalResolution::P2880];

    /// The choices for a main monitor of `monitor` pixels: up to the largest
    /// that fits it, and never less than the default. Up to 3840x2160 when
    /// the monitor is not known: 5120x2880 is for a monitor that has it.
    pub fn offered(monitor: Option<(u32, u32)>) -> &'static [InternalResolution] {
        let (w, h) = monitor.unwrap_or(InternalResolution::P2160.size());
        let fits = |v: &InternalResolution| {
            *v <= InternalResolution::P1440 || (v.size().0 <= w && v.size().1 <= h)
        };
        &Self::ALL[..Self::ALL.iter().take_while(|v| fits(v)).count()]
    }

    /// The largest choice a main monitor of `monitor` pixels shows whole;
    /// 2560x1440 when the monitor is not known or smaller than every choice.
    pub fn largest_on(monitor: Option<(u32, u32)>) -> InternalResolution {
        monitor
            .and_then(|(w, h)| Self::ALL.into_iter().rfind(|v| v.size().0 <= w && v.size().1 <= h))
            .unwrap_or(InternalResolution::P1440)
    }

    /// The output (and client) extent in pixels.
    pub const fn size(self) -> (u32, u32) {
        match self {
            InternalResolution::P1440 => (2560, 1440),
            InternalResolution::P1080 => (1920, 1080),
            InternalResolution::P2160 => (3840, 2160),
            InternalResolution::P2880 => (5120, 2880),
        }
    }

    pub const fn key(self) -> &'static str {
        match self {
            InternalResolution::P1440 => "1440p",
            InternalResolution::P1080 => "1080p",
            InternalResolution::P2160 => "2160p",
            InternalResolution::P2880 => "2880p",
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            InternalResolution::P1440 => "2560 x 1440",
            InternalResolution::P1080 => "1920 x 1080",
            InternalResolution::P2160 => "3840 x 2160",
            InternalResolution::P2880 => "5120 x 2880",
        }
    }
}

/// How the present brings the engine output to the client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Upscaler {
    /// No scaling: the engine renders at the client resolution.
    Native,
    /// The title's own temporal upscaler (RAGE technique type 6, the `TAA2U`
    /// effect): the scene at the title's fixed 2/3 of the output (its own
    /// immediate, the only level it has), its TAA resolves to the output
    /// size. The first start picks it only where FSR 4 Lite does not run
    /// ([`Settings::first_start`]).
    Rockstar,
    /// AMD FidelityFX FSR 4 (the title's own FidelityFX technique on the PC
    /// SDK): the scene at
    /// the render scale, FSR 4 in place of the game's TAA, the output and
    /// the present at the client size.
    Temporal,
}

impl Upscaler {
    pub const ALL: [Upscaler; 3] = [Upscaler::Native, Upscaler::Rockstar, Upscaler::Temporal];

    pub const fn key(self) -> &'static str {
        match self {
            Upscaler::Native => "native",
            Upscaler::Rockstar => "rockstar",
            Upscaler::Temporal => "fsr",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Upscaler::Native => t::F10_UPSCALER_NATIVE.get(),
            Upscaler::Rockstar => t::F10_UPSCALER_ROCKSTAR.get(),
            Upscaler::Temporal => "FSR 4",
        }
    }

    /// The menu's one-line description of this choice (at most
    /// [`crate::knobs::ABOUT_MAX`] characters).
    pub fn about(self) -> &'static str {
        match self {
            Upscaler::Native => t::F10_UPSCALER_NATIVE_ABOUT.get(),
            Upscaler::Rockstar => t::F10_UPSCALER_ROCKSTAR_ABOUT.get(),
            Upscaler::Temporal => t::F10_UPSCALER_FSR4_ABOUT.get(),
        }
    }

    /// Whether this choice renders the scene below the output size.
    pub const fn scales(self) -> bool {
        matches!(self, Upscaler::Rockstar | Upscaler::Temporal)
    }

    /// Whether the render-scale row applies (FSR 4 only: the title's own
    /// upscaler has one fixed scale, [`ROCKSTAR_PERCENT`]).
    pub const fn uses_render_scale(self) -> bool {
        matches!(self, Upscaler::Temporal)
    }
}

/// Where the upload copy work runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyRoute {
    /// Its own queue unless the D3D12 layer says it is shared with compute.
    Auto,
    /// Its own queue.
    Own,
    /// The title's direct queue.
    Direct,
}

/// The FSR 4 model. Only on
/// the official SDK 2.4.0 DLL. A file without the key means AMD's choice;
/// the first start picks INT8 Lite ([`Settings::first_start`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fsr4Model {
    /// AMD's own choice by GPU (INT8 on RDNA 3, FP8 on RDNA 4).
    Auto,
    /// The INT8 model.
    Int8,
    /// The INT8 Lite model (fewer passes; AMD picks it only on some APUs).
    Int8Lite,
}

impl CopyRoute {
    pub const ALL: [CopyRoute; 3] = [CopyRoute::Auto, CopyRoute::Own, CopyRoute::Direct];

    pub const fn key(self) -> &'static str {
        match self {
            CopyRoute::Auto => "auto",
            CopyRoute::Own => "own",
            CopyRoute::Direct => "direct",
        }
    }
}

impl Fsr4Model {
    pub const ALL: [Fsr4Model; 3] = [Fsr4Model::Auto, Fsr4Model::Int8, Fsr4Model::Int8Lite];

    pub const fn key(self) -> &'static str {
        match self {
            Fsr4Model::Auto => "auto",
            Fsr4Model::Int8 => "int8",
            Fsr4Model::Int8Lite => "int8-lite",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Fsr4Model::Auto => t::F10_AUTO_AMD.get(),
            Fsr4Model::Int8 => "INT8",
            Fsr4Model::Int8Lite => "INT8 Lite",
        }
    }
}

/// The language the title runs in: the locale the HLE answers for
/// `XPackageGetUserLocale` and the title's own `GetUserDefaultLocaleName`
/// import, and the `general.language` member the seam
/// `policy/profile-override` writes into every settings wrapper the title
/// applies, so a save's own profile never wins over it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Language {
    /// The Windows display language, mapped to the nearest one the title
    /// ships ([`Language::from_locale`]).
    Auto,
    English,
    French,
    German,
    Italian,
    Spanish,
    /// Latin American Spanish.
    SpanishMexico,
    /// European Portuguese.
    Portuguese,
    /// Brazilian Portuguese.
    PortugueseBrazil,
    Polish,
    Russian,
    Japanese,
    Korean,
    ChineseSimplified,
    ChineseTraditional,
}

impl Language {
    pub const ALL: [Language; 15] = [
        Language::Auto,
        Language::English,
        Language::French,
        Language::German,
        Language::Italian,
        Language::Spanish,
        Language::SpanishMexico,
        Language::Portuguese,
        Language::PortugueseBrazil,
        Language::Polish,
        Language::Russian,
        Language::Japanese,
        Language::Korean,
        Language::ChineseSimplified,
        Language::ChineseTraditional,
    ];

    pub const fn key(self) -> &'static str {
        match self {
            Language::Auto => "auto",
            Language::English => "en",
            Language::French => "fr",
            Language::German => "de",
            Language::Italian => "it",
            Language::Spanish => "es",
            Language::SpanishMexico => "es-mx",
            Language::Portuguese => "pt",
            Language::PortugueseBrazil => "pt-br",
            Language::Polish => "pl",
            Language::Russian => "ru",
            Language::Japanese => "ja",
            Language::Korean => "ko",
            Language::ChineseSimplified => "zh-cn",
            Language::ChineseTraditional => "zh-tw",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Language::Auto => t::F10_LANGUAGE_AUTO.get(),
            Language::English => "English",
            Language::French => "Français",
            Language::German => "Deutsch",
            Language::Italian => "Italiano",
            Language::Spanish => "Español",
            Language::SpanishMexico => "Español (México)",
            Language::Portuguese => "Português",
            Language::PortugueseBrazil => "Português (Brasil)",
            Language::Polish => "Polski",
            Language::Russian => "Русский",
            Language::Japanese => "日本語",
            Language::Korean => "한국어",
            Language::ChineseSimplified => "简体中文",
            Language::ChineseTraditional => "繁體中文",
        }
    }

    /// The locale name the title is answered for this language (`None` for
    /// [`Language::Auto`], which [`Language::resolve`] maps first).
    pub const fn locale(self) -> Option<&'static str> {
        Some(match self {
            Language::Auto => return None,
            Language::English => "en-US",
            Language::French => "fr-FR",
            Language::German => "de-DE",
            Language::Italian => "it-IT",
            Language::Spanish => "es-ES",
            Language::SpanishMexico => "es-MX",
            Language::Portuguese => "pt-PT",
            Language::PortugueseBrazil => "pt-BR",
            Language::Polish => "pl-PL",
            Language::Russian => "ru-RU",
            Language::Japanese => "ja-JP",
            Language::Korean => "ko-KR",
            // The place the title's package and its language list name for
            // simplified Chinese; `zh-CN` is in neither.
            Language::ChineseSimplified => "zh-SG",
            Language::ChineseTraditional => "zh-TW",
        })
    }

    /// The title's own language code: a key of the language list in its data.
    /// The title
    /// takes no other: a code that is not a key leaves it on the locale
    /// answer, and then on English. It has one Portuguese, `pt`, whose texts
    /// are the Brazilian ones. `None` for [`Language::Auto`].
    pub const fn title_code(self) -> Option<&'static str> {
        Some(match self {
            Language::Auto => return None,
            Language::English => "en",
            Language::French => "fr",
            Language::German => "de",
            Language::Italian => "it",
            Language::Spanish => "es",
            Language::SpanishMexico => "es-mx",
            Language::Portuguese | Language::PortugueseBrazil => "pt",
            Language::Polish => "pl",
            Language::Russian => "ru",
            Language::Japanese => "ja",
            Language::Korean => "ko",
            Language::ChineseSimplified => "zh-hans",
            Language::ChineseTraditional => "zh-hant",
        })
    }

    /// The value the title's settings profile holds for this language
    /// (`general.language`): the joaat of [`Language::title_code`], e.g.
    /// `0x16e0b732` for `it`, `0xcf079985` for `ru` (both seen in the
    /// title's own saves). `None` for [`Language::Auto`].
    pub fn profile_hash(self) -> Option<u32> {
        self.title_code().map(crate::knobs::joaat)
    }

    /// The title language nearest to a Windows locale name (`it-IT`,
    /// `pt-BR`, `zh-Hant-TW`, `es-419`): by language, then by region where
    /// the title ships two variants. Anything else is English.
    pub fn from_locale(name: &str) -> Language {
        let mut parts = name.split(['-', '_']).map(str::to_ascii_lowercase);
        let language = parts.next().unwrap_or_default();
        let rest: Vec<String> = parts.collect();
        let has = |tags: &[&str]| rest.iter().any(|p| tags.contains(&p.as_str()));
        match language.as_str() {
            "en" => Language::English,
            "fr" => Language::French,
            "de" => Language::German,
            "it" => Language::Italian,
            "es" if has(&["es", "gq"]) || rest.is_empty() => Language::Spanish,
            "es" => Language::SpanishMexico,
            "pt" if has(&["br"]) => Language::PortugueseBrazil,
            "pt" => Language::Portuguese,
            "pl" => Language::Polish,
            "ru" => Language::Russian,
            "ja" => Language::Japanese,
            "ko" => Language::Korean,
            "zh" if has(&["hant", "tw", "hk", "mo"]) => Language::ChineseTraditional,
            "zh" => Language::ChineseSimplified,
            _ => Language::English,
        }
    }

    /// The concrete language: the choice itself, or for
    /// [`Language::Auto`] the one nearest to `windows` (the Windows display
    /// language's locale name, `None` when the host gave none).
    pub fn resolve(self, windows: Option<&str>) -> Language {
        match self {
            Language::Auto => windows.map_or(Language::English, Language::from_locale),
            chosen => chosen,
        }
    }
}

/// The FSR 4 model the running context took (set by the FSR 4 seam at each
/// context's create; the settings line shows it).
static FSR4_ACTIVE: std::sync::RwLock<Option<&'static str>> = std::sync::RwLock::new(None);

/// Records the FSR 4 model the running context took; `None`: no context runs.
pub fn set_fsr4_active(model: Option<&'static str>) {
    *FSR4_ACTIVE.write().unwrap_or_else(std::sync::PoisonError::into_inner) = model;
}

/// The FSR 4 model the running context took, once known.
pub fn fsr4_active() -> Option<&'static str> {
    *FSR4_ACTIVE.read().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Whether the user's own upscaler answers the FSR 4 calls (set by the FSR 4
/// seam when it loads the DLLs; the menu then does not call it FSR 4).
static OWN_UPSCALER: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Records whether the user's own upscaler answers the FSR 4 calls.
pub fn set_own_upscaler(own: bool) {
    OWN_UPSCALER.store(own, std::sync::atomic::Ordering::Relaxed);
}

/// Whether the user's own upscaler answers the FSR 4 calls, once known.
pub fn own_upscaler() -> bool {
    OWN_UPSCALER.load(std::sync::atomic::Ordering::Relaxed)
}

/// Why AMD Anti-Lag 2 cannot run here (set when the device is made).
static NO_ANTI_LAG: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

/// Records why Anti-Lag 2 cannot run on this card or driver.
pub fn set_no_anti_lag(why: &'static str) {
    let _ = NO_ANTI_LAG.set(why);
}

/// Why Anti-Lag 2 cannot run here; `None`: it can, or no device was made yet.
pub fn no_anti_lag() -> Option<&'static str> {
    NO_ANTI_LAG.get().copied()
}

/// The render scales an upscaler offers, in percent of the client per axis:
/// native, then AMD's Ultra Quality (1.3x), Quality (1.5x), Balanced (1.7x)
/// and Performance (2x) ratios.
pub const RENDER_SCALES: [u8; 5] = [100, 77, 67, 59, 50];

/// The render scale of the title's own upscaler ([`Upscaler::Rockstar`]):
/// its technique stores the f32 2/3 (`0x3F2AAAAB`, the same value as
/// [`fsr4_scale`]`(67)`) as its scene scale; it has no other level.
pub const ROCKSTAR_PERCENT: u8 = 67;

/// The FSR 4 render scale of a render-scale percent: the reciprocal of
/// AMD's per-axis upscale ratio (Ultra quality 1.3x, Quality 1.5x, Balanced
/// 1.7x, Performance 2x; 100 % is native AA), so Quality of 3840x2160 is
/// exactly 2560x1440. The title's render-size hook multiplies the display
/// size by this `f32` ([`fsr4_render`]).
pub fn fsr4_scale(percent: u8) -> f32 {
    match percent {
        77 => 1.0 / 1.3,
        67 => 1.0 / 1.5,
        59 => 1.0 / 1.7,
        50 => 0.5,
        _ => f32::from(percent.min(100)) / 100.0,
    }
}

/// The render size the title computes from `display` under FSR 4: each side
/// times [`fsr4_scale`] in `f32`, truncated (`vmulss` + `vcvttss2si` in the
/// title's render-size hook).
pub fn fsr4_render(display: (u32, u32), percent: u8) -> (u32, u32) {
    let scale = fsr4_scale(percent);
    ((scale * display.0 as f32) as u32, (scale * display.1 as f32) as u32)
}

/// The F9 performance overlay.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PerfOverlay {
    Off,
    /// The compact VINT panel with a graph, pacing, load and memory.
    Compact,
    /// The detailed panel: also the graph, the loads and the memory.
    Full,
}

impl PerfOverlay {
    pub const ALL: [PerfOverlay; 3] = [PerfOverlay::Off, PerfOverlay::Compact, PerfOverlay::Full];

    /// F9 follows the same order as the VINT HUD setting.
    pub const fn next(self) -> PerfOverlay {
        match self {
            PerfOverlay::Off => PerfOverlay::Compact,
            PerfOverlay::Compact => PerfOverlay::Full,
            PerfOverlay::Full => PerfOverlay::Off,
        }
    }

    pub const fn key(self) -> &'static str {
        match self {
            PerfOverlay::Off => "off",
            PerfOverlay::Compact => "compact",
            PerfOverlay::Full => "full",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PerfOverlay::Off => t::COMMON_OFF.get(),
            PerfOverlay::Compact => t::F10_PERF_COMPACT.get(),
            PerfOverlay::Full => t::F10_PERF_FULL.get(),
        }
    }

    /// Both backed modes use the worker that samples memory and CPU/GPU load.
    pub const fn backed(self) -> bool {
        matches!(self, Self::Compact | Self::Full)
    }
}

/// The sizes of the F10 menu's text (`overlay_scale`).
pub const OVERLAY_SCALES: [u8; 3] = [1, 2, 3];

/// The largest number of conversion threads the file takes. A number above the
/// PC's processors is lowered to them where it is used.
pub const MAX_CONVERSION_THREADS: u16 = 256;

/// The function keys a frame log can be on, by number: those the program
/// takes for nothing else (F7 to F11 are its own). The sixth is the default.
pub const FRAME_LOG_KEYS: [u8; 7] = [1, 2, 3, 4, 5, 6, 12];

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

/// Every setting.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Settings {
    pub fps_cap: FpsCap,
    pub frame_pacing: FramePacing,
    pub fsr_masks: FsrMasks,
    pub fsr_sharpness: Option<u8>,
    pub frame_generation: bool,
    pub ray_regeneration: bool,
    pub ray_scope: RayScope,
    pub ray_raw: bool,
    pub ray_full: bool,
    pub ray_rough: bool,
    pub present: PresentMode,
    pub internal: InternalResolution,
    /// A size wider than 16:9 in place of `internal`'s (next start).
    pub wide: crate::wide::WideOutput,
    pub upscaler: Upscaler,
    /// Render scale in percent (one of [`RENDER_SCALES`]); used only when
    /// the upscaler scales ([`Settings::render_percent`]).
    pub render_scale: u8,
    /// The FSR 4 model (used only under FSR 4).
    pub fsr4_model: Fsr4Model,
    /// Which of `internal`, `upscaler`, `render_scale` and `fsr4_model` wait
    /// for the game's next start ([`Settings::decide`]).
    pub undecided: crate::first_start::Undecided,
    pub perf_overlay: PerfOverlay,
    /// The corner the counter, its notices and the detailed panel stand in.
    pub overlay_corner: crate::hud::Corner,
    /// How large they are; a file without it has the size its
    /// `overlay_scale` stood for.
    pub counter_size: crate::hud::Size,
    /// The size of the F10 menu's text (one of [`OVERLAY_SCALES`]).
    pub overlay_scale: u8,
    /// Backing opacity in whole percent. Text and indicators are independent.
    pub overlay_opacity: u8,
    /// The title's levels, by [`crate::knobs::KNOBS`] index; `None` keeps the
    /// title's own.
    pub title: [Option<u8>; KNOB_COUNT],
    /// The console whose values the user took last; it counts while they still
    /// hold ([`Settings::profile`]).
    pub console_profile: Option<Profile>,
    /// File only: the folder the FSR 4 FidelityFX DLLs
    /// (`amd_fidelityfx_loader_dx12.dll`, `amd_fidelityfx_upscaler_dx12.dll`)
    /// are loaded from. Empty = the official SDK DLLs beside the binary. A
    /// user-supplied folder (e.g. a community model build or a proxy DLL) is
    /// loaded by full path; nothing is shipped or downloaded for it, and a
    /// missing DLL there is a named stop, never the shipped one.
    pub fsr4_dll_dir: String,
    /// File only: threads of the conversion before play, 1 to
    /// [`MAX_CONVERSION_THREADS`]; `None` is automatic (from the PC's
    /// processors and free memory, `enginehook_host::conversion_threads`).
    pub conversion_threads: Option<u16>,
    /// File only: the function key that starts and ends a frame log
    /// ([`FRAME_LOG_KEYS`]: its number), `None` for no key (next launch).
    pub frame_log_key: Option<u8>,
    /// The language the title runs in (next launch); it prevails over a
    /// save's profile.
    pub language: Language,
    /// The language of the F10 menu and the launcher: English until the
    /// player chooses another, whatever the language of Windows.
    pub interface_language: enginehook_text::Lang,
    /// The title's subtitles on or off (next launch); prevails over a
    /// save's profile like the language.
    pub subtitles: bool,
    /// AMD Anti-Lag 2 on or off (next launch): the driver starts each game
    /// tick later, when the card can soon take the frame it makes.
    pub anti_lag: bool,
    /// The title's own first person view, on a key of its own (at once).
    pub first_person: bool,
    /// How wide the first person view sees (at once).
    pub first_person_fov: FirstPersonFov,
    /// How much detail the title asks of every streamed texture (at once).
    pub texture_detail: TextureDetail,
    /// `copy_queue`: where the upload copy work runs (a comparison under
    /// vkd3d-proton). Not in the menu; written only when not `auto`.
    pub copy_queue: CopyRoute,
    /// `early_submit`: a list the title hands on goes to the submit thread at
    /// once (next launch). A trial, off until it has been
    /// measured. Not in the menu; written only when on.
    pub early_submit: bool,
    /// `recorders_priority`: the title's recording workers run at the
    /// priority of its job workers (next launch).
    /// On. Not in the menu; written only when off.
    pub recorders_priority: bool,
    /// `render_priority`: the title's render thread runs at the priority of
    /// its job workers, no more a step below the recording workers raised by
    /// `recorders_priority` (next launch). On. Not in
    /// the menu; written only when off.
    pub render_priority: bool,
    /// `rt_gather`: our walk gathers the ray tracing instances in the place
    /// of the title's (next launch). On. Not in the menu;
    /// written only when off.
    pub rt_gather: bool,
    /// File only: the title fixes (next launch, [`crate::fixes`]).
    pub fixes: crate::fixes::Fixes,
    /// The screen effects kept or left out (next launch, [`crate::effects`]).
    pub effects: crate::effects::Effects,
    /// `hdr`: the title's own HDR10 picture (next launch), taken only while
    /// the main screen has HDR on in Windows.
    /// Not in the F10 menu.
    pub hdr: bool,
}

/// What a key missing from the file means, and what Del puts back: values that
/// run on every card. A new player's settings are [`Settings::first_start`].
impl Default for Settings {
    fn default() -> Self {
        Settings {
            fps_cap: FpsCap::whole(60),
            frame_pacing: FramePacing::default(),
            fsr_masks: FsrMasks::default(),
            fsr_sharpness: None,
            frame_generation: false,
            ray_regeneration: false,
            ray_scope: RayScope::Auto,
            ray_raw: false,
            ray_full: false,
            ray_rough: false,
            present: PresentMode::TearingVrr,
            internal: InternalResolution::P1440,
            wide: crate::wide::WideOutput::Off,
            upscaler: Upscaler::Native,
            render_scale: 67,
            fsr4_model: Fsr4Model::Auto,
            undecided: crate::first_start::Undecided::NONE,
            perf_overlay: PerfOverlay::Compact,
            overlay_corner: crate::hud::Corner::TopLeft,
            counter_size: crate::hud::Size::Medium,
            overlay_scale: 2,
            overlay_opacity: 80,
            interface_language: enginehook_text::Lang::En,
            title: [None; KNOB_COUNT],
            console_profile: None,
            fsr4_dll_dir: String::new(),
            conversion_threads: None,
            frame_log_key: Some(FRAME_LOG_KEYS[5]),
            language: Language::Auto,
            subtitles: true,
            anti_lag: false,
            first_person: false,
            first_person_fov: FirstPersonFov::Title,
            texture_detail: TextureDetail::Full,
            copy_queue: CopyRoute::Auto,
            early_submit: false,
            recorders_priority: true,
            render_priority: true,
            rt_gather: true,
            fixes: crate::fixes::Fixes::default(),
            effects: crate::effects::Effects::default(),
            hdr: false,
        }
    }
}

/// What the row of the interface language shows: the language's own name, the
/// same in every language.
pub fn interface_language_label(lang: enginehook_text::Lang) -> &'static str {
    lang.name()
}

/// Which setting a menu row edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    FpsCap,
    Present,
    Internal,
    Upscaler,
    RenderScale,
    Fsr4Model,
    PerfOverlay,
    /// The corner of the counter and its notices.
    OverlayCorner,
    CounterSize,
    /// The size of the F10 menu's text.
    OverlayScale,
    /// A title member by [`crate::knobs::KNOBS`] index.
    Title(usize),
    /// Every quality-level member at once (derived from them, not saved).
    Preset,
    /// A console's own graphics settings ([`Profile`]).
    Profile,
    Language,
    /// The language of this menu and the launcher.
    InterfaceLanguage,
    Subtitles,
    /// AMD Anti-Lag 2 on or off.
    AntiLag,
    /// The key of the first person view on or off.
    FirstPerson,
    FirstPersonFov,
    /// The detail of every streamed texture ([`TextureDetail`]).
    TextureDetail,
    /// One screen effect kept or removed ([`Effect`]).
    Effect(Effect),
}

impl Field {
    /// When a change of this field takes effect.
    pub fn applies(self) -> Applies {
        match self {
            // The title asks the locale once at boot; language and
            // subtitles go into the settings the title applies at boot
            // (`policy/profile-override`).
            Field::Language | Field::Subtitles | Field::AntiLag | Field::Effect(_) => {
                Applies::NextLaunch
            }
            // One choice, taken inside the title's reset (`upscale/choice`).
            Field::Internal | Field::Upscaler | Field::RenderScale | Field::Fsr4Model => Applies::TitleReset,
            Field::Title(index) => KNOBS.get(index).map_or(Applies::Now, |k| k.applies),
            // The limiter asks for the cap every frame, the present lane for the
            // present mode every present.
            Field::FpsCap | Field::Present | Field::PerfOverlay | Field::OverlayCorner | Field::CounterSize | Field::OverlayScale | Field::InterfaceLanguage | Field::FirstPerson | Field::FirstPersonFov | Field::TextureDetail => {
                Applies::Now
            }
            // Many members at once: the latest of them, the others come before.
            Field::Preset => Self::latest(crate::knobs::preset_members()),
            Field::Profile => Self::latest(Profile::ALL.into_iter().flat_map(Profile::choices).map(|(index, _)| index)),
        }
    }
}

impl Field {
    /// When the last of `members` applies.
    fn latest(members: impl Iterator<Item = usize>) -> Applies {
        let order = |a: &Applies| match a {
            Applies::Now => 0,
            Applies::TitleReset => 1,
            Applies::NextLaunch | Applies::NotWired => 2,
        };
        members.filter_map(|index| KNOBS.get(index)).map(|k| k.applies).max_by_key(order).unwrap_or(Applies::Now)
    }

    /// Whether a change of it changes the title's own settings.
    pub const fn of_the_title(self) -> bool {
        matches!(self, Field::Title(_) | Field::Preset | Field::Profile)
    }
}

/// A step through a list of choices, wrapping at both ends.
pub(crate) fn step<T: Copy + PartialEq>(all: &[T], now: T, forward: bool) -> T {
    let at = all.iter().position(|v| *v == now).unwrap_or(0);
    let len = all.len();
    let next = if forward { (at + 1) % len } else { (at + len - 1) % len };
    all[next]
}

impl Settings {
    /// Moves `field` one choice forward or back. A title member steps
    /// through "title's own" and its choices; the preset through "title's
    /// own" and the four levels, setting every quality-level member. A choice
    /// that cannot be drawn ([`Settings::drawable`]) is passed over.
    pub fn step(&mut self, field: Field, forward: bool) {
        self.undecided.remove(field);
        self.step_once(field, forward);
        // The choice before the first step can be drawn, so this ends there
        // at the latest; the bound is for settings that never could.
        for _ in 0..RENDER_SCALES.len() {
            if self.drawable() {
                return;
            }
            self.step_once(field, forward);
        }
    }

    /// Whether the scene fits what the title draws: at 5120x2880 only an
    /// upscaler that renders fewer pixels than the output. The title is made
    /// for a scene of up to 3840x2160. A first start always takes such an
    /// upscaler, and looks again ([`Settings::decide`]).
    pub fn drawable(&self) -> bool {
        if self.undecided.has(Field::Upscaler) {
            return true;
        }
        match self.wide.size() {
            None => self.internal != InternalResolution::P2880 || self.render_percent() < 100,
            // A wide output: the scene within the width the title lights.
            Some(_) => self.render_size().0 <= crate::wide::LIT_WIDTH,
        }
    }

    /// 5120x2880 without an upscaler becomes 3840x2160, the largest size
    /// drawn without one; everything else stays.
    pub(crate) fn keep_drawable(&mut self) {
        if !self.drawable() {
            match self.wide.size() {
                None => self.internal = InternalResolution::P2160,
                // The size is the start's: the title's own upscaler, which
                // every card runs, draws it.
                Some(_) => self.upscaler = Upscaler::Rockstar,
            }
        }
    }

    fn step_once(&mut self, field: Field, forward: bool) {
        match field {
            Field::FpsCap => self.fps_cap = step(&self.fps_cap.offered(self.present), self.fps_cap, forward),
            Field::Present => self.present = step(&PresentMode::ALL, self.present, forward),
            // A wide output is the start's choice (`wide_output`): no step.
            Field::Internal if self.wide.size().is_some() => {}
            Field::Internal => self.internal = step(InternalResolution::offered(crate::monitor::pixels()), self.internal, forward),
            Field::Upscaler => self.upscaler = step(&Upscaler::ALL, self.upscaler, forward),
            Field::RenderScale => self.render_scale = step(&RENDER_SCALES, self.render_scale, forward),
            Field::Fsr4Model => self.fsr4_model = step(&Fsr4Model::ALL, self.fsr4_model, forward),
            Field::PerfOverlay => self.perf_overlay = step(&PerfOverlay::ALL, self.perf_overlay, forward),
            Field::OverlayCorner => self.overlay_corner = step(&crate::hud::Corner::ALL, self.overlay_corner, forward),
            Field::CounterSize => self.counter_size = step(&crate::hud::Size::ALL, self.counter_size, forward),
            Field::OverlayScale => self.overlay_scale = step(&OVERLAY_SCALES, self.overlay_scale, forward),
            Field::Language => self.language = step(&Language::ALL, self.language, forward),
            Field::InterfaceLanguage => self.interface_language = step(&enginehook_text::Lang::ALL, self.interface_language, forward),
            Field::Subtitles => self.subtitles = !self.subtitles,
            Field::AntiLag => self.anti_lag = !self.anti_lag,
            Field::FirstPerson => self.first_person = !self.first_person,
            Field::FirstPersonFov => self.first_person_fov = step(&FirstPersonFov::ALL, self.first_person_fov, forward),
            Field::TextureDetail => self.texture_detail = step(&TextureDetail::ALL, self.texture_detail, forward),
            Field::Effect(effect) => { let on = self.effects.on(effect); self.effects.set(effect, !on); }
            Field::Title(index) => {
                let Some(knob) = KNOBS.get(index).filter(|k| k.state.adjustable()) else { return };
                let choices: Vec<Option<u8>> =
                    std::iter::once(None).chain((0..knob.kind.count()).map(|i| Some(i as u8))).collect();
                if let Some(slot) = self.title.get_mut(index) {
                    *slot = step(&choices, *slot, forward);
                }
            }
            Field::Preset => {
                let choices: [Option<u8>; 5] = [None, Some(0), Some(1), Some(2), Some(3)];
                // A mixed state ("Custom") steps from "title's own".
                let now = self.preset().unwrap_or(None);
                self.set_preset(step(&choices, now, forward));
            }
            Field::Profile => {
                let next = match self.profile() {
                    Some(now) => step(&Profile::ALL, now, forward),
                    None if forward => Profile::ALL[0],
                    None => Profile::ALL[Profile::ALL.len() - 1],
                };
                self.set_profile(next);
            }
        }
    }

    /// These settings once with each value `field` can take, in the order of
    /// its list (a preset or a member starts with the title's own).
    pub fn choices(&self, field: Field) -> Vec<Settings> {
        let with = |set: &dyn Fn(&mut Settings)| {
            let mut settings = self.clone();
            settings.undecided.remove(field);
            set(&mut settings);
            settings
        };
        match field {
            Field::FpsCap => self.fps_cap.offered(self.present).iter().map(|&v| with(&|s| s.fps_cap = v)).collect(),
            Field::Present => PresentMode::ALL.iter().map(|&v| with(&|s| s.present = v)).collect(),
            Field::Internal => InternalResolution::ALL.iter().map(|&v| with(&|s| s.internal = v)).collect(),
            Field::Upscaler => Upscaler::ALL.iter().map(|&v| with(&|s| s.upscaler = v)).collect(),
            Field::RenderScale => RENDER_SCALES.iter().map(|&v| with(&|s| s.render_scale = v)).collect(),
            Field::Fsr4Model => Fsr4Model::ALL.iter().map(|&v| with(&|s| s.fsr4_model = v)).collect(),
            Field::PerfOverlay => PerfOverlay::ALL.iter().map(|&v| with(&|s| s.perf_overlay = v)).collect(),
            Field::OverlayCorner => crate::hud::Corner::ALL.iter().map(|&v| with(&|s| s.overlay_corner = v)).collect(),
            Field::CounterSize => crate::hud::Size::ALL.iter().map(|&v| with(&|s| s.counter_size = v)).collect(),
            Field::OverlayScale => OVERLAY_SCALES.iter().map(|&v| with(&|s| s.overlay_scale = v)).collect(),
            Field::Language => Language::ALL.iter().map(|&v| with(&|s| s.language = v)).collect(),
            Field::InterfaceLanguage => enginehook_text::Lang::ALL.iter().map(|&v| with(&|s| s.interface_language = v)).collect(),
            Field::Subtitles => [false, true].iter().map(|&v| with(&|s| s.subtitles = v)).collect(),
            Field::AntiLag => [false, true].iter().map(|&v| with(&|s| s.anti_lag = v)).collect(),
            Field::FirstPerson => [false, true].iter().map(|&v| with(&|s| s.first_person = v)).collect(),
            Field::FirstPersonFov => FirstPersonFov::ALL.iter().map(|&v| with(&|s| s.first_person_fov = v)).collect(),
            Field::TextureDetail => TextureDetail::ALL.iter().map(|&v| with(&|s| s.texture_detail = v)).collect(),
            Field::Effect(effect) => [false, true].iter().map(|&v| with(&|s| s.effects.set(effect, v))).collect(),
            Field::Title(index) => {
                let Some(knob) = KNOBS.get(index).filter(|k| k.state.adjustable()) else { return Vec::new() };
                let levels = (0..knob.kind.count()).map(|i| Some(i as u8));
                std::iter::once(None).chain(levels).map(|v| with(&|s| s.title[index] = v)).collect()
            }
            Field::Preset => {
                let levels = (0..=crate::knobs::MAX_LEVEL).map(Some);
                std::iter::once(None).chain(levels).map(|v| with(&|s| s.set_preset(v))).collect()
            }
            Field::Profile => Profile::ALL.iter().map(|&v| with(&|s| drop(s.set_profile(v)))).collect(),
        }
    }

    /// The preset the quality-level members form: `Some(None)` all left to
    /// the title, `Some(Some(level))` all at `level`, `None` mixed.
    pub fn preset(&self) -> Option<Option<u8>> {
        let at = |level: Option<u8>, i: usize| level.map(|l| crate::knobs::preset_choice(i, l));
        let mut levels = std::iter::once(None).chain((0..=crate::knobs::MAX_LEVEL).map(Some));
        levels.find(|level| crate::knobs::preset_members().all(|i| self.title[i] == at(*level, i)))
    }

    /// Sets every quality-level member to what the preset `level` asks of it
    /// (`None`: the title's own).
    pub fn set_preset(&mut self, level: Option<u8>) {
        for index in crate::knobs::preset_members() {
            self.title[index] = level.map(|l| crate::knobs::preset_choice(index, l));
        }
    }

    /// Puts every advanced row back to the title's own; the others stay.
    pub fn reset_advanced(&mut self) {
        for (slot, knob) in self.title.iter_mut().zip(KNOBS) {
            if knob.advanced.is_some() {
                *slot = None;
            }
        }
    }

    /// Leaves every title setting to the title.
    pub fn give_back(&mut self) {
        self.title = [None; KNOB_COUNT];
        self.console_profile = None;
    }

    /// The button of the Graphics page: every title setting back to the title,
    /// the texture detail and every screen effect to their default.
    pub fn reset_graphics(&mut self) {
        self.give_back();
        self.effects = crate::effects::Effects::default();
        self.texture_detail = TextureDetail::default();
    }

    /// Whether `field` is not at its default; a setting of the title's, whether
    /// it is not left to the title.
    pub fn changed(&self, field: Field) -> bool {
        match field {
            Field::Title(index) => self.title.get(index).is_some_and(Option::is_some),
            Field::Preset => crate::knobs::preset_members().any(|index| self.title[index].is_some()),
            Field::Profile => self.title.iter().any(Option::is_some),
            _ => {
                let mut default = self.clone();
                default.reset(field);
                default != *self
            }
        }
    }

    /// Puts `field` back to its default (5120x2880 does not stay without an
    /// upscaler, [`Settings::drawable`]).
    pub fn reset(&mut self, field: Field) {
        let default = Settings::default();
        self.undecided.remove(field);
        match field {
            Field::FpsCap => self.fps_cap = default.fps_cap,
            Field::Present => self.present = default.present,
            Field::Internal => self.internal = default.internal,
            Field::Upscaler => self.upscaler = default.upscaler,
            Field::RenderScale => self.render_scale = default.render_scale,
            Field::Fsr4Model => self.fsr4_model = default.fsr4_model,
            Field::PerfOverlay => self.perf_overlay = default.perf_overlay,
            Field::OverlayCorner => self.overlay_corner = default.overlay_corner,
            Field::CounterSize => self.counter_size = default.counter_size,
            Field::OverlayScale => self.overlay_scale = default.overlay_scale,
            Field::Language => self.language = default.language,
            Field::InterfaceLanguage => self.interface_language = default.interface_language,
            Field::Subtitles => self.subtitles = default.subtitles,
            Field::AntiLag => self.anti_lag = default.anti_lag,
            Field::FirstPerson => self.first_person = default.first_person,
            Field::FirstPersonFov => self.first_person_fov = default.first_person_fov,
            Field::TextureDetail => self.texture_detail = default.texture_detail,
            Field::Effect(effect) => self.effects.set(effect, default.effects.on(effect)),
            Field::Title(index) => {
                if let Some(slot) = self.title.get_mut(index) {
                    *slot = None;
                }
            }
            Field::Preset => self.set_preset(None),
            Field::Profile => self.give_back(),
        }
        self.keep_drawable();
    }

    /// The F10 menu's text size against the medium one.
    pub const fn text_size(&self) -> f32 {
        match self.overlay_scale {
            1 => 0.85,
            2 => 1.0,
            _ => 1.2,
        }
    }

    /// The render scale this run uses: the chosen one under FSR 4, the
    /// title's fixed 2/3 under its own upscaler, 100 % under native.
    pub const fn render_percent(&self) -> u8 {
        match self.upscaler {
            Upscaler::Native => 100,
            Upscaler::Rockstar => ROCKSTAR_PERCENT,
            Upscaler::Temporal => self.render_scale,
        }
    }

    /// The output size: the window's client, what the player sees.
    pub const fn output_size(&self) -> (u32, u32) {
        match self.wide.size() {
            Some(size) => size,
            None => self.internal.size(),
        }
    }

    /// The size the title renders at: the output under native, the output
    /// times the scale, truncated, under a scaling upscaler (FSR 4's
    /// render-size hook and the title's own technique's render size,
    /// `min(1, scale) x display` then `vcvttss2si`, compute it the same way).
    pub fn render_size(&self) -> (u32, u32) {
        match self.upscaler {
            Upscaler::Temporal | Upscaler::Rockstar => fsr4_render(self.output_size(), self.render_percent()),
            Upscaler::Native => self.output_size(),
        }
    }

    /// One line saying from what to what the image is scaled, e.g.
    /// `Render 2560x1440 -> Output 2560x1440 (native)` or
    /// `Render 1708x960 -> Output 2560x1440 (FSR 4, 67 %)`.
    pub fn scaling_summary(&self) -> String {
        let (rw, rh) = self.render_size();
        let (ow, oh) = self.output_size();
        let how = match self.upscaler {
            Upscaler::Native => "native".to_owned(),
            Upscaler::Rockstar => format!("Rockstar TAA, {} %", self.render_percent()),
            Upscaler::Temporal if own_upscaler() => format!("your own upscaler, {} %", self.render_percent()),
            Upscaler::Temporal => match (self.fsr4_model, fsr4_active()) {
                (Fsr4Model::Auto, None) => format!("FSR 4, {} %", self.render_percent()),
                (model, None) => format!("FSR 4 {}, {} %", model.label(), self.render_percent()),
                (model, Some(active)) => {
                    format!("FSR 4 {}, {} %; active {active}", model.label(), self.render_percent())
                }
            },
        };
        format!("Render {rw}x{rh} -> Output {ow}x{oh} ({how})")
    }
    /// [`Settings::scaling_summary`] for the menu, in the menu's language
    /// (the summary itself is the log's and stays English).
    pub fn scaling_shown(&self) -> String {
        use enginehook_text::{m, t};
        let size = |(w, h): (u32, u32)| format!("{w}x{h}");
        let percent = self.render_percent();
        let how = match self.upscaler {
            Upscaler::Native => t::F10_SCALING_NATIVE.get().to_owned(),
            Upscaler::Rockstar => m::f10_scaling_by("Rockstar TAA", percent),
            Upscaler::Temporal if own_upscaler() => m::f10_scaling_by(t::F10_SCALING_OWN.get(), percent),
            Upscaler::Temporal => {
                let active = fsr4_active();
                let name = match self.fsr4_model {
                    Fsr4Model::Auto if active.is_none() => "FSR 4".to_owned(),
                    model => format!("FSR 4 {}", model.label()),
                };
                match active {
                    Some(active) => m::f10_scaling_by_active(&name, percent, active),
                    None => m::f10_scaling_by(&name, percent),
                }
            }
        };
        m::f10_scaling(&size(self.render_size()), &size(self.output_size()), &how)
    }
}
