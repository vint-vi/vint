// VINT, 2026-12-30. Preserve renderer preferences across native menu saves.
//! The settings file: `key = value` lines, `#` comments, written whole.
//!
//! The file lives in the host's data folder ([`FILE_NAME`]). Reading is
//! strict: a value that is not one of the key's choices or a key given twice
//! is a [`FileError`] naming the line, and nothing of the file is used (the
//! menu says so and the defaults hold until the user saves; that save keeps
//! the refused file beside the new one). A key this build does not know is
//! another build's: it is reported ([`Unknown`]) and every save carries its
//! line along. A missing file is the defaults, until the first start writes one
//! ([`crate::hub::first_start`]). A key missing from a file always means
//! [`Settings::default`], never the first start's choice: an older file keeps
//! its meaning.

use std::fmt;
use std::io::ErrorKind;
use std::path::Path;

use crate::effects::Effect;
use crate::first_start::Undecided;
use crate::fixes::Fix;
use crate::knobs::{self, KNOBS};
use crate::profiles::Profile;
use crate::model::{
    FRAME_LOG_KEYS, Field, FirstPersonFov, FpsCap, InternalResolution, MAX_CONVERSION_THREADS, OVERLAY_SCALES, PerfOverlay, PresentMode, RENDER_SCALES, Settings, TextureDetail,
    Upscaler, CopyRoute, Fsr4Model, Language, FramePacing, TextureBias, DynamicWeather, WeatherVariance, FsrMasks, RayScope, HdrMapper, StorageMode,
};

/// The file's name in the data folder.
pub const FILE_NAME: &str = "enginehook-settings.ini";

/// The value of a row of the picture that waits for the game's next start
/// ([`crate::first_start::Undecided`]). The launcher writes it: it has not
/// asked the card.
const FIRST_START: &str = "first_start";

/// The value of a number left to the port.
const AUTO: &str = "auto";

/// The value of a title level left to the title.
const TITLE_OWN: &str = "title";

/// The value of `console_profile` with none chosen.
const NONE: &str = "none";

/// Why a file was not used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileError {
    /// A line without `=`.
    Syntax { line: usize },
    /// A value that is not one of the key's choices.
    BadValue { line: usize, key: String, value: String },
    /// The same key twice.
    Repeated { line: usize, key: String },
    /// The host refused the read or the write.
    Io(String),
}

impl fmt::Display for FileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FileError::Syntax { line } => write!(f, "line {line}: expected key = value"),
            FileError::BadValue { line, key, value } => write!(f, "line {line}: {key} cannot be {value}"),
            FileError::Repeated { line, key } => write!(f, "line {line}: {key} given twice"),
            FileError::Io(why) => write!(f, "{why}"),
        }
    }
}

/// The first key: which defaults the file was written with. A file without it is
/// older and wrote its defaults out like choices: its `on` of an effect that is
/// off by default now, and its `off` of a fix that is on now, say nothing.
const DEFAULTS_KEY: &str = "defaults";
const DEFAULTS: &str = "2";

/// A line whose key this build does not know.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unknown {
    pub line: usize,
    pub key: String,
    /// The line as the file has it.
    text: String,
}

fn choice<T: Copy>(all: &[T], key: impl Fn(T) -> &'static str, value: &str) -> Option<T> {
    all.iter().copied().find(|v| key(*v) == value)
}

/// A percentage value (`67` or `67%`) that is one of `all`.
fn percent(all: &[u8], value: &str) -> Option<u8> {
    let number: u8 = value.trim_end_matches('%').trim().parse().ok()?;
    all.contains(&number).then_some(number)
}

/// `raw` without its `#` comment; a `#` inside double quotes is kept (a
/// quoted path).
fn strip_comment(raw: &str) -> &str {
    let mut quoted = false;
    for (at, c) in raw.char_indices() {
        match c {
            '"' => quoted = !quoted,
            '#' if !quoted => return &raw[..at],
            _ => {}
        }
    }
    raw
}

/// The settings of a whole file ([`parse_all`]).
pub fn parse(text: &str) -> Result<Settings, FileError> {
    parse_all(text).map(|(settings, _)| settings)
}

