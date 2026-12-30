//! The result as text: its first lines say everything that matters and are
//! what the launcher shows ([`Summary`]). No name of a person, PC or folder.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use enginehook_adapter::benchmark::{Flown, MEASURED, WARM_UP};
use enginehook_contract::sink::start_fact;
use enginehook_settings::group::Group;
use enginehook_settings::knobs::KNOBS;
use enginehook_settings::layout::value_text;
use enginehook_settings::model::{Field, FpsCap, PresentMode, Settings, Upscaler, fsr4_active, own_upscaler};

use super::figures::Figures;

/// Raised when the route, the time or the conditions change: only results of
/// one number can be compared.
const ROUTE: u32 = 1;
const NAME: &str = "enginehook-benchmark-";
const NOT_VALID: &str = "Not valid";
/// The lines the launcher shows, after the first.
const SHOWN: usize = 3;

pub(super) fn file_name(stamp: &str) -> String {
    format!("{NAME}{stamp}.txt")
}

/// The newest result in `results`.
pub(crate) fn newest(results: &Path) -> Option<PathBuf> {
    let ours = |p: &PathBuf| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(NAME) && n.ends_with(".txt"));
    // The names hold the time: the last is the newest.
    std::fs::read_dir(results).ok()?.flatten().map(|e| e.path()).filter(ours).max()
}

/// A result, as the launcher shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Summary {
    pub file: PathBuf,
    pub valid: bool,
    pub lines: String,
    /// The whole text, to copy.
    pub text: String,
}

impl Summary {
    pub fn read(file: PathBuf) -> std::io::Result<Summary> {
        let text = std::fs::read_to_string(&file)?;
        let lines: Vec<&str> = text.lines().skip(1).take(SHOWN).collect();
        let valid = !lines.first().is_none_or(|line| line.starts_with(NOT_VALID));
        Ok(Summary { file, valid, lines: lines.join("\n"), text })
    }
}

/// The PC, as far as a result needs it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Pc {
    pub card: String,
    pub driver: String,
    pub windows: String,
    pub build: String,
    /// The frame limits of the driver's panel, where the driver tells them.
    pub limits: Option<String>,
}

impl Pc {
    /// What the start of the program recorded for its log, and what the
    /// driver answers now.
    pub fn asked() -> Pc {
        let (card, driver) = card(&start_fact("gpu").unwrap_or_default());
        Pc {
            card,
            driver,
            windows: start_fact("windows").unwrap_or_else(unknown),
            build: format!("{} ({}, {})", env!("CARGO_PKG_VERSION"), enginehook_d3d12::gpu_build::FLAVOUR, env!("ENGINEHOOK_COMMIT")),
            limits: enginehook_d3d12::machine::card::driver_frame_limits(),
        }
    }
}

fn unknown() -> String {
    "unknown".to_owned()
}

/// The name and the driver's version in `"<name>" id=.. driver version=..`.
pub(super) fn card(fact: &str) -> (String, String) {
    let name = fact.strip_prefix('"').and_then(|rest| rest.split_once('"')).map(|(name, _)| name.to_owned());
    let driver = fact.rsplit_once("version=").map(|(_, version)| version.to_owned());
    (name.unwrap_or_else(unknown), driver.unwrap_or_else(unknown))
}

/// Whether the picture was set up anew between the start and the end.
pub(super) fn changed(from: &Settings, to: &Settings) -> bool {
    let picture = |s: &Settings| (s.fps_cap, s.present, s.internal, s.upscaler, s.render_scale, s.fsr4_model, s.title);
    picture(from) != picture(to)
}

/// The size of the picture, and in plain words whether it is upscaled.
fn scaling(settings: &Settings) -> String {
    let ((rw, rh), (ow, oh)) = (settings.render_size(), settings.output_size());
    let upscaler = value_text(settings, Field::Upscaler);
    if !settings.upscaler.scales() {
        return format!("Resolution {ow}x{oh}, native: no upscaling");
    }
    let model = match fsr4_active() {
        Some(active) if settings.upscaler == Upscaler::Temporal && !own_upscaler() => format!(", {active}"),
        _ => String::new(),
    };
    if (rw, rh) == (ow, oh) {
        return format!("Resolution {ow}x{oh}, rendered in full: {upscaler}{model} smooths edges only");
    }
    format!("UPSCALED with {upscaler}{model}: rendered at {rw}x{rh}, shown at {ow}x{oh} ({} %)", settings.render_percent())
}

