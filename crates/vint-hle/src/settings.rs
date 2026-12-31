//! The layer's settings for the title (`vint_game::settings`): the
//! settings file beside the saves, the values it gives put into the
//! title's settings blocks at the title's own points, and the menu over
//! the game that changes them (F10, [`input`]).
//!
//! How a value reaches the title: at the entry of every
//! `frame_settings_mgr_apply` ([`applying`]), the block the title is about
//! to make current gets every value of ours, so the boot apply has them
//! before anything reads them. What this run puts in is fixed at the start
//! for an option that takes effect at the next start. An option that takes
//! effect while the title runs is changed the way the title's menu pages
//! change a setting: at the entry of the condition of the settings
//! manager's update ([`asking`]), which the title asks every frame, a copy
//! of the current block with the new value goes to the manager's set. The set keeps it as
//! pending, which the update then commits through the apply, or, for a
//! field of the title's restart list, as restart-pending with a frame
//! reset asked for, which the render thread commits at its next frame
//! boundary before it makes the renderer's resources again
//! (`vint_game::settings::When::Reset`).

mod file;
mod menu;
mod ps5_pro;

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use vint_game::hooks::SettingsManager;
use vint_game::settings::{BLOCK_SIZE, Kind, SETTINGS, Setting, Target, When, size, size_of};

pub use menu::{
    BACK, CONFIRM, DOWN, HANDOFF, LEFT, NEXT_PAGE, PREV_PAGE, RIGHT, TOGGLE, UP,
    ask_quit, input, input_with_keys, is_open, reset_frame, reset_test_thread,
};

/// An option's value: one of its choices, or `None`, the title's own (the
/// layer's, for one of the layer's options).
type Pick = Option<usize>;

struct Opt {
    def: &'static Setting,
    /// The file's value.
    wanted: Pick,
    /// What this run puts into the title: the file's value at the start for
    /// an option that takes effect at the next start, the last one given to
    /// the title for one that takes effect at once.
    running: Pick,
    /// A change of an option that takes effect at once, waiting for the
    /// manager's next update.
    queued: Option<Pick>,
    /// The title's own value as its blocks carry it where ours is not in
    /// them (read at its first apply for every option).
    title: Option<f64>,
    /// The environment's value, when a variable fixes the option: its text
    /// and the number.
    env: Option<(String, f64)>,
}

impl Opt {
    /// The number this run writes, if any.
    fn written(&self) -> Option<f64> {
        self.env
            .as_ref()
            .map(|e| e.1)
            .or_else(|| self.running.map(|i| self.def.choices[i].value))
    }

    /// When a change takes effect in this run. One of the layer's own
    /// options does not go through the title's settings manager.
    fn when(&self, live: bool) -> When {
        self.when_with_grid(
            live,
            vint_gpu::upscale::live(),
            vint_gpu::upscale::grid_restart_required(),
        )
    }

    fn when_with_grid(&self, live: bool, upscaler_live: bool, grid_locked: bool) -> When {
        match self.def.when {
            When::Now | When::Reset if !live && self.def.target.in_block() => {
                When::Start("no hook of the condition of the settings manager's update")
            }
            When::Reset
                if matches!(
                    self.def.target,
                    Target::Upscaler | Target::UpscalePreset | Target::FsrVersion
                ) =>
            {
                if grid_locked {
                    When::Start("FSR Frame Generation + Ray Regeneration")
                } else if !upscaler_live {
                    When::Start(
                        "FSR is not there, or no hook of the title's frame reset",
                    )
                } else {
                    When::Reset
                }
            }
            w => w,
        }
    }

    fn text(&self, pick: Pick) -> String {
        match pick {
            Some(i) => self.def.choices[i].text.to_owned(),
            None if let Some(ours) = self.def.target.layer_default() => format!("default ({ours})"),
            None => match self.title {
                Some(v) => format!("title ({})", self.number(v)),
                None => "title".to_owned(),
            },
        }
    }

    /// Display text for the F10 overlay menu (localised, unlike [`Self::text`]).
    fn display_text(&self, pick: Pick) -> String {
        match pick {
            Some(i) => display_choice(self.def.target, self.def.choices[i].text),
            None if self.def.target == Target::UpscalePreset => {
                display_choice(self.def.target, "auto")
            }
            None if let Some(ours) = self.def.target.layer_default() => {
                let default_word = vint_core::i18n::text("menu.value.default");
                let ours_label = match self.def.target {
                    Target::Upscaler | Target::FrameGenerator => {
                        vint_core::i18n::text("menu.default.fsr").to_owned()
                    }
                    Target::HdrMode | Target::HdrMapper | Target::HdrPeak | Target::HdrGame | Target::HdrUi
                    | Target::FrameGen
                    | Target::FramePacing
                    | Target::FgReserve
                    | Target::Ultrawide
                    | Target::Borderless
                    | Target::AntiLag
                    | Target::RainFix
                    | Target::RayRegeneration
                    | Target::DepthOfField
                    | Target::Vignette
                    | Target::TemporalAa
                    | Target::HeatHaze
                    | Target::FsrVersion => {
                        vint_core::i18n::text("menu.default.as_launched").to_owned()
                    }
                    _ => display_choice(self.def.target, ours),
                };
                format!("{default_word} ({ours_label})")
            }
            None => {
                let title_word = vint_core::i18n::text("menu.value.title");
                match self.title {
                    Some(v) => format!("{title_word} ({})", self.number(v)),
                    None => title_word.to_owned(),
                }
            }
        }
    }