/// Parses a whole file: its settings, and the lines this build does not know.
/// A leading UTF-8 byte order mark (an editor that saves one) is skipped.
pub fn parse_all(text: &str) -> Result<(Settings, Vec<Unknown>), FileError> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut settings = Settings::default();
    let mut unknown = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    let mut marked = false;
    let mut launcher_profile = None;
    let mut inherit_ps5_pro = false;
    for (index, raw) in text.lines().enumerate() {
        let line = index + 1;
        let body = strip_comment(raw).trim();
        if body.is_empty() {
            continue;
        }
        let (key, value) = body.split_once('=').ok_or(FileError::Syntax { line })?;
        let (key, value) = (key.trim(), value.trim());
        if seen.contains(&key) {
            return Err(FileError::Repeated { line, key: key.to_owned() });
        }
        seen.push(key);
        let bad = || FileError::BadValue { line, key: key.to_owned(), value: value.to_owned() };
        match key {
            _ if value == FIRST_START && let Some(field) = Undecided::by_key(key) => settings.undecided.insert(field),
            "fps_cap" => settings.fps_cap = FpsCap::parse(value).ok_or_else(bad)?,
            "frame_pacing" => settings.frame_pacing = choice(&FramePacing::ALL, FramePacing::key, value).ok_or_else(bad)?,
            "texture_filter" => settings.texture_filter = match value {
                "game" => 0, "2" => 2, "4" => 4, "8" => 8, "16" => 16,
                _ => return Err(bad()),
            },
            "texture_bias" => settings.texture_bias = choice(&TextureBias::ALL, TextureBias::key, value).ok_or_else(bad)?,
            "dynamic_weather" => settings.dynamic_weather = choice(&DynamicWeather::ALL, DynamicWeather::key, value).ok_or_else(bad)?,
            "weather_variance" => settings.weather_variance = choice(&WeatherVariance::ALL, WeatherVariance::key, value).ok_or_else(bad)?,
            "overlay_blur" => settings.overlay_blur = match value { "on" => true, "off" => false, _ => return Err(bad()) },
            "texture_readers" => settings.texture_readers = match value {
                "1" => 1, "2" => 2, "4" => 4, "8" => 8, _ => return Err(bad()),
            },
            // VINT, 2026-12-30. The explicit mode wins in either order.
            "storage_mode" => settings.storage_mode = choice(&StorageMode::ALL, StorageMode::key, value).ok_or_else(bad)?,
            "compact_cache" => {
                let legacy = match value { "on" => StorageMode::Selective, "off" => StorageMode::Full, _ => return Err(bad()) };
                if !seen.contains(&"storage_mode") {
                    settings.storage_mode = legacy;
                }
            }
            "fsr_masks" => settings.fsr_masks = choice(&FsrMasks::ALL, FsrMasks::key, value).ok_or_else(bad)?,
            "fsr_sharpness" => {
                settings.fsr_sharpness = match value {
                    "default" => None,
                    _ => Some(value.parse::<u8>().ok().filter(|v| *v <= 100).ok_or_else(bad)?),
                };
            }
            "frame_generation" => settings.frame_generation = match value {
                "off" => false,
                "fsr-2x" => true,
                _ => return Err(bad()),
            },
            "ray_scope" => settings.ray_scope = choice(&RayScope::ALL, RayScope::key, value).ok_or_else(bad)?,
            "ray_regeneration" | "ray_raw" | "ray_full" | "ray_rough" => {
                let on = match value { "on" => true, "off" => false, _ => return Err(bad()) };
                match key {
                    "ray_regeneration" => settings.ray_regeneration = on,
                    "ray_raw" => settings.ray_raw = on,
                    "ray_full" => settings.ray_full = on,
                    _ => settings.ray_rough = on,
                }
            }
            "present" => settings.present = choice(&PresentMode::ALL, PresentMode::key, value).ok_or_else(bad)?,
            "internal_resolution" => {
                settings.internal = choice(&InternalResolution::ALL, InternalResolution::key, value).ok_or_else(bad)?
            }
            "wide_output" => {
                settings.wide = choice(&crate::wide::WideOutput::ALL, crate::wide::WideOutput::key, value).ok_or_else(bad)?
            }
            // The removed FSR 1 reads as native (an older file keeps loading).
            "upscaler" if value == "fsr1" => settings.upscaler = Upscaler::Native,
            "upscaler" => settings.upscaler = choice(&Upscaler::ALL, Upscaler::key, value).ok_or_else(bad)?,
            "render_scale" => settings.render_scale = percent(&RENDER_SCALES, value).ok_or_else(bad)?,
            "fsr4_model" => settings.fsr4_model = choice(&Fsr4Model::ALL, Fsr4Model::key, value).ok_or_else(bad)?,
            "language" => settings.language = choice(&Language::ALL, Language::key, value).ok_or_else(bad)?,
            "interface_language" => settings.interface_language = enginehook_text::Lang::from_code(value).ok_or_else(bad)?,
            "subtitles" => {
                settings.subtitles = match value {
                    "on" => true,
                    "off" => false,
                    _ => return Err(bad()),
                }
            }
            "anti_lag" => {
                settings.anti_lag = match value {
                    "on" => true,
                    "off" => false,
                    _ => return Err(bad()),
                }
            }
            "hdr_tonemap" => settings.hdr_mapper = choice(&HdrMapper::ALL, HdrMapper::key, value).ok_or_else(bad)?,
            "hdr_peak" if value == "auto" => settings.hdr_peak = None,
            "hdr_peak" => settings.hdr_peak = Some(value.parse().ok().filter(|n| (200..=10000).contains(n)).ok_or_else(bad)?),
            "hdr_game_white" | "hdr_ui_white" => {
                let nits = value.parse().ok().filter(|n| (80..=500).contains(n)).ok_or_else(bad)?;
                if key == "hdr_game_white" { settings.hdr_game_white = nits } else { settings.hdr_ui_white = nits }
            }
            "hdr" => {
                settings.hdr = match value {
                    "on" => true,
                    "off" => false,
                    _ => return Err(bad()),
                }
            }
            "first_person" => {
                settings.first_person = match value {
                    "on" => true,
                    "off" => false,
                    _ => return Err(bad()),
                }
            }
            "first_person_fov" => {
                settings.first_person_fov = choice(&FirstPersonFov::ALL, FirstPersonFov::key, value).ok_or_else(bad)?
            }
            "texture_detail" => {
                settings.texture_detail = choice(&TextureDetail::ALL, TextureDetail::key, value).ok_or_else(bad)?
            }
            "copy_queue" => settings.copy_queue = choice(&CopyRoute::ALL, CopyRoute::key, value).ok_or_else(bad)?,
            "early_submit" => {
                settings.early_submit = match value {
                    "on" => true,
                    "off" => false,
                    _ => return Err(bad()),
                }
            }
            "recorders_priority" => {
                settings.recorders_priority = match value {
                    "on" => true,
                    "off" => false,
                    _ => return Err(bad()),
                }
            }
            "rt_gather" => {
                settings.rt_gather = match value {
                    "on" => true,
                    "off" => false,
                    _ => return Err(bad()),
                }
            }
            "render_priority" => {
                settings.render_priority = match value {
                    "on" => true,
                    "off" => false,
                    _ => return Err(bad()),
                }
            }
            // The removed FSR 1 sharpness: an older file's value is ignored.
            "sharpness" => {}
            "perf_overlay" if value == "fps" => settings.perf_overlay = PerfOverlay::Compact,
            "perf_overlay" => {
                settings.perf_overlay = choice(&PerfOverlay::ALL, PerfOverlay::key, value).ok_or_else(bad)?
            }
            // A folder path: everything after `=`, quotes taken off (a `#`
            // is part of the path only inside quotes, as `render` writes it).
            "fsr4_dll_dir" => settings.fsr4_dll_dir = value.trim_matches('"').to_owned(),
            // Removed: the pipelines are always prepared before play and made
            // when the title asks. An older file's value is ignored.
            "pipelines" => {}
            "conversion_threads" if value == AUTO => settings.conversion_threads = None,
            "conversion_threads" => {
                let threads = value.parse().ok().filter(|n| (1..=MAX_CONVERSION_THREADS).contains(n));
                settings.conversion_threads = Some(threads.ok_or_else(bad)?);
            }
            "frame_log_key" if value == "off" => settings.frame_log_key = None,
            "frame_log_key" => {
                let number = value.strip_prefix(['F', 'f']).and_then(|number| number.parse().ok());
                settings.frame_log_key = Some(number.filter(|number| FRAME_LOG_KEYS.contains(number)).ok_or_else(bad)?);
            }
            "overlay_corner" => {
                settings.overlay_corner = choice(&crate::hud::Corner::ALL, crate::hud::Corner::key, value).ok_or_else(bad)?
            }
            "counter_size" => {
                settings.counter_size = choice(&crate::hud::Size::ALL, crate::hud::Size::key, value).ok_or_else(bad)?
            }
            "overlay_opacity" => {
                settings.overlay_opacity = value.parse::<u8>().ok().filter(|p| *p <= 100).ok_or_else(bad)?;
            }
            "overlay_scale" => {
                let scale: u8 = value.parse().map_err(|_| bad())?;
                if !OVERLAY_SCALES.contains(&scale) {
                    return Err(bad());
                }
                settings.overlay_scale = scale;
            }
            // VINT, 2026-12-30. Apply the launcher preset here, before per-row overrides.
            // Saving writes the resolved rows and the original profile name as usual.
            "vint_profile" => {
                let profile = choice(&Profile::ALL, Profile::key, value).ok_or_else(bad)?;
                drop(settings.set_profile(profile));
                launcher_profile = Some(profile);
            }
            // VINT, 2026-12-30. A one-time migration of the previous F10
            // expansion. Launcher overrides precede this marker. The
            // inherited rows that follow contribute only custom choices.
            "vint_inherit" => {
                if launcher_profile != Some(Profile::Ps5Pro) || value != Profile::Ps5Pro.key() {
                    return Err(bad());
                }
                inherit_ps5_pro = true;
            }
            "console_profile" if value == NONE => settings.console_profile = None,
            "console_profile" => {
                settings.console_profile = Some(choice(&Profile::ALL, Profile::key, value).ok_or_else(bad)?);
            }
            DEFAULTS_KEY => marked = true,
            _ if let Some(effect) = Effect::by_key(key) => match value {
                "on" if !effect.default_on() && !marked => {}
                "on" => settings.effects.set(effect, true),
                "off" => settings.effects.set(effect, false),
                _ => return Err(bad()),
            },
            _ if let Some(fix) = Fix::by_key(key) => match value {
                "on" => settings.fixes.set(fix, true),
                "off" if fix.was_off() && !marked => {}
                "off" => settings.fixes.set(fix, false),
                _ => return Err(bad()),
            },
            _ => {
                let Some(index) = key.strip_prefix("title.").and_then(knobs::by_key) else {
                    unknown.push(Unknown { line, key: key.to_owned(), text: raw.trim().to_owned() });
                    // Twice or not is for the build that knows it.
                    seen.pop();
                    continue;
                };
                // A member that cannot be set (an earlier build offered it): the
                // file keeps loading, the value goes.
                if !KNOBS[index].state.adjustable() {
                    continue;
                }
                let selected =
                    if value == TITLE_OWN { None } else { Some(KNOBS[index].kind.parse(value).ok_or_else(bad)?) };
                if !inherit_ps5_pro || selected != crate::profiles::legacy_ps5_pro_choice(index) {
                    settings.title[index] = selected;
                }
            }
        }
    }
    // An older file has one size for the counter and the menu.
    if !seen.contains(&"counter_size") {
        settings.counter_size = crate::hud::Size::of_scale(settings.overlay_scale);
    }
    // An older file can hold 5120x2880 without an upscaler.
    settings.keep_drawable();
    Ok((settings, unknown))
}

