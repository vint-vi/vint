// VINT, 2026-12-30. Keep VISE separate from data mods and benchmarks.
//! The official benchmark: `enginehook benchmark`, the launcher's button. It
//! starts the title like Play, but with a data folder of its own ([`folder`])
//! and with the seam that flies the camera (`enginehook_adapter::benchmark`),
//! and writes the result as a text file ([`figures`], [`report`]). Play knows
//! nothing of it.

mod figures;
pub(crate) mod desktop;
mod folder;
pub(crate) mod report;
#[cfg(feature = "telemetry")]
mod trial;
#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::OnceLock;

use anyhow::{Context, Result};
use enginehook_adapter::benchmark::{Flown, SEAM};
use enginehook_contract::refusal::{Refusal, stop};
use enginehook_host::{Config, data_folder};
use enginehook_seam::sitetable::ImageIdentity;
use enginehook_settings::hub;
use enginehook_settings::model::Settings;

pub(crate) use folder::Folders;
pub(crate) use figures::Figures;
pub(crate) use report::{Summary, newest};

use crate::play;

const NOT_WRITTEN: Refusal = Refusal::new("benchmark-result-not-written");

/// The benchmark's options: which title to start, as for `play`.
#[derive(clap::Args, Clone, Debug)]
pub(crate) struct Benchmark {
    // VINT, 2026-12-30. The supervising process checks the same game path.
    pub(crate) exe: Option<PathBuf>,
    #[command(flatten)]
    pub(crate) launcher: play::Launcher,
    #[cfg(feature = "telemetry")]
    #[command(flatten)]
    trial: trial::Options,
}

/// What the end of the flight needs.
struct Start {
    results: PathBuf,
    settings: Settings,
}

static START: OnceLock<Start> = OnceLock::new();

/// A run of the title that is a benchmark: only this module makes one.
pub(crate) struct Flight {
    results: PathBuf,
}

impl Flight {
    /// Writes the benchmark's places into the title, after all the others.
    pub(crate) fn install(self, image_base: usize, observed: &ImageIdentity) {
        START.get_or_init(|| Start { results: self.results, settings: hub::settings() });
        if let Err(refusal) = enginehook_adapter::benchmark::install(image_base, observed, finished) {
            stop(SEAM, refusal);
        }
        tracing::info!("benchmark: installed; the camera starts when the city is there");
    }
}

/// Takes off every limit of the frame rate for this process, before the seams
/// read the settings: the cap (the title's own limiter and ours), v-sync and
/// the 30 fps of a minimised window. No file is written.
pub(crate) fn lift_frame_limits() {
    // VINT, 2026-12-30. Only a benchmark may pin a label to the HUD.
    if let Ok(label) = std::env::var("ENGINEHOOK_BENCHMARK_LABEL") {
        enginehook_adapter::title_settings::overlay::flight_label(&label);
    }
    hub::lift_frame_limits();
    enginehook_d3d12::present::pacer::never_hold_minimised();
    tracing::info!("benchmark: no frame cap, no V-sync, also when minimised");
}

/// Runs the benchmark. Everything the title writes goes to the run's folder.
pub(crate) fn start(options: &Benchmark) -> Result<()> {
    // The title starting itself again would run in the run's own folder.
    anyhow::ensure!(std::env::var_os("ENGINEHOOK_RELAUNCHED_FROM").is_none(), "the game asked to start again during the benchmark: run it again");
    #[cfg(feature = "telemetry")]
    options.trial.set()?;
    let own_console = play::console_is_ours();
    let player = data_folder::open_for(options.exe.as_deref())?;
    let folders = Folders::of(&player.data_dir);
    // The launcher looks for the log of a failed start there.
    let own = Config { data_dir: folders.run.clone(), ..player.clone() };
    let record = |e: &anyhow::Error| play::record_startup_error(&own, play::Log::Game, e);
    let config = crate::progress::link::connect(options.launcher.channel.as_deref())
        .and_then(|_| ready(&player, &folders))
        .inspect_err(record)?;
    let play = play::Play { exe: options.exe.clone(), no_mods: true, title_args: Vec::new(), launcher: play::Launcher { channel: None, progress_json: false, vint_launcher: false }, vint_vise: None, vint_data_mods: false, vint_saves: None };
    let ready = play::prepare(&play, &config, crate::run::BENCHMARK).inspect_err(record)?;
    if options.launcher.vint_launcher && crate::progress::link::connected() {
        desktop::enable();
    }
    crate::launcher::controls_from_file(&config);
    crate::init_logging();
    crate::say_data_folder(&config);
    play::minimise_console(own_console);
    enginehook_hle::runtime::set_title_args(vec![enginehook_hle::modules::xgame::SKIP_INTRO.to_owned()]);
    crate::run::run(&ready.exe, false, true, Some(Flight { results: folders.results }))
        .inspect_err(|e| enginehook_contract::sink::urgent(&format!("Error: {e:#}\n")))
}

/// Holds the player's folder, makes the run's and makes it this process's
/// data folder. The cache stays the player's: the same shaders, and nothing is
/// converted twice.
fn ready(player: &Config, folders: &Folders) -> Result<Config> {
    std::mem::forget(play::hold(&player.data_dir)?);
    folders.make_ready(&player.data_dir)?;
    // SAFETY: the start of the program, before its threads.
    unsafe {
        std::env::set_var("ENGINEHOOK_HOME", &folders.run);
        std::env::set_var("ENGINEHOOK_CACHE_DIR", &player.cache_dir);
    }
    play::one_at_a_time()?;
    data_folder::open()
}

/// The end of the flight, on the title's main thread: the result is written,
/// then the title ends as when the player closes it.
fn finished(flown: Flown) -> ! {
    // VINT, 2026-12-30. Drain the measurement boundary after scoring has stopped.
    #[cfg(feature = "telemetry")]
    if !enginehook_telemetry::reload::flush() {
        tracing::warn!("benchmark: the reload trace did not finish writing");
    }
    #[cfg(feature = "telemetry")]
    if enginehook_telemetry::ab::trial().is_some() {
        tracing::info!("benchmark: an A/B trial has no result file of the benchmark");
        enginehook_hle::modules::lifecycle::end_run()
    }
    match write(&flown) {
        Ok(file) => {
            tracing::info!(file = %file.display(), "benchmark: the result is written");
            desktop::written(&file);
        }
        Err(e) => {
            enginehook_contract::sink::urgent(&format!("Error: the benchmark's result was not written: {e:#}\n"));
            enginehook_hle::modules::lifecycle::run_before_end();
            stop(SEAM, NOT_WRITTEN);
        }
    }
    enginehook_hle::modules::lifecycle::end_run()
}

fn write(flown: &Flown) -> Result<PathBuf> {
    let start = START.get().context("the benchmark's start")?;
    let settings = hub::running();
    let changed = report::changed(&start.settings, &settings);
    let text = report::text(flown, &settings, changed, &report::Pc::asked());
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    std::fs::create_dir_all(&start.results).with_context(|| format!("creating {}", start.results.display()))?;
    let file = start.results.join(report::file_name(&play::stamp(now)));
    enginehook_contract::privacy::write_file(&file, text).with_context(|| format!("writing {}", file.display()))?;
    Ok(file)
}