    /// A number as its choice's text if one has it.
    fn number(&self, v: f64) -> String {
        if let Some(c) = self.def.choices.iter().find(|c| (c.value - v).abs() < 1e-4) {
            return c.text.to_owned();
        }
        if let Target::OutputSize { .. } = self.def.target {
            let (w, h) = size_of(v);
            return format!("{w}x{h}");
        }
        let t = format!("{v:.3}");
        t.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

struct State {
    path: PathBuf,
    file: file::File,
    opts: Vec<Opt>,
    menu: menu::Menu,
    /// The title's settings manager as the hooks found it, and whether its
    /// update is hooked (changes at once).
    manager: Option<&'static SettingsManager>,
    live: bool,
    /// The title's first apply was seen.
    applied: bool,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);
/// A change waits for the manager's update: the one thing the update's
/// hook reads while none does.
static QUEUED: AtomicBool = AtomicBool::new(false);
/// Whether F10 owns game input. The pinned picture editor stays visible without capture.
static MENU_OPEN: AtomicBool = AtomicBool::new(false);

/// Whether F10 owns game input.
pub fn menu_open() -> bool {
    MENU_OPEN.load(Ordering::Relaxed)
}

pub(super) fn set_menu_open(open: bool) {
    MENU_OPEN.store(open, Ordering::Relaxed);
    vint_gpu::play_profile::menu(open);
}

fn state() -> std::sync::MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The choice of `s` whose text is `value` (any case) or whose number it
/// is; `Some(None)` for `default`, `None` if it is neither.
fn parse(s: &Setting, value: &str) -> Option<Pick> {
    if value.eq_ignore_ascii_case("default") {
        return Some(None);
    }
    if let Some(i) = s
        .choices
        .iter()
        .position(|c| c.text.eq_ignore_ascii_case(value))
    {
        return Some(Some(i));
    }
    if let Some(now) = retired(s.target, value) {
        return Some(now.and_then(|v| s.choices.iter().position(|c| c.value == v)));
    }
    if s.target == Target::UpscalePreset {
        return None;
    }
    let n = value.parse::<f64>().ok()?;
    s.choices
        .iter()
        .position(|c| (c.value - n).abs() < 1e-4)
        .map(Some)
}

/// Keys of options that are gone, in files written before: left alone,
/// without a warning.
const RETIRED_KEYS: &[&str] = &["reflex"];

/// What a value of `target` that is gone stands for now (by its text in any
/// case): its default (`Some(None)`), or a value it still has. `None` for
/// any other text.
fn retired(target: Target, value: &str) -> Option<Option<f64>> {
    let is = |names: &[&str]| names.iter().any(|n| value.trim().eq_ignore_ascii_case(n));
    match target {
        Target::Upscaler | Target::FrameGenerator if is(&["dlss", "xess"]) => Some(None),
        Target::FrameGen if is(&["dlss", "dlss 2x", "dlss 3x", "dlss 4x"]) => Some(None),
        // FSR generates one frame to each of the title's.
        Target::FrameGeneration if is(&["3x", "4x"]) => Some(Some(1.0)),
        Target::HdrMapper if is(&["renodx", "renodrt"]) => Some(Some(2.0)),
        Target::HdrMapper if is(&["aces"]) => Some(Some(1.0)),
        _ => None,
    }
}

/// The environment's value for `s`, if a variable fixes it.
fn env(s: &Setting) -> Option<(String, f64)> {
    let var = s.env?;
    let text = std::env::var(var).ok()?;
    let value = match s.target {
        // Presets come only from the linked picture setting.
        Target::UpscalePreset | Target::HdrMode | Target::HdrMapper | Target::HdrPeak | Target::HdrGame | Target::HdrUi => None,
        Target::Field { .. } => text
            .trim()
            .parse::<u32>()
            .ok()
            // 0 only for the frame-rate cap (no cap).
            .filter(|&r| (1..=1000).contains(&r) || (r == 0 && var == "VINT_FRAME_RATE"))
            .map(f64::from),
        // One of the option's own values, by its text, or its number; off
        // also leaves the title's upscaler unhooked
        // (`vint_gpu::upscale::wanted`).
        Target::Upscaler | Target::FrameGenerator => match text.trim() {
            "0" if s.target == Target::Upscaler => Some(0.0),
            "2" => Some(2.0),
            t => s
                .choices
                .iter()
                .find(|c| c.text.eq_ignore_ascii_case(t))
                .map(|c| c.value),
        },
        // A strength from 0 to 1, or off.
        Target::Sharpening => match text.trim() {
            t if t.eq_ignore_ascii_case("off") => Some(0.0),
            t => t.parse::<f64>().ok().filter(|v| (0.0..=1.0).contains(v)),
        },
        Target::Borderless => match text.trim() {
            "0" => Some(0.0),
            "1" => Some(1.0),
            t => s
                .choices
                .iter()
                .find(|c| c.text.eq_ignore_ascii_case(t))
                .map(|c| c.value),
        },
        Target::Exposure => match text.trim() {
            t if t.eq_ignore_ascii_case("off") => Some(0.0),
            t => t.parse::<f64>().ok().filter(|v| (-2.0..=2.0).contains(v)),
        },
        // One of the option's own values, by its text, or the variable's
        // numbers: 0 none, 1 or 2 one picture to each frame; more is as
        // many as FSR generates, one.
        Target::FrameGeneration => match text.trim() {
            "0" => Some(0.0),
            "1" | "2" | "3" | "4" => Some(1.0),
            t => s
                .choices
                .iter()
                .find(|c| c.text.eq_ignore_ascii_case(t))
                .map(|c| c.value)
                .or_else(|| retired(s.target, t).flatten()),
        },
        // One of the option's own values, by its text.
        Target::FsrVersion
        | Target::FrameGen
        | Target::FramePacing
        | Target::FgReserve
        | Target::Ultrawide
        | Target::AntiLag
        | Target::RainFix
        | Target::RayRegeneration
        | Target::DepthOfField
        | Target::Vignette
        | Target::TemporalAa
        | Target::HeatHaze
        | Target::DualSense => s
            .choices
            .iter()
            .find(|c| c.text.eq_ignore_ascii_case(text.trim()))
            .map(|c| c.value),
        // One of the title's sizes, by its text (`2560x1440`).
        Target::OutputSize { .. } => s
            .choices
            .iter()
            .find(|c| c.text.eq_ignore_ascii_case(text.trim()))
            .map(|c| c.value),
        // The levels down, 0 to 2 (0 or 1 for a switch), or one of the
        // option's own values.
        Target::TextureDetail | Target::FirstPerson => match text.trim() {
            "0" => Some(0.0),
            "1" => Some(1.0),
            "2" if s.target == Target::TextureDetail => Some(2.0),
            t => s
                .choices
                .iter()
                .find(|c| c.text.eq_ignore_ascii_case(t))
                .map(|c| c.value),
        },
        Target::Language => language_value(s, &text),
    };
    match value {
        Some(v) => Some((text.trim().to_owned(), v)),
        None => {
            tracing::warn!("settings: {var}={text} is not a value this option takes, not used");
            None
        }
    }
}

// Settings carry choices as numbers. An explicit OS-language request
// must survive this round trip. The unset choice means English.
const SYSTEM_LANGUAGE: f64 = -1.0;

fn language_value(setting: &Setting, text: &str) -> Option<f64> {
    let name = text.trim();
    if name.eq_ignore_ascii_case("auto") || name.eq_ignore_ascii_case("system") {
        return Some(SYSTEM_LANGUAGE);
    }
    let tag = vint_core::i18n::language_tag(name)?;
    setting
        .choices
        .iter()
        .find(|c| c.text.eq_ignore_ascii_case(tag))
        .map(|c| c.value)
}

fn language_request(setting: &Setting, value: Option<f64>) -> Option<&'static str> {
    let value = value?;
    if value == SYSTEM_LANGUAGE {
        return Some("auto");
    }
    setting
        .choices
        .iter()
        .find(|c| c.value == value)
        .map(|c| c.text)
}

/// Gives the layer the value of one of its own options that takes effect
/// while the title runs (`None`: its default); nothing for the others.
fn ours(def: &Setting, value: Option<f64>) {
    match def.target {
        Target::FrameGeneration => {
            vint_gpu::framegen::ask(value.unwrap_or(0.0) as u32);
        }
        Target::Upscaler => vint_gpu::upscale::ask_upscaler(value.map(|v| v as u32)),
        Target::UpscalePreset => vint_gpu::upscale::ask_preset(value),
        Target::Sharpening => vint_gpu::sharpen::ask(value.unwrap_or(0.0)),
        Target::HdrMode => vint_gpu::hdr::ask_mode(value),
        Target::HdrMapper => vint_gpu::hdr::ask_mapper(value),
        Target::HdrPeak => vint_gpu::hdr::ask_peak(value),
        Target::HdrGame => vint_gpu::hdr::ask_game_white(value),
        Target::HdrUi => vint_gpu::hdr::ask_ui_white(value),
        Target::Exposure => vint_gpu::planes::ask_exposure(value.unwrap_or(0.0)),
        Target::Borderless => vint_gpu::ask_borderless(value.map(|v| v >= 0.5)),
        // FSR is the only one.
        Target::FrameGenerator => {}
        // Its digits as the value: 31 asks for 3.1, 41 for 4.1; the default leaves VINT_FSR_VERSION's or the newest.
        // off: the title's own upscaler; 3.1 or 4.1: FSR at that version; the default: the upscaler the start asked
        // for (the hidden `upscaler` option above, the launcher's), and FSR's version as VINT_FSR_VERSION says.
        Target::FsrVersion => {
            static STARTED_WITH: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
            let started_with = *STARTED_WITH.get_or_init(vint_gpu::upscale::asked_upscaler_now);
            match value.map(|v| v.round() as u32) {
                Some(0) => {
                    vint_gpu::fsr::ask_version(None);
                    vint_gpu::upscale::ask_upscaler(Some(vint_gpu::upscale::OWN));
                }
                Some(v) => {
                    vint_gpu::fsr::ask_version(Some(&format!("{}.{}", v / 10, v % 10)));
                    vint_gpu::upscale::ask_upscaler(Some(vint_gpu::upscale::FSR));
                }
                None => {
                    vint_gpu::fsr::ask_version(None);
                    vint_gpu::upscale::ask_upscaler(started_with);
                }
            }
        }
        // The default leaves frame generation as the launcher started it (its own switches).
        Target::FrameGen => vint_gpu::framegen::ask_line(value.map(|v| v.round() as u32)),
        Target::FramePacing => vint_gpu::pacing::ask(value.map(|v| v.round() as u8)),
        Target::FgReserve => vint_gpu::framegen::ask_reserve(value.map(|v| v >= 0.5)),
        // The launcher gives the mod its size at the next start (from the file).
        Target::Ultrawide => {}
        Target::AntiLag => vint_gpu::antilag::ask(value.map(|v| v >= 0.5)),
        Target::RainFix => RAIN_OVERRIDE.store(
            match value {
                None => 0,
                Some(v) if v >= 0.5 => 2,
                _ => 1,
            },
            std::sync::atomic::Ordering::Release,
        ),
        Target::RayRegeneration => vint_gpu::ray_regeneration::ask(value.map(|v| v >= 0.5)),
        Target::DepthOfField => vint_gpu::picture::ask(
            vint_gpu::picture::Effect::DepthOfField,
            value.map(|v| v >= 0.5),
        ),
        Target::Vignette => crate::screenfx::ask_vignette(value.map(|v| v >= 0.5)),
        Target::TemporalAa => vint_gpu::picture::ask(
            vint_gpu::picture::Effect::TemporalAa,
            value.map(|v| v >= 0.5),
        ),
        Target::HeatHaze => {
            vint_gpu::picture::ask(vint_gpu::picture::Effect::HeatHaze, value.map(|v| v >= 0.5))
        }
        // The frame-rate cap: the title's field, and the layer's own cap beside it (`vint_gpu::frame`), which holds the
        // rates the title rounds to a whole fraction of the display (40, 45, 70, 75).
        Target::Field {
            at: FRAME_RATE_AT, ..
        } => vint_gpu::frame::ask_cap(value.map(|v| v.round() as u32)),
        Target::TextureDetail => vint_gpu::cardmem::ask_texture_drop(value.unwrap_or(0.0) as u32),
        Target::FirstPerson => crate::firstperson::set(value == Some(1.0)),
        Target::DualSense => {
            crate::modules::gameinput::set_dualsense_effects(value.is_none_or(|v| v >= 0.5))
        }
        Target::Language => {
            vint_core::i18n::set_language(language_request(def, value));
        }
        Target::Field { .. } | Target::OutputSize { .. } => {}
    }
}

/// Where the frame-rate cap lies in the title's settings block (`video.frameRateLimit`, the `frame_rate` option).
const FRAME_RATE_AT: usize = 0x660;

fn display_choice(target: Target, text: &str) -> String {
    if target == Target::Language {
        return vint_core::i18n::language_name(text)
            .unwrap_or(text)
            .to_owned();
    }
    // Products' names, as they are written; the frame-rate cap's 0, none.
    match (target, text) {
        (
            Target::Field {
                at: FRAME_RATE_AT, ..
            },
            "0",
        ) => return vint_core::i18n::text("menu.choice.uncapped").to_owned(),
        (Target::FsrVersion, version @ ("3.1" | "4.1")) => return format!("FSR {version}"),
        (Target::FrameGen, "xess 2x") => return "XeSS 2x".to_owned(),
        (Target::FramePacing, "immediate") => return "Immediate".to_owned(),
        (Target::HdrMapper, "game") => return vint_core::i18n::text("menu.choice.hdr_game").to_owned(),
        (Target::HdrMapper, "neutral") => return vint_core::i18n::text("menu.choice.hdr_neutral").to_owned(),
        (Target::HdrMapper, "photopic") => return "PhotopicDRT".to_owned(),
        (Target::HdrMapper, "vanilla plus") => return "Vanilla+".to_owned(),
        (Target::HdrMapper, "psychov") => return "PsychoV".to_owned(),
        (Target::FramePacing, "smooth") => return "Smooth".to_owned(),
        (Target::FramePacing, "enginehook") => return "EngineHook".to_owned(),
        (Target::FramePacing, "smooth+") => return "Smooth+".to_owned(),
        (Target::FrameGen, "fsr 3.1 2x") => return "FSR 3.1 2x".to_owned(),
        (Target::FrameGen, "fsr 4 2x") => return "FSR 4 2x".to_owned(),
        (Target::FrameGen, "fsr 2x") => return "FSR 2x (Auto)".to_owned(),
        _ => {}
    }
    let key = match text {
        "off" => Some("menu.choice.off"),
        "on" => Some("menu.choice.on"),
        "low" => Some("menu.choice.low"),
        "medium" => Some("menu.choice.medium"),
        "high" => Some("menu.choice.high"),
        "ultra" => Some("menu.choice.ultra"),
        "quality" => Some("menu.choice.quality"),
        "balanced" => Some("menu.choice.balanced"),
        "performance" => Some("menu.choice.performance"),
        "ultra quality" => Some("menu.choice.ultra_quality"),
        "ultra performance" => Some("menu.choice.ultra_performance"),
        "native" => Some("menu.choice.native"),
        "windowed" => Some("menu.choice.windowed"),
        "borderless" => Some("menu.choice.borderless"),
        "fullscreen" => Some("menu.choice.fullscreen"),
        "full" => Some("menu.choice.full"),
        "1 level down" => Some("menu.choice.1_level_down"),
        "2 levels down" => Some("menu.choice.2_levels_down"),
        "auto" => Some("menu.choice.auto"),
        _ => None,
    };
    key.map_or_else(|| text.to_owned(), |k| vint_core::i18n::text(k).to_owned())
}

/// How one of the layer's own options stands, where it can say: a line
/// for the menu, empty with nothing to say.
fn ours_status(target: Target) -> String {
    match target {
        Target::FrameGeneration => vint_gpu::framegen::status(),
        Target::Upscaler => vint_gpu::upscale::status(),
        // The render size and the output size of the last upscale, then how the upscaler stands.
        Target::UpscalePreset => {
            let [rw, rh, ow, oh] = vint_gpu::upscale::sizes();
            let status = vint_gpu::upscale::status();
            if rw > 0 && ow > 0 {
                let sizes = vint_core::i18n::format("status.render_size", &[&rw, &rh, &ow, &oh]);
                if status.is_empty() {
                    sizes
                } else {
                    format!("{sizes}  {status}")
                }
            } else {
                status
            }
        }
        Target::Sharpening => vint_gpu::sharpen::status(),
        Target::Exposure => vint_gpu::planes::exposure_status(),
        Target::HdrMode | Target::HdrMapper | Target::HdrPeak | Target::HdrGame | Target::HdrUi => vint_gpu::hdr::status(),
        Target::Borderless => vint_gpu::borderless_status(),
        Target::FrameGenerator => vint_gpu::framegen::status(),
        Target::FsrVersion => vint_gpu::upscale::status(),
        Target::FrameGen => vint_gpu::framegen::line_status(),
        Target::FramePacing => vint_gpu::pacing::status().to_owned(),
        Target::FgReserve => match vint_gpu::framegen::reserve_status() {
            Some(true) => vint_core::i18n::text("status.fg_reserve_active").to_owned(),
            Some(false) => vint_core::i18n::text("status.fg_reserve_idle").to_owned(),
            None => String::new(),
        },
        Target::Ultrawide => String::new(),
        Target::RainFix => match RAIN_START.get() {
            None => vint_core::i18n::text("status.picture_no_hook").to_owned(),
            Some(&startup) => vint_core::i18n::text(if rain_fix().unwrap_or(startup) {
                "menu.choice.on"
            } else {
                "menu.choice.off"
            })
            .to_owned(),
        },
        Target::RayRegeneration => vint_gpu::ray_regeneration::status(),
        Target::DepthOfField => vint_gpu::picture::status(vint_gpu::picture::Effect::DepthOfField),
        Target::Vignette => crate::screenfx::vignette_status(),
        Target::TemporalAa => vint_gpu::picture::status(vint_gpu::picture::Effect::TemporalAa),
        Target::HeatHaze => vint_gpu::picture::status(vint_gpu::picture::Effect::HeatHaze),
        Target::AntiLag => match vint_gpu::antilag::state() {
            (true, true, _) => vint_core::i18n::text("status.antilag_on").to_owned(),
            (true, false, _) => vint_core::i18n::text("status.antilag_missing").to_owned(),
            _ => String::new(),
        },
        Target::TextureDetail => vint_gpu::cardmem::texture_drop_status(),
        Target::DualSense => crate::modules::gameinput::dualsense_status(),
        Target::Language
        | Target::FirstPerson
        | Target::Field { .. }
        | Target::OutputSize { .. } => String::new(),
    }
}

/// Reads a settings file. A moment's lock by the launcher or an antivirus
/// scan is waited out, and bytes that are not UTF-8 (a comment typed in
/// another code page) are replaced: a file taken as empty would lose every
/// other choice in it at the next [`save`].
pub(crate) fn read_text(path: &Path) -> std::io::Result<String> {
    let mut tries = 0;
    loop {
        tries += 1;
        match std::fs::read(path) {
            Ok(bytes) => return Ok(String::from_utf8_lossy(&bytes).into_owned()),
            Err(e) if tries >= 5 || e.kind() == std::io::ErrorKind::NotFound => return Err(e),
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(50)),
        }
    }
}