/// The whole file for `settings`: every key, the title levels last.
pub fn render(settings: &Settings) -> String {
    let mut out = String::with_capacity(4096);
    out.push_str("# EngineHook settings (F10 in game)\n# The defaults this file was written with: leave this line first\n");
    out.push_str(&format!("{DEFAULTS_KEY} = {DEFAULTS}\n"));
    out.push_str("# Frames per second: any number from 20 to 1000 with up to three decimals (59.94), auto (from the monitor's rate) or uncapped\n");
    out.push_str(&format!("fps_cap = {}\n", settings.fps_cap.key()));
    out.push_str(&format!("frame_pacing = {}\n", settings.frame_pacing.key()));
    let floor = if settings.texture_filter == 0 { String::from("game") } else { settings.texture_filter.to_string() };
    out.push_str(&format!("texture_filter = {floor}\ntexture_bias = {}\n", settings.texture_bias.key()));
    out.push_str(&format!("dynamic_weather = {}\nweather_variance = {}\n", settings.dynamic_weather.key(), settings.weather_variance.key()));
    out.push_str(&format!("overlay_blur = {}\n", if settings.overlay_blur { "on" } else { "off" }));
    out.push_str(&format!("texture_readers = {}\n", settings.texture_readers));
    out.push_str(&format!("storage_mode = {}\n", settings.storage_mode.key()));
    out.push_str(&format!("fsr_masks = {}\n", settings.fsr_masks.key()));
    let sharpness = settings.fsr_sharpness.map_or_else(|| String::from("default"), |v| v.to_string());
    out.push_str(&format!("fsr_sharpness = {sharpness}\n"));
    out.push_str(&format!("frame_generation = {}\n", if settings.frame_generation { "fsr-2x" } else { "off" }));
    out.push_str(&format!("ray_scope = {}\n", settings.ray_scope.key()));
    for (name, on) in [
        ("ray_regeneration", settings.ray_regeneration),
        ("ray_raw", settings.ray_raw),
        ("ray_full", settings.ray_full),
        ("ray_rough", settings.ray_rough),
    ] {
        out.push_str(&format!("{name} = {}\n", if on { "on" } else { "off" }));
    }
    out.push_str(&format!("present = {}\n", settings.present.key()));
    let picture = |field, value: String| if settings.undecided.has(field) { FIRST_START.to_owned() } else { value };
    if settings.undecided.any() {
        out.push_str(&format!("# {FIRST_START} = the game chooses at its next start, by the monitor and the graphics card\n"));
    }
    out.push_str(&format!("internal_resolution = {}\n", picture(Field::Internal, settings.internal.key().to_owned())));
    out.push_str("# Unfinished: a screen wider than 16:9, at the next start: off/2560x1080/3440x1440/5120x2160/3840x1600/3840x1080/5120x1440\n");
    out.push_str(&format!("wide_output = {}\n", settings.wide.key()));
    out.push_str(&format!("upscaler = {}\n", picture(Field::Upscaler, settings.upscaler.key().to_owned())));
    out.push_str(&format!("render_scale = {}\n", picture(Field::RenderScale, settings.render_scale.to_string())));
    out.push_str(&format!("fsr4_model = {}\n", picture(Field::Fsr4Model, settings.fsr4_model.key().to_owned())));
    out.push_str("# The frame counter (F9): off/compact/full, its corner: top_left/top_right/bottom_left/bottom_right,\n");
    out.push_str("# and its size: small/medium/large (it follows the screen's height)\n");
    out.push_str(&format!("perf_overlay = {}\n", settings.perf_overlay.key()));
    out.push_str(&format!("overlay_corner = {}\n", settings.overlay_corner.key()));
    out.push_str(&format!("counter_size = {}\n", settings.counter_size.key()));
    out.push_str(&format!("overlay_opacity = {}\n", settings.overlay_opacity));
    out.push_str("# The size of the F10 menu's text: 1/2/3\n");
    out.push_str(&format!("overlay_scale = {}\n", settings.overlay_scale));
    out.push_str("# Title language: auto (Windows) or en/fr/de/it/es/es-mx/pt/pt-br/pl/ru/ja/ko/zh-cn/zh-tw\n");
    out.push_str(&format!("language = {}\n", settings.language.key()));
    let codes = enginehook_text::Lang::ALL.map(enginehook_text::Lang::code).join("/");
    out.push_str(&format!("# Language of the F10 menu: {codes} (independent of the title)\n"));
    out.push_str(&format!("interface_language = {}\n", settings.interface_language.code()));
    out.push_str("# Title subtitles: on/off. Language and subtitles prevail over a save's own profile\n");
    out.push_str(&format!("subtitles = {}\n", if settings.subtitles { "on" } else { "off" }));
    out.push_str("# AMD Anti-Lag 2: on/off (next launch). AMD cards only; without it in the driver the game runs as with off\n");
    out.push_str(&format!("anti_lag = {}\n", if settings.anti_lag { "on" } else { "off" }));
    out.push_str("# First person view: on/off (at once). On: the key FirstPerson of the keys file switches it\n");
    out.push_str(&format!("first_person = {}\n", if settings.first_person { "on" } else { "off" }));
    out.push_str("# How wide it sees, degrees across a 16:9 picture (at once): title/90/95/100/105/110/120\n");
    out.push_str(&format!("first_person_fov = {}\n", settings.first_person_fov.key()));
    out.push_str("# Detail of all streamed textures, in percent of the game's own (at once): 100/90/80/70/60/50. Lower takes less VRAM\n");
    out.push_str(&format!("texture_detail = {}\n", settings.texture_detail.key()));
    out.push_str("# HDR: on/off (next launch). On: the game's own HDR10 picture, only while the main screen has HDR on in Windows\n");
    out.push_str(&format!("hdr = {}\n", if settings.hdr { "on" } else { "off" }));
    out.push_str(&format!("hdr_tonemap = {}\n", settings.hdr_mapper.key()));
    let peak = settings.hdr_peak.map_or_else(|| String::from("auto"), |n| n.to_string());
    out.push_str(&format!("hdr_peak = {peak}\nhdr_game_white = {}\nhdr_ui_white = {}\n", settings.hdr_game_white, settings.hdr_ui_white));
    // For a comparison under vkd3d-proton: own/direct; absent is auto.
    if settings.copy_queue != CopyRoute::Auto {
        out.push_str(&format!("copy_queue = {}\n", settings.copy_queue.key()));
    }
    // Absent is on.
    if !settings.recorders_priority {
        out.push_str("recorders_priority = off\n");
    }
    if !settings.render_priority {
        out.push_str("render_priority = off\n");
    }
    // Absent is on.
    if !settings.rt_gather {
        out.push_str("rt_gather = off\n");
    }
    // A trial: absent is off.
    if settings.early_submit {
        out.push_str("early_submit = on\n");
    }
    out.push_str("# FSR 4 DLL folder (empty = the official DLLs beside the binary)\n");
    // Quoted, so a `#` or an edge space stays part of the path.
    if settings.fsr4_dll_dir.is_empty() {
        out.push_str("fsr4_dll_dir = \n");
    } else {
        out.push_str(&format!("fsr4_dll_dir = \"{}\"\n", settings.fsr4_dll_dir));
    }
    out.push_str("# Threads of the conversion before the game starts: auto (from the PC's processors and free memory)\n");
    out.push_str("# or a number from 1. Fewer leave the PC freer and need less memory, but take longer\n");
    let threads = settings.conversion_threads.map_or_else(|| AUTO.to_owned(), |n| n.to_string());
    out.push_str(&format!("conversion_threads = {threads}\n"));
    out.push_str("# For developers and testers: the key that starts a frame log in the game and ends it (a file in the\n");
    out.push_str("# logs folder, docs/debugging.md): off/F1/F2/F3/F4/F5/F6/F12. The game no longer gets that key\n");
    let key = settings.frame_log_key.map_or_else(|| "off".to_owned(), |number| format!("F{number}"));
    out.push_str(&format!("frame_log_key = {key}\n"));
    out.push_str("# Screen effects of the game (next launch): on = drawn as the game does, off = left out.\n# The first start after a change prepares a few shaders first\n");
    for effect in Effect::ALL {
        out.push_str(&format!("# {}\n", effect.about()));
        out.push_str(&format!("{} = {}\n", effect.key(), if settings.effects.on(effect) { "on" } else { "off" }));
    }
    out.push_str("# Fixes for faults of the title itself (next launch): on/off. Off installs nothing\n");
    for fix in Fix::ALL {
        for line in fix.about() {
            out.push_str(&format!("# {line}\n"));
        }
        out.push_str(&format!("{} = {}\n", fix.key(), if settings.fixes.on(fix) { "on" } else { "off" }));
    }
    out.push_str("# The console whose settings were last taken for the title members: none/series-s/series-x/ps5/ps5-pro.\n");
    out.push_str("# Only the name shown; the members below are what counts\n");
    out.push_str(&format!("console_profile = {}\n", settings.console_profile.map_or(NONE, Profile::key)));
    out.push_str("# Title members: title (its own) or a choice: low/medium/high/ultra, off/on, a number\n");
    for (knob, choice) in KNOBS.iter().zip(settings.title.iter()).filter(|(knob, _)| knob.state.adjustable()) {
        let value = choice.and_then(|c| knob.kind.file_value(c)).unwrap_or_else(|| TITLE_OWN.to_owned());
        out.push_str(&format!("title.{} = {}\n", knob.key, value));
    }
    out
}