/// What holds the frame rate down. The benchmark takes our limits off: one is
/// here only when the player set it during the run, which is then not valid.
fn limit(settings: &Settings, driver: Option<&str>) -> String {
    let cap = match settings.fps_cap {
        FpsCap::Fps(_) => Some(format!("frame cap {} fps", settings.fps_cap.key())),
        FpsCap::Auto => Some("the automatic frame cap".to_owned()),
        FpsCap::Uncapped => None,
    };
    let vsync = (settings.present == PresentMode::Vsync).then(|| "V-sync".to_owned());
    let limits: Vec<String> = cap.into_iter().chain(vsync).collect();
    let ours = if limits.is_empty() { "No frame cap, no V-sync".to_owned() } else { format!("Limited by {}", limits.join(" and ")) };
    match driver {
        Some(driver) => format!("{ours}, but the driver's panel is set to {driver}"),
        None => ours,
    }
}

fn rate(fps: Option<f64>) -> String {
    fps.map_or_else(|| "too few frames".to_owned(), |fps| format!("{fps:.1} fps"))
}

/// What the 1 % low is, for whoever reads a result.
pub(crate) const LOWS_SAID: &str = "The 1 % low is the mean of the slowest 1 % of the frames, as fps; the 0.1 % low likewise.";

/// The figures everybody asks for, in one line. The frame log ends with the
/// same line ([`crate::frame_log`]).
pub(crate) fn headline(out: &mut String, f: &Figures) {
    let _ = writeln!(out, "Average {:.1} fps   1 % low {}   0.1 % low {}   Worst frame {:.1} ms", f.average, rate(f.low_1), rate(f.low_01), f.worst_ms);
}

/// The size of the picture and what limits the frame rate: two lines.
pub(crate) fn picture(out: &mut String, settings: &Settings, pc: &Pc) {
    let _ = writeln!(out, "{}\n{}", scaling(settings), limit(settings, pc.limits.as_deref()));
}

/// What held the frames, after the headline.
pub(crate) fn held(out: &mut String, f: &Figures) {
    let _ = writeln!(out, "99th percentile   {} (another figure than the 1 % low)", rate(f.percentile_99));
    let _ = writeln!(out, "Card still busy   in {:.0} % of the frames (near 100: the graphics card is the limit; near 0: the processor)", f.gpu_behind);
    let _ = writeln!(out, "Driver compiles   during {} frames", f.compiling);
    let _ = writeln!(out, "Over VRAM budget  {} frames", f.over_budget);
}

/// The PC and the settings that change the speed.
pub(crate) fn conditions(out: &mut String, settings: &Settings, pc: &Pc) {
    let _ = writeln!(out, "Graphics card     {}\nDriver            {}\nWindows           {}", pc.card, pc.driver, pc.windows);
    let _ = writeln!(out, "Quality           {}", value_text(settings, Field::Preset));
    let _ = writeln!(out, "Console profile   {}", value_text(settings, Field::Profile));
    for (i, knob) in KNOBS.iter().enumerate().filter(|(_, knob)| knob.group == Group::RayTracing) {
        let _ = writeln!(out, "{:<25} {}", knob.label.english(), value_text(settings, Field::Title(i)));
    }
}

pub(super) fn text(flown: &Flown, settings: &Settings, changed: bool, pc: &Pc) -> String {
    let mut out = format!("EngineHook benchmark, route {ROUTE}, EngineHook {}\n", pc.build);
    let figures = Figures::of(&flown.frames);
    let spoiled = flown.spoiled.or(changed.then_some("the settings were changed during the run")).or(figures.is_none().then_some("no frame was shown"));
    if let Some(why) = spoiled {
        let _ = writeln!(out, "{NOT_VALID}: {why}. Run it again");
    }
    if let Some(f) = &figures {
        headline(&mut out, f);
    }
    picture(&mut out, settings, pc);
    out.push('\n');

    if let Some(f) = &figures {
        let _ = writeln!(out, "Measured          {} frames in {:.1} s, after a warm-up of {} s that is not counted", f.frames, f.seconds, WARM_UP.as_secs());
        held(&mut out, f);
        let _ = writeln!(out, "Waited for files  {} game updates\n", flown.file_waits);
    }
    conditions(&mut out, settings, pc);
    let _ = write!(
        out,
        "\n{LOWS_SAID}\n\
         The same in every run: place, 15:00, clear sky, camera route of {} s, no save.\n\
         Not the same: which cars and people are there, the drive's speed, temperatures, other programs.\n\
         Compare results of the same route number only, and take two or three runs.\n",
        MEASURED.as_secs()
    );
    out
}