/// Writes the file's text, through a new file put in its place.
/// The launcher reads the file while the game runs (when its window comes back): a moment's lock by it, or by an
/// antivirus scan, is waited out (a few tries 50 ms apart) rather than losing the change.
pub(crate) fn save(path: &Path, text: &str) -> std::io::Result<()> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)?;
    }
    let new = path.with_extension("ini.new");
    let mut tries = 0;
    loop {
        // On the disk before the rename: power lost after it must not leave an empty file.
        let done = std::fs::File::create(&new)
            .and_then(|mut f| f.write_all(text.as_bytes()).and_then(|()| f.sync_all()))
            .and_then(|()| std::fs::rename(&new, path));
        tries += 1;
        match done {
            Ok(()) => return Ok(()),
            Err(e) if tries >= 5 => return Err(e),
            Err(_) => std::thread::sleep(std::time::Duration::from_millis(50)),
        }
    }
}

/// Returns the explicitly requested output resolution `(width, height)` from
/// `VINT_RESOLUTION` or `settings.ini`, or `None` when left at default.
pub fn requested_resolution() -> Option<(u32, u32)> {
    let guard = state();
    guard
        .as_ref()?
        .opts
        .iter()
        .find(|o| matches!(o.def.target, Target::OutputSize { .. }))
        .and_then(Opt::written)
        .map(size_of)
}