/// Every setting of [`render`] with its value; of a folder only whether there is one.
fn values(settings: &Settings) -> Vec<(String, String)> {
    let lines = render(settings);
    let pairs = lines.lines().filter(|line| !line.starts_with('#')).filter_map(|line| line.split_once('='));
    pairs
        .filter(|(key, _)| key.trim() != DEFAULTS_KEY)
        .map(|(key, value)| match (key.trim(), value.trim()) {
            (key @ "fsr4_dll_dir", folder) if !folder.is_empty() => (key.to_owned(), "own".to_owned()),
            (key, value) => (key.to_owned(), value.to_owned()),
        })
        .collect()
}

fn told(values: impl Iterator<Item = (String, String)>) -> String {
    values.map(|(key, value)| format!("{key}={value}")).collect::<Vec<_>>().join(" ")
}

/// Every setting for the log. A title level left to the title is told with the
/// value its preset ships, when it names one: `title.hair=title(high)`.
pub fn summary(settings: &Settings) -> String {
    told(values(settings).into_iter().map(|(key, value)| {
        let index = key.strip_prefix("title.").filter(|_| value == TITLE_OWN).and_then(knobs::by_key);
        let shipped = index.and_then(|index| {
            let kind = KNOBS[index].kind;
            kind.file_value(kind.choice_of_bits(crate::profiles::shipped(index)?)?)
        });
        let value = shipped.map_or(value, |shipped| format!("{TITLE_OWN}({shipped})"));
        (key, value)
    }))
}