/// Loads the title's settings and the F9/F10 preferences beside them
/// before title input starts. A missing settings file gets the defaults.
pub fn load(path: PathBuf) {
    load_profile(path, false);
}

/// Apply profile defaults after reading explicit choices, before setting up the renderer.
pub fn load_profile(path: PathBuf, use_ps5_pro: bool) {
    let text = match read_text(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let text = file::default_text();
            match save(&path, &text) {
                Ok(()) => println!(
                    "settings       {} written with its defaults",
                    path.display()
                ),
                Err(e) => tracing::warn!(
                    "settings: {} not written ({e}), the defaults are used",
                    path.display()
                ),
            }
            text
        }
        Err(e) => {
            tracing::warn!(
                "settings: {} not read ({e}), the defaults are used",
                path.display()
            );
            String::new()
        }
    };
    let file = file::File::parse(&text);
    let mut opts: Vec<Opt> = SETTINGS
        .iter()
        .map(|def| Opt {
            def,
            wanted: None,
            running: None,
            queued: None,
            title: None,
            env: env(def),
        })
        .collect();
    for line in file.strays() {
        tracing::warn!(
            "settings: {} line {line}: not a `key = value` line, ignored",
            path.display()
        );
    }
    for e in file.entries() {
        let Some(o) = opts.iter_mut().find(|o| o.def.key == e.key) else {
            if RETIRED_KEYS.contains(&e.key) {
                continue;
            }
            tracing::warn!(
                "settings: {} line {}: unknown key `{}`, ignored",
                path.display(),
                e.line,
                e.key
            );
            continue;
        };
        match parse(o.def, e.value) {
            Some(pick) => o.wanted = pick,
            None => tracing::warn!(
                "settings: {} line {}: `{}` is not a value of {} ({}), ignored",
                path.display(),
                e.line,
                e.value,
                e.key,
                file::values(o.def)
            ),
        }
    }
    if use_ps5_pro {
        ps5_pro::apply(&mut opts);
    }
    for o in &mut opts {
        o.running = o.wanted;
        if o.def.target != Target::Language || o.written().is_some() {
            ours(o.def, o.written());
        }
    }
    let set: Vec<String> = opts
        .iter()
        .filter(|o| o.wanted.is_some())
        .map(|o| format!("{}={}", o.def.key, o.text(o.wanted)))
        .collect();
    let fixed: Vec<String> = opts
        .iter()
        .filter_map(|o| {
            o.env
                .as_ref()
                .map(|(t, _)| format!("{}={t} ({})", o.def.key, o.def.env.unwrap_or_default()))
        })
        .collect();
    println!(
        "settings       {}: {}{}",
        path.display(),
        if set.is_empty() {
            "every option at default (the title's own values)".to_owned()
        } else {
            format!(
                "{} of {} options set: {}",
                set.len(),
                opts.len(),
                set.join(", ")
            )
        },
        if fixed.is_empty() {
            String::new()
        } else {
            format!("; fixed by the environment: {}", fixed.join(", "))
        }
    );
    for o in opts
        .iter()
        .filter(|o| matches!(o.def.target, Target::OutputSize { .. }))
    {
        let given = match (&o.env, o.running) {
            (Some((_, v)), _) => format!("{} from {}", o.number(*v), o.def.env.unwrap_or_default()),
            (None, Some(i)) => format!("{} from {}", o.def.choices[i].text, path.display()),
            (None, None) => "the title's own, its saved setting".to_owned(),
        };
        println!("resolution     the title's output size this run: {given}");
    }
    menu::load_hud(&path);
    crate::modules::gameinput::padcfg::load(&path);
    let mut current = state();
    if let Some(previous) = current.as_mut() {
        menu::reset_previous(previous);
    }
    *current = Some(State {
        path,
        file,
        opts,
        menu: menu::Menu::default(),
        manager: None,
        live: false,
        applied: false,
    });
    drop(current);
    // The size the file asks for (F10's or the launcher's, which no longer passes VINT_RESOLUTION) is the display's
    // mode the title is told, as the switch's was; not under the ultrawide mod, which sizes the output itself.
    if std::env::var_os("VINT_ULTRAWIDE_DLL").is_none_or(|p| p.is_empty())
        && let Some((width, height)) = requested_resolution()
    {
        vint_gpu::dxgi::ask_display_size(width, height);
    }
}

/// The title's settings manager is hooked: its apply always, its update's
/// condition if `live` (else every change waits for the next start).
pub fn hooked(manager: &'static SettingsManager, live: bool) {
    if let Some(s) = state().as_mut() {
        s.manager = Some(manager);
        s.live = live;
    }
    #[cfg(feature = "diagnostics")]
    if live {
        let _ = count::TABLE.set(manager);
        vint_gpu::on_report(count::report);
    }
}

/// Diagnostics: what the hooks of the manager's update and of its condition
/// saw since the last report, so a run's log says whether a change made in
/// the menu was given, held by a flag of the manager ([`asking`] gives
/// nothing while either is set), and committed by an update.
#[cfg(feature = "diagnostics")]
mod count {
    use std::sync::OnceLock;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

    use vint_game::hooks::SettingsManager;

    /// The manager's offsets, read at every entry without the state's lock.
    pub(super) static TABLE: OnceLock<&'static SettingsManager> = OnceLock::new();
    /// Updates entered, and times the update's condition was asked.
    static CALLS: AtomicU64 = AtomicU64::new(0);
    static ASKED: AtomicU64 = AtomicU64::new(0);
    /// Of them, with the pending flag set and with the restart flag set at
    /// entry, whether or not a change of ours waited.
    static PENDING: AtomicU64 = AtomicU64::new(0);
    static RESTART: AtomicU64 = AtomicU64::new(0);
    /// Of them, with a change of ours waiting, and of those held by a flag.
    static WAITING: AtomicU64 = AtomicU64::new(0);
    static HELD: AtomicU64 = AtomicU64::new(0);
    /// Sets of ours given, and of those the title took as no change.
    static GIVEN: AtomicU64 = AtomicU64::new(0);
    static UNCHANGED: AtomicU64 = AtomicU64::new(0);