/// The settings of `now` that differ from `before`, for the log.
pub fn changes(before: &Settings, now: &Settings) -> String {
    told(values(now).into_iter().zip(values(before)).filter(|(now, before)| now != before).map(|(now, _)| now))
}

/// Reads the file at `path`; a missing file is the defaults (whether the
/// first start is still to be decided is the hub's, [`crate::hub::init`]).
pub fn load(path: &Path) -> Result<Settings, FileError> {
    load_all(path).map(|(settings, _)| settings)
}

/// [`load`], and the lines this build does not know.
pub fn load_all(path: &Path) -> Result<(Settings, Vec<Unknown>), FileError> {
    match std::fs::read_to_string(path) {
        Ok(text) => parse_all(&text),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok((Settings::default(), Vec::new())),
        Err(error) => Err(FileError::Io(format!("{}: {error}", path.display()))),
    }
}

/// Writes the file at `path` whole ([`enginehook_contract::durable`]). The lines of the file there
/// that this build does not know go into the new one; a file it refuses is
/// kept as `.ini.old1`, `.ini.old2`, ...
pub fn save(path: &Path, settings: &Settings) -> Result<(), FileError> {
    let io = |error: std::io::Error| FileError::Io(format!("{}: {error}", path.display()));
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(io)?;
    }
    let mut text = render(settings);
    match load_all(path) {
        Ok((_, unknown)) if unknown.is_empty() => {}
        Ok((_, unknown)) => {
            text.push_str("# Keys this version does not know, kept as they were\n");
            unknown.iter().for_each(|line| text.extend([&line.text, "\n"]));
        }
        Err(_) => {
            let mut n = 1;
            let mut kept = path.with_extension("ini.old1");
            while kept.try_exists().map_err(io)? {
                n += 1;
                kept = path.with_extension(format!("ini.old{n}"));
            }
            std::fs::copy(path, &kept).map_err(io)?;
        }
    }
    enginehook_contract::durable::save(path, text).map_err(io)
}