    /// At the update's entry.
    ///
    /// # Safety
    /// As [`super::updating`].
    pub(super) unsafe fn entered(manager: usize) {
        CALLS.fetch_add(1, Relaxed);
        let Some(m) = TABLE.get() else { return };
        // SAFETY: the manager's flag bytes (the caller; offsets of the table).
        let (pending, restart) = unsafe {
            (
                ((manager + m.pending_flag_at) as *const u8).read() != 0,
                ((manager + m.restart_flag_at) as *const u8).read() != 0,
            )
        };
        PENDING.fetch_add(u64::from(pending), Relaxed);
        RESTART.fetch_add(u64::from(restart), Relaxed);
    }

    pub(super) fn asked() {
        ASKED.fetch_add(1, Relaxed);
    }

    pub(super) fn waiting() {
        WAITING.fetch_add(1, Relaxed);
    }

    pub(super) fn held() {
        HELD.fetch_add(1, Relaxed);
    }

    pub(super) fn given(changed: bool) {
        GIVEN.fetch_add(1, Relaxed);
        UNCHANGED.fetch_add(u64::from(!changed), Relaxed);
    }

    /// The report's line: when the update ran or a change of ours waits.
    pub(super) fn report() {
        let take = |c: &AtomicU64| c.swap(0, Relaxed);
        let (calls, asked) = (take(&CALLS), take(&ASKED));
        let (pending, restart) = (take(&PENDING), take(&RESTART));
        let (waiting, held) = (take(&WAITING), take(&HELD));
        let (given, unchanged) = (take(&GIVEN), take(&UNCHANGED));
        let queued = super::QUEUED.load(Relaxed);
        if calls == 0 && given == 0 && !queued {
            return;
        }
        tracing::debug!(
            "settings manager's update since the last report: {calls} calls, at entry the pending flag set in \
             {pending} and the restart flag in {restart}; its condition asked {asked} times, {waiting} with a \
             change of ours waiting, {held} of them held by a flag; {given} sets given ({unchanged} taken as no \
             change); a change of ours waiting now: {}",
            if queued { "yes" } else { "no" }
        );
    }
}

/// Reads a field of a settings block.
///
/// # Safety
/// `block` must be a settings block of [`BLOCK_SIZE`] bytes.
unsafe fn read(block: *const u8, at: usize, kind: Kind) -> f64 {
    // SAFETY: inside the block, by the caller and the table.
    unsafe {
        let p = block.add(at);
        match kind {
            Kind::Bool => f64::from(p.read()),
            Kind::U32 => f64::from(p.cast::<u32>().read_unaligned()),
            Kind::I32 => f64::from(p.cast::<i32>().read_unaligned()),
            Kind::F32 => f64::from(p.cast::<f32>().read_unaligned()),
        }
    }
}

/// Writes a field of a settings block.
///
/// # Safety
/// As [`read`], and the block writable.
unsafe fn write(block: *mut u8, at: usize, kind: Kind, v: f64) {
    // SAFETY: inside the block, by the caller and the table.
    unsafe {
        let p = block.add(at);
        match kind {
            Kind::Bool => p.write(u8::from(v != 0.0)),
            Kind::U32 => p.cast::<u32>().write_unaligned(v as u32),
            Kind::I32 => p.cast::<i32>().write_unaligned(v as i32),
            Kind::F32 => p.cast::<f32>().write_unaligned(v as f32),
        }
    }
}

/// The value an option has in a settings block; `None` for one of the
/// layer's own options.
///
/// # Safety
/// As [`read`].
unsafe fn get(block: *const u8, target: Target) -> Option<f64> {
    // SAFETY: the caller's block; the offsets lie inside it (the table).
    unsafe {
        match target {
            Target::Field { at, kind } => Some(read(block, at, kind)),
            Target::OutputSize {
                width_at,
                height_at,
            } => Some(size(
                read(block, width_at, Kind::U32) as u32,
                read(block, height_at, Kind::U32) as u32,
            )),
            Target::UpscalePreset
            | Target::Upscaler
            | Target::Sharpening
            | Target::Exposure
            | Target::HdrMode | Target::HdrMapper | Target::HdrPeak | Target::HdrGame | Target::HdrUi
            | Target::Borderless
            | Target::FrameGeneration
            | Target::FrameGenerator
            | Target::FsrVersion
            | Target::FrameGen
            | Target::FramePacing
            | Target::FgReserve
            | Target::Ultrawide
            | Target::AntiLag
            | Target::RainFix
            | Target::RayRegeneration
            | Target::DepthOfField
            | Target::Vignette
            | Target::TemporalAa
            | Target::HeatHaze
            | Target::TextureDetail
            | Target::FirstPerson
            | Target::DualSense
            | Target::Language => None,
        }
    }
}

/// Puts an option's value into a settings block; nothing for one of the
/// layer's own options.
///
/// # Safety
/// As [`write()`].
unsafe fn put(block: *mut u8, target: Target, v: f64) {
    // SAFETY: the caller's block; the offsets lie inside it (the table).
    unsafe {
        match target {
            Target::Field { at, kind } => write(block, at, kind, v),
            Target::OutputSize {
                width_at,
                height_at,
            } => {
                let (w, h) = size_of(v);
                write(block, width_at, Kind::U32, f64::from(w));
                write(block, height_at, Kind::U32, f64::from(h));
                // When rendering below 4K (e.g. 2560x1440 or 1920x1080 on Series X), enable
                // the title's legacy 4K UI layout flag (+0x638) and size (+0x63C/+0x640) so
                // HUD/menus scale properly and match the patched UI memory pool (Issues #7, #14).
                if (w, h) != (3840, 2160) {
                    write(block, 0x638, Kind::Bool, 1.0);
                    write(block, 0x63C, Kind::U32, 3840.0);
                    write(block, 0x640, Kind::U32, 2160.0);
                }
            }
            Target::UpscalePreset
            | Target::Upscaler
            | Target::Sharpening
            | Target::Exposure
            | Target::HdrMode | Target::HdrMapper | Target::HdrPeak | Target::HdrGame | Target::HdrUi
            | Target::Borderless
            | Target::FrameGeneration
            | Target::FrameGenerator
            | Target::FsrVersion
            | Target::FrameGen
            | Target::FramePacing
            | Target::FgReserve
            | Target::Ultrawide
            | Target::AntiLag
            | Target::RainFix
            | Target::RayRegeneration
            | Target::DepthOfField
            | Target::Vignette
            | Target::TemporalAa
            | Target::HeatHaze
            | Target::TextureDetail
            | Target::FirstPerson
            | Target::DualSense
            | Target::Language => {}
        }
    }
}

/// At the entry of `frame_settings_mgr_apply(manager, block, flag)`: our
/// values into `block`, which the title is about to make current; the
/// title's own values read from it first where ours are not in it.
///
/// # Safety
/// `block` must be the title's settings block, [`BLOCK_SIZE`] bytes,
/// writable, and not read by another thread meanwhile.
pub unsafe fn applying(block: *mut u8) {
    let mut guard = state();
    let Some(s) = guard.as_mut() else { return };
    let first = !s.applied;
    s.applied = true;
    let mut ours = Vec::new();
    for o in &mut s.opts {
        // SAFETY: the caller's block.
        let Some(was) = (unsafe { get(block, o.def.target) }) else {
            continue;
        };
        match o.written() {
            None => o.title = Some(was),
            Some(v) => {
                if first {
                    o.title = Some(was);
                }
                // SAFETY: as above, and writable (the caller).
                unsafe { put(block, o.def.target, v) };
                if first {
                    ours.push(format!(
                        "{} {} (the title's {})",
                        o.def.key,
                        o.number(v),
                        o.number(was)
                    ));
                }
                if o.def.env == Some("VINT_FRAME_RATE") && o.env.is_some() && was != v {
                    println!(
                        "frame rate     the title's settings held a cap of {was} frames a second: made {v} (VINT_FRAME_RATE)"
                    );
                }
            }
        }
    }
    if first {
        println!(
            "settings       the title's first settings apply: {}",
            if ours.is_empty() {
                "nothing of ours in it".to_owned()
            } else {
                format!("ours put in: {}", ours.join(", "))
            }
        );
    }
}

/// At the entry of `frame_settings_mgr_update(manager)`, in a diagnostics
/// build: counted.
///
/// # Safety
/// `manager` must be the title's settings manager.
#[cfg(feature = "diagnostics")]
pub unsafe fn updating(manager: usize) {
    // SAFETY: the caller's.
    unsafe { count::entered(manager) };
}

/// At the entry of `frame_settings_mgr_needs_update(manager)`: a change
/// waiting to take effect in this run goes to the manager's set in a copy
/// of its current block, unless the manager holds a pending or a
/// restart-pending block of its own (then at a later frame).
///
/// The place is the title's: the manager's update is a node of a job
/// graph the title begins every frame, and this function is the node's
/// condition. With the settings file idle and nothing pending it answers
/// no and the update is not entered, which is every frame of the world;
/// the update itself is no place to hand a change over. The condition is
/// asked every frame, after the frame before's run of the graph was waited
/// for and before this one's update can be queued, so the set races with
/// no update, and its answer then has the pending flag the set raised:
/// the update commits the change in the same frame. A change of the
/// restart list needs no update (`vint_game::settings::When::Reset`).
///
/// # Safety
/// `manager` must be the title's settings manager, at the entry of its
/// update's condition.
pub unsafe fn asking(manager: usize) {
    #[cfg(feature = "diagnostics")]
    count::asked();
    if !QUEUED.load(Ordering::Acquire) {
        return;
    }
    #[cfg(feature = "diagnostics")]
    count::waiting();
    let mut guard = state();
    let Some(s) = guard.as_mut() else { return };
    let Some(m) = s.manager else { return };
    // SAFETY: the manager's flag bytes (the caller; offsets of the table).
    let busy = unsafe {
        ((manager + m.pending_flag_at) as *const u8).read() != 0
            || ((manager + m.restart_flag_at) as *const u8).read() != 0
    };
    if busy {
        #[cfg(feature = "diagnostics")]
        count::held();
        return;
    }
    // Aligned as the title's own blocks; a copy the title only reads.
    let mut copy = vec![0u128; BLOCK_SIZE.div_ceil(16)];
    let block = copy.as_mut_ptr().cast::<u8>();
    // SAFETY: the manager's current block, BLOCK_SIZE bytes; written only
    // on this thread (by the apply).
    unsafe {
        std::ptr::copy_nonoverlapping((manager + m.current_at) as *const u8, block, BLOCK_SIZE)
    };
    let mut given = Vec::new();
    for o in &mut s.opts {
        let Some(pick) = o.queued.take() else {
            continue;
        };
        o.running = pick;
        if o.def.target.in_block()
            && let Some(v) = pick.map(|i| o.def.choices[i].value).or(o.title)
        {
            // SAFETY: our copy, BLOCK_SIZE bytes.
            unsafe { put(block, o.def.target, v) };
            given.push(format!("{}={}", o.def.key, o.number(v)));
        }
    }
    QUEUED.store(false, Ordering::Release);
    drop(guard);
    if given.is_empty() {
        return;
    }
    // SAFETY: the manager's vtable and its set slot (the table); the set
    // reads the copy (frame_settings_copy into its pending block) and does
    // not keep it.
    let changed = unsafe {
        let vtable = *(manager as *const usize);
        let set: extern "system" fn(usize, usize) -> u8 =
            std::mem::transmute(*((vtable + m.set_slot) as *const usize));
        set(manager, block as usize)
    };
    #[cfg(feature = "diagnostics")]
    count::given(changed & 1 != 0);
    println!(
        "settings       given at once to the title's settings manager ({}): {}{}",
        thread(),
        given.join(", "),
        if changed & 1 != 0 {
            ""
        } else {
            "; it took no change"
        }
    );
    drop(copy);
}

/// The calling thread, for the log.
fn thread() -> String {
    // SAFETY: a plain query.
    let id = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    format!("thread {id}")
}

#[cfg(test)]
mod retired_tests {
    use super::*;

    fn setting(key: &str) -> &'static Setting {
        SETTINGS.iter().find(|s| s.key == key).unwrap()
    }

    /// The number a saved value sets; `None` for the default.
    fn saved(key: &str, value: &str) -> Option<f64> {
        let s = setting(key);
        parse(s, value).flatten().map(|i| s.choices[i].value)
    }

    #[test]
    fn removed_upscalers_and_generators_fall_back_to_the_default() {
        for key in ["upscaler", "frame_generator"] {
            for value in ["dlss", "DLSS", "xess"] {
                assert_eq!(parse(setting(key), value), Some(None), "{key}={value}");
            }
            // Their numbers are no choice: warned about, and the default.
            for value in ["1", "3"] {
                assert_eq!(parse(setting(key), value), None, "{key}={value}");
            }
            assert_eq!(saved(key, "fsr"), Some(2.0));
        }
        assert_eq!(saved("upscaler", "off"), Some(0.0));
        assert_eq!(parse(setting("frame_gen"), "dlss 2x"), Some(None));
        assert_eq!(saved("frame_gen", "xess 2x"), Some(1.0));
        assert_eq!(saved("frame_gen", "fsr 2x"), Some(4.0));
    }

    #[test]
    fn multipliers_only_dlss_had_become_fsrs_one_frame() {
        for value in ["2x", "3x", "4X"] {
            assert_eq!(saved("frame_generation", value), Some(1.0), "{value}");
        }
        assert_eq!(saved("frame_generation", "off"), Some(0.0));
    }

    #[test]
    fn a_retired_key_is_no_option() {
        for key in RETIRED_KEYS {
            assert!(SETTINGS.iter().all(|s| s.key != *key), "{key}");
        }
    }
}

#[cfg(test)]
mod language_tests {
    use super::*;

    #[test]
    fn a_saved_file_with_a_foreign_byte_keeps_its_settings() {
        let path = std::env::temp_dir().join(format!("vint-settings-{}.ini", std::process::id()));
        save(&path, "vsync = on\n").unwrap();
        assert_eq!(read_text(&path).unwrap(), "vsync = on\n");
        std::fs::write(&path, b"; caf\xe9\nvsync = on\n").unwrap();
        assert!(read_text(&path).unwrap().ends_with("\nvsync = on\n"));
        std::fs::remove_file(&path).unwrap();
        assert!(read_text(&path).is_err());
    }

    #[test]
    fn system_locale_survives_the_settings_override() {
        let setting = SETTINGS
            .iter()
            .find(|s| s.target == Target::Language)
            .unwrap();
        let request = |text| language_request(setting, language_value(setting, text));
        assert_eq!(language_request(setting, None), None);
        assert_eq!(request(" System "), Some("auto"));
        assert_eq!(request("auto"), Some("auto"));
        assert_eq!(request("de-DE"), Some("de"));
        assert_eq!(request("unavailable"), None);
        for choice in setting.choices {
            assert_eq!(request(choice.text), Some(choice.text));
        }
    }
}

static RAIN_START: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
static RAIN_OVERRIDE: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);

pub fn set_rain_hook_available(startup: bool) {
    let _ = RAIN_START.set(startup);
}

pub fn rain_fix() -> Option<bool> {
    match RAIN_OVERRIDE.load(std::sync::atomic::Ordering::Acquire) {
        1 => Some(false),
        2 => Some(true),
        _ => None,
    }
}
