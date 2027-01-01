// VINT, 2026-12-30. Keep VISE separate from data mods and benchmarks.
// Text to the console goes through the privacy filter.
#[allow(unused_imports)]
#[macro_use(print, println, eprint, eprintln)]
extern crate enginehook_contract;

/// A line of the preparation's outcome, for the console and for the log.
#[cfg(windows)]
macro_rules! told {
    ($($line:tt)*) => {{
        let line = format!($($line)*);
        println!("{line}");
        tracing::info!("preparation: {line}");
    }};
}

#[cfg(all(windows, feature = "camera-bench"))]
mod camera_bench;
mod census;

mod measure;
#[cfg(windows)]
mod benchmark;
#[cfg(windows)]
mod frame_log;
#[cfg(windows)]
mod native_host;
mod inspect;
mod mods;
#[cfg(windows)]
mod convert;
mod d3d12_runtime;
#[cfg(windows)]
mod launcher;
#[cfg(windows)]
mod pieces;
mod play;
#[cfg(windows)]
mod precompile;
#[cfg(windows)]
mod prepare;
#[cfg(windows)]
mod prewarm;
#[cfg(windows)]
mod processor;
#[cfg(windows)]
mod progress;
#[cfg(windows)]
mod texture_catalog;
// VINT, 2026-12-30. Machine-readable status and supervision for the desktop launcher.
#[cfg(windows)]
mod supervision;
#[cfg(windows)]
mod vise;
mod run;
mod saves;
mod shader;
#[cfg(all(windows, feature = "shader-capture"))]
mod shader_capture;

use std::path::{Path, PathBuf};

use anyhow::Result;
use clap::{Parser, Subcommand};

#[cfg(windows)]
pub(crate) use d3d12_runtime::{check_d3d12_beside, match_d3d12_core};

#[derive(Parser)]
#[command(
    // VINT, 2026-12-30. Match the standalone executable.
    name = "vint-native",
    version,
    about = "Run a console title natively on Windows"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[allow(clippy::large_enum_variant)]
#[derive(Subcommand)]
enum Command {
    /// Fills the shader stage store without running the title: the boot
    /// shader stage, on every CPU at the lowest priority.
    Precompile {
        /// The title executable (its folder holds `shaders.rpf`).
        exe: PathBuf,
    },
    /// Catalogs every streamed texture of the title's `.ttpf` stores against
    /// the `assets` cache, offline and read-only: a TSV with one row per
    /// texture and a Markdown summary (formats, sizes, mips, stores, top
    /// textures, codec and duplicate estimates). No GPU device is created and
    /// nothing is written to the cache.
    #[cfg(windows)]
    TextureCatalog {
        /// The title executable (its folder holds the `.ttpf` stores).
        exe: PathBuf,
        /// Output folder (created).
        #[arg(long)]
        out: PathBuf,
        /// Threads for the walk and the sample.
        #[arg(long, default_value_t = 4)]
        threads: usize,
        /// Percent of stored units decompressed and recompressed to estimate
        /// a codec change (0: none).
        #[arg(long, default_value_t = 2)]
        sample: u32,
        /// The `assets` cache folder holding `store.manifest` and `store.data`
        /// (default: the configured cache's).
        #[arg(long)]
        assets: Option<PathBuf>,
        /// The folder holding `dstorage.dll` (default: this binary's).
        #[arg(long)]
        dll_dir: Option<PathBuf>,
    },
    /// Warms the shader, pipeline and streamed-texture caches without
    /// running the title: what the first window prepares at boot (archive
    /// pieces, textures, shaders, pipelines), to the end, in the foreground.
    /// Run the binary the game runs.
    #[cfg(windows)]
    Prewarm {
        /// The title executable (its folder holds `shaders.rpf` and the
        /// `.ttpf` stores).
        exe: PathBuf,
        /// Only the first N listed pipelines and the shaders they read (a
        /// test of the path; the boot still does the rest). No textures or
        /// archive pieces.
        #[arg(long)]
        limit: Option<usize>,
        /// Textures only, without a device: walk and key every store and
        /// the list, count what is stored and what is missing, and write
        /// nothing.
        #[arg(long, conflicts_with = "limit")]
        dry_run: bool,
        /// Start an empty driver shader cache: every pipeline compiles again
        /// (9 to 15 minutes). Frees the compiled code of old builds.
        #[arg(long, conflicts_with_all = ["limit", "dry_run"])]
        fresh_driver_cache: bool,
        /// Warm recorded pipelines and their shaders without converting any
        /// archives or textures. Both converted stores must already be current.
        #[arg(long, conflicts_with_all = ["limit", "dry_run", "fresh_driver_cache", "for_game"])]
        pipelines_only: bool,
        /// Started by a game that waits for it: works under that game's lock.
        #[arg(long, hide = true, conflicts_with_all = ["limit", "dry_run", "fresh_driver_cache"])]
        for_game: bool,
        #[command(flatten)]
        launcher: play::Launcher,
    },
    /// VINT, 2026-12-31. Check original streamed ranges without preparing any cache.
    #[cfg(windows)]
    CheckGameFiles {
        exe: PathBuf,
        #[arg(long)]
        progress_json: bool,
    },
    /// Read-only inspection of the title, graphics device and prepared stores.
    #[cfg(windows)]
    Status {
        exe: PathBuf,
        /// Report progress and results as one JSON object per line.
        #[arg(long)]
        progress_json: bool,
        #[command(flatten)]
        preview: supervision::status::Preview,
    },
    Inspect {
        file: PathBuf,
        #[arg(long)]
        imports: bool,
        #[arg(long)]
        exports: bool,
    },
    Census {
        paths: Vec<PathBuf>,
        #[arg(long)]
        strict: bool,
        #[arg(long)]
        missing: bool,
    },
    LibExports {
        lib: PathBuf,
        #[arg(long)]
        list: bool,
    },
    ShaderInfo {
        paths: Vec<PathBuf>,
        #[arg(long)]
        verbose: bool,
    },
    #[cfg(windows)]
    Play(play::Play),
    /// Flies a camera over a fixed route in the city and writes the frame
    /// rates: the launcher's Benchmark button. Your saves and settings are not
    /// touched.
    #[cfg(windows)]
    Benchmark(benchmark::Benchmark),
    #[cfg(windows)]
    Pads {
        #[arg(long, default_value_t = 60)]
        seconds: u64,
    },
    /// Reads one mod (a folder or a zip) and says in plain words whether it
    /// would be used and what in it is not. Also `--check-mod <path>`.
    CheckMod {
        path: PathBuf,
    },
    /// VINT, 2026-12-31. Preview Direct data mods or edit the player's order offline.
    #[cfg(windows)]
    DirectMods(mods::desktop::Options),
    Run {
        exe: PathBuf,
        #[arg(long)]
        strict: bool,
        #[arg(long)]
        execute: bool,
        #[cfg(all(windows, feature = "shader-capture"))]
        #[command(flatten)]
        capture: shader_capture::Options,
        #[arg(last = true)]
        title_args: Vec<String>,
    },
    Config,
    /// The saves: copies, restore, import from another program, phone photos.
    Saves {
        #[command(subcommand)]
        action: saves::Action,
    },
    /// Checks a translation file as the build does (docs/translating.md).
    CheckLanguage {
        /// `<code>.ftl`, such as `it.ftl`.
        file: PathBuf,
    },
}

/// The program started with nothing after its name (a double click) opens the
/// launcher's window ([`launcher`]); everything else goes to the commands.
fn opens_launcher(args: usize) -> bool {
    cfg!(windows) && args <= 1
}

/// Options alone (`--set ...`) are the game's: `play` is put before them.
fn with_play(mut args: Vec<std::ffi::OsString>) -> Vec<std::ffi::OsString> {
    let first = args.get(1).map(|a| a.to_string_lossy().into_owned());
    let to_play = match first.as_deref() {
        None => false,
        Some("-h" | "--help" | "-V" | "--version") => false,
        Some(mods::CHECK_OPTION) => {
            args[1] = mods::CHECK_COMMAND.into();
            false
        }
        Some(a) => a.starts_with('-'),
    };
    if to_play && cfg!(windows) {
        args.insert(1.min(args.len()), "play".into());
    }
    args
}

/// The log, and the one synchronous writer every `STRICT STOP` and panic
/// goes through (stderr and the run log, flushed before the abort).
fn init_logging() {
    enginehook_host::logging::init("info");
    enginehook_contract::sink::set_urgent(enginehook_host::logging::write_now);
    start_facts();
}

/// This build's part of the start line. The device open adds the GPU and
/// writes the line (`enginehook_d3d12::device`); a stop repeats what is known.
fn start_facts() {
    use enginehook_contract::sink::add_start_fact;
    add_start_fact("flavour", enginehook_d3d12::gpu_build::FLAVOUR);
    add_start_fact("commit", env!("ENGINEHOOK_COMMIT"));
    add_start_fact("build", env!("ENGINEHOOK_BUILD"));
    add_start_fact("options", env!("ENGINEHOOK_OPTIONS"));
    #[cfg(windows)]
    add_start_fact("windows", windows_version());
    if let Some(folder) = std::env::current_exe().ok().as_deref().and_then(std::path::Path::parent) {
        add_start_fact("directstorage", enginehook_d3d12::storage::runtime_version(folder));
    }
}

/// `major.minor.build`, as the kernel says it (no compatibility shim).
#[cfg(windows)]
fn windows_version() -> String {
    use windows_sys::Win32::System::SystemInformation::OSVERSIONINFOW;
    // SAFETY: plain integers and an array; all zeroes is a value of it.
    let mut info: OSVERSIONINFOW = unsafe { std::mem::zeroed() };
    info.dwOSVersionInfoSize = size_of::<OSVERSIONINFOW>() as u32;
    // SAFETY: a structure of the size it states.
    if unsafe { windows_sys::Wdk::System::SystemServices::RtlGetVersion(&mut info) } != 0 {
        return "unknown".to_owned();
    }
    format!("{}.{}.{}", info.dwMajorVersion, info.dwMinorVersion, info.dwBuildNumber)
}

/// The log's first line: which folder is in use, and what chose it.
fn say_data_folder(config: &enginehook_host::Config) {
    tracing::info!(folder = %config.data_dir.display(), chosen_by = %config.data_from, "data folder");
}

fn main() -> std::process::ExitCode {
    // Before our first allocation.
    #[cfg(all(windows, feature = "telemetry"))]
    measure::os_owners::install();
    // Before the first line of output.
    enginehook_host::privacy::start();
    enginehook_host::privacy::program();
    enginehook_host::privacy::panics();
    // A translator's files beside the program are laid over the built-in ones.
    if let Some(folder) = std::env::current_exe().ok().as_deref().and_then(std::path::Path::parent) {
        enginehook_text::read_beside(folder.join("lang"));
    }
    match run_command() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            // Not returned from `main`: the runtime writes past the filter.
            #[cfg(windows)]
            if supervision::requested(std::env::args_os().skip(1)) {
                supervision::report_error(&error);
                return std::process::ExitCode::FAILURE;
            }
            eprintln!("Error: {error:?}");
            std::process::ExitCode::FAILURE
        }
    }
}

/// `check-language`: what is wrong with a translation file, by line, and how
/// much of it is still English. Fails when a text must be corrected.
fn check_language(file: &std::path::Path) -> Result<()> {
    let code = file.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default();
    let known = || enginehook_text::Lang::ALL.map(enginehook_text::Lang::code).join(", ");
    let lang = enginehook_text::Lang::from_code(&code).ok_or_else(|| anyhow::anyhow!("{code}.ftl is not the file of a known language ({})", known()))?;
    let source = std::fs::read_to_string(file).map_err(|error| anyhow::anyhow!("{}: {error}", file.display()))?;
    let (wrong, missing) = enginehook_text::check_file(&source, lang);
    for problem in &wrong {
        println!("{problem}");
    }
    let all = enginehook_text::NAMES.len();
    println!("{} ({}): {} of {all} texts written, {} still English, {} to correct", lang.name(), lang.code(), all - missing.len(), missing.len(), wrong.len());
    for name in missing.iter().take(20) {
        println!("  not written yet: {name}");
    }
    if missing.len() > 20 {
        println!("  ... and {} more", missing.len() - 20);
    }
    anyhow::ensure!(wrong.is_empty(), "{} texts to correct", wrong.len());
    Ok(())
}

/// What the settings file says of the shader translator's passes, of names for
/// the GPU's work and of the debug layer, before any command opens the store of shaders or the
/// device. A file that cannot be read is told by the command that needs it.
fn backend_settings() -> Result<()> {
    use enginehook_d3d12::pipeline;
    let Ok(config) = enginehook_host::Config::load() else { return Ok(()) };
    if config.gpu_events {
        enginehook_d3d12::measure::gpu_events::ask();
    }
    if config.gpu_validation {
        enginehook_d3d12::device::ask_gpu_validation();
    }
    pipeline::set_shader_savings(&config.shader_savings).map_err(|r| {
        let names = pipeline::shader_saving_names().join(", ");
        anyhow::anyhow!("{}: [shaders.savings] in {} may name {names}", r.name(), config.file.display())
    })
}

fn run_command() -> Result<()> {
    backend_settings()?;
    #[cfg(windows)]
    if opens_launcher(std::env::args_os().len()) {
        return launcher::run();
    }
    #[cfg(windows)]
    match_d3d12_core();
    #[cfg(windows)]
    check_d3d12_beside();
    #[cfg(all(windows, feature = "diagnostics"))]
    if std::env::var_os("ENGINEHOOK_AUDIO_CAPTURE").is_some() {
        init_logging();
        if enginehook_hle::modules::audio::capture::child() {
            return Ok(());
        }
    }
    let cli = match Cli::try_parse_from(with_play(std::env::args_os().collect())) {
        Ok(cli) => cli,
        Err(e) => {
            // Not `e.print()`: it repeats the arguments past the filter.
            #[cfg(windows)]
            if e.use_stderr() && supervision::requested(std::env::args_os().skip(1)) {
                anyhow::bail!("{}", e.render());
            }
            if e.use_stderr() {
                eprint!("{}", e.render());
            } else {
                print!("{}", e.render());
            }
            #[cfg(windows)]
            if e.use_stderr() && play::console_is_ours() {
                println!("Press Enter to close.");
                let _ = std::io::stdin().read_line(&mut String::new());
            }
            std::process::exit(e.exit_code());
        }
    };
    #[cfg(windows)]
    if let Some(result) = supervision::run(&cli.command) {
        return result;
    }
    #[cfg(windows)]
    if let Command::DirectMods(options) = &cli.command {
        return mods::desktop::run(options);
    }
    #[cfg(windows)]
    if let Command::Play(options) = &cli.command {
        let own_console = play::console_is_ours();
        // A start that fails says why in a log: the launcher shows it.
        let record = |config: &enginehook_host::Config, e: &anyhow::Error| play::record_startup_error(config, play::Log::Game, e);
        // First: until then the launcher's pipes could reach another process.
        progress::link::connect(options.launcher.channel.as_deref()).and_then(|_| play::one_at_a_time()).inspect_err(|e| {
            // The log is in the data folder: not where that may not be.
            if let Ok(config) = enginehook_host::Config::load()
                && enginehook_host::data_folder::check_place_for(&config, options.exe.as_deref()).is_ok()
            {
                record(&config, e);
            }
        })?;
        let config = enginehook_host::data_folder::open_for(options.exe.as_deref())?;
        // VINT has backed up the shared profile. The standalone restore
        // journal belongs to a different tree and must never touch it.
        if options.vint_saves.is_some() {
            anyhow::ensure!(options.launcher.vint_launcher, "Shared saves require VINT Play");
        } else {
            saves::before_start(&config).inspect_err(|e| record(&config, e))?;
        }
        let ready = play::prepare(options, &config, run::PLAY).inspect_err(|e| record(&config, e))?;
        launcher::controls_from_file(&config);
        init_logging();
        say_data_folder(&config);
        let vise = options.vint_vise;
        anyhow::ensure!(vise.is_none() || options.launcher.vint_launcher, "VISE requires the VINT launcher");
        if options.vint_data_mods {
            anyhow::ensure!(options.launcher.vint_launcher && vise.is_none() && !options.no_mods, "Data mods require Direct Play without VISE");
            let settings = enginehook_settings::file::load(&config.data_dir.join(enginehook_settings::file::FILE_NAME))
                .map_err(|e| anyhow::anyhow!("Invalid renderer settings: {e}"))?;
            anyhow::ensure!(settings.storage_mode == enginehook_settings::model::StorageMode::Direct, "Data mods require Direct storage");
        }
        if !options.no_mods && vise.is_none() && (!options.launcher.vint_launcher || options.vint_data_mods) {
            mods::at_start(&config.data_dir);
        }
        play::minimise_console(own_console);
        enginehook_hle::runtime::set_title_args(options.title_args.clone());
        return run::with_vise(&ready.exe, false, true, None, vise, options.vint_saves.as_deref())
            .inspect_err(|e| enginehook_contract::sink::urgent(&format!("Error: {e:#}\n")));
    }
    #[cfg(windows)]
    if let Command::Benchmark(options) = &cli.command {
        return benchmark::start(options);
    }
    #[cfg(windows)]
    if let Command::Prewarm { exe, limit, dry_run, fresh_driver_cache, pipelines_only, for_game, launcher } = &cli.command {
        return prewarm::start(exe, *limit, *dry_run, *fresh_driver_cache, *pipelines_only, *for_game, launcher.channel.as_deref());
    }
    let config = match &cli.command {
        Command::Run { exe, .. } | Command::Precompile { exe } => Some(enginehook_host::data_folder::open_for(Some(exe))?),
        _ => None,
    };
    init_logging();
    if let Some(config) = &config {
        say_data_folder(config);
    }
    #[cfg(windows)]
    if let Command::Precompile { exe } | Command::TextureCatalog { exe, .. } = &cli.command
        && let Some(dir) = exe.parent().filter(|dir| !dir.as_os_str().is_empty())
    {
        enginehook_host::privacy::game(dir);
    }
    match cli.command {
        Command::Inspect {
            file,
            imports,
            exports,
        } => inspect::run(&file, imports, exports),
        Command::Census {
            paths,
            strict,
            missing,
        } => census::run(paths, strict, missing),
        Command::LibExports { lib, list } => inspect::lib_exports(&lib, list),
        Command::ShaderInfo { paths, verbose } => shader::run(paths, verbose),
        #[cfg(windows)]
        Command::Play(_) | Command::Benchmark(_) | Command::DirectMods(_) => unreachable!("handled above"),
        #[cfg(windows)]
        Command::Pads { seconds } => {
            play::pad_settings();
            enginehook_pads::monitor(seconds);
            Ok(())
        }
        Command::Run {
            exe,
            strict,
            execute,
            #[cfg(all(windows, feature = "shader-capture"))]
            capture,
            title_args,
        } => {
            #[cfg(all(windows, feature = "shader-capture"))]
            capture.start()?;
            enginehook_hle::runtime::set_title_args(title_args);
            run::run(&exe, strict, execute, None)
        }
        Command::Config => show_config(),
        Command::Saves { action } => saves::run(action),
        Command::CheckMod { path } => mods::check(&path),
        Command::CheckLanguage { file } => check_language(&file),
        Command::Precompile { exe } => precompile::offline(&exe),
        #[cfg(windows)]
        Command::TextureCatalog { exe, out, threads, sample, assets, dll_dir } => texture_catalog::run(&exe, &out, threads, sample, assets, dll_dir),
        #[cfg(windows)]
        Command::Prewarm { .. } | Command::Status { .. } | Command::CheckGameFiles { .. } => unreachable!("handled above"),
    }
}

fn show_config() -> Result<()> {
    let cfg = enginehook_host::Config::load()?;
    let status = |p: &Option<PathBuf>| match p {
        Some(p) if p.exists() => format!("{}", p.display()),
        Some(p) => format!("{}  (does not exist)", p.display()),
        None => "(not set)".to_owned(),
    };
    println!(
        "config file : {}",
        cfg.source
            .as_ref()
            .map_or("(none)".into(), |p| p.display().to_string())
    );
    println!("game_dir    : {}  ({})", status(&Some(cfg.game())), cfg.game_from);
    println!("data_dir    : {}  ({})", cfg.data_dir.display(), cfg.data_from);
    let cache_from = if cfg.cache_from == enginehook_host::config::Chosen::Default { "in the data folder".to_owned() } else { cfg.cache_from.to_string() };
    println!("cache_dir   : {}  ({cache_from})", cfg.cache_dir.display());
    for t in &cfg.test_titles {
        println!("test_title  : {}", status(&Some(t.clone())));
    }
    report_policy_violations(
        cfg.game_dir
            .iter()
            .chain(&cfg.test_titles)
            .chain([&cfg.cache_dir, &cfg.data_dir]),
        |line| println!("{line}"),
    )?;
    enginehook_host::data_folder::check_place(&cfg)
}

fn report_policy_violations<P: AsRef<Path>>(
    paths: impl IntoIterator<Item = P>,
    mut report: impl FnMut(&str),
) -> Result<()> {
    let mut violations = 0;
    for path in paths {
        if let Err(e) = enginehook_host::ensure_outside_repo(path.as_ref()) {
            report(&format!("POLICY VIOLATION: {e}"));
            violations += 1;
        }
    }
    anyhow::ensure!(
        violations == 0,
        "configuration has {violations} policy violation(s)"
    );
    Ok(())
}

pub(crate) fn default_paths(paths: Vec<PathBuf>) -> Result<Vec<PathBuf>> {
    if !paths.is_empty() {
        return Ok(paths);
    }
    let cfg = enginehook_host::Config::load()?;
    let all: Vec<PathBuf> = cfg.game_dir.into_iter().chain(cfg.test_titles).collect();
    anyhow::ensure!(
        !all.is_empty(),
        "no paths given and none configured (see enginehook.example.toml)"
    );
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::Cli;
    use clap::Parser;

    #[cfg(windows)]
    #[test]
    fn no_argument_opens_the_launcher_and_play_still_starts_the_game() {
        assert!(super::opens_launcher(1), "a double click");
        assert!(!super::opens_launcher(2));
        let played = Cli::try_parse_from(["enginehook", "play"]).unwrap();
        assert!(matches!(played.command, super::Command::Play(_)));
    }

    /// The option the launcher adds, as `play` and `prewarm` read it; the help
    /// does not name it.
    #[cfg(windows)]
    #[test]
    fn the_launchers_channel_is_a_hidden_option() {
        use clap::CommandFactory;
        let option = crate::progress::wire::option(188, 204);
        let parsed = |args: &[&str]| Cli::try_parse_from([&["enginehook"][..], args].concat()).unwrap().command;
        let super::Command::Play(play) = parsed(&["play", &option]) else { panic!("not play") };
        assert_eq!(play.launcher.channel.as_deref(), Some("2:188:204"));
        let super::Command::Prewarm { launcher, .. } = parsed(&["prewarm", "game.exe", &option]) else { panic!("not prewarm") };
        assert_eq!(launcher.channel.as_deref(), Some("2:188:204"));
        let super::Command::Play(play) = parsed(&["play"]) else { panic!("not play") };
        assert_eq!(play.launcher.channel, None);
        let super::Command::Benchmark(benchmark) = parsed(&["benchmark", &option]) else { panic!("not benchmark") };
        assert_eq!(benchmark.launcher.channel.as_deref(), Some("2:188:204"));
        let alone = |args: &[&str]| match parsed(args) {
            super::Command::Prewarm { for_game, .. } => for_game,
            _ => panic!("not prewarm"),
        };
        assert!(alone(&["prewarm", "game.exe", "--for-game", &option]) && !alone(&["prewarm", "game.exe"]));
        for name in ["play", "prewarm", "benchmark"] {
            let help = Cli::command().find_subcommand_mut(name).unwrap().render_long_help().to_string();
            assert!(!help.contains("launcher-channel") && !help.contains("for-game"), "{help}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn shared_saves_are_play_only_and_separate_from_title_arguments() {
        let root = r"C:\VINT profile\7952987A\saves";
        for launch in ["--progress-json", "--vint-launcher"] {
            let args = ["vint-native", "play", "game.exe", launch, "--vint-saves", root, "--no-mods", "--", "-skipToIIS"];
            let super::Command::Play(play) = Cli::try_parse_from(args).unwrap().command else { panic!("not play") };
            assert_eq!(play.vint_saves.as_deref(), Some(std::path::Path::new(root)));
            assert_eq!(play.title_args, ["-skipToIIS"]);
        }
        for op in ["prewarm", "benchmark", "status"] {
            assert!(Cli::try_parse_from(["vint-native", op, "game.exe", "--vint-saves", root]).is_err());
        }
    }

    #[cfg(windows)]
    #[test]
    fn options_alone_are_plays() {
        let with = |a: &[&str]| -> Vec<String> {
            super::with_play(a.iter().map(Into::into).collect()).iter().map(|a| a.to_string_lossy().into_owned()).collect()
        };
        assert_eq!(with(&["enginehook", "--set", "ENGINEHOOK_X=1"]), ["enginehook", "play", "--set", "ENGINEHOOK_X=1"]);
        assert_eq!(with(&["enginehook", "play", "--set", "ENGINEHOOK_X=1"]), ["enginehook", "play", "--set", "ENGINEHOOK_X=1"]);
        assert_eq!(with(&["enginehook", "--help"]), ["enginehook", "--help"]);
        assert!(Cli::try_parse_from(with(&["enginehook", "play", "game.exe"])).is_ok());
        let parsed = |args: &[&str]| match Cli::try_parse_from(with(args)).unwrap().command {
            super::Command::Play(play) => play.title_args,
            _ => panic!("not play"),
        };
        assert_eq!(parsed(&["enginehook", "play", "game.exe", "--", "-skipToIIS"]), ["-skipToIIS"]);
        assert!(parsed(&["enginehook", "play"]).is_empty());
    }

    #[test]
    fn the_authors_check_is_an_option_and_a_command() {
        let with = |a: &[&str]| super::with_play(a.iter().map(Into::into).collect());
        for args in [["enginehook", "--check-mod", "my-mod"], ["enginehook", "check-mod", "my-mod"]] {
            let super::Command::CheckMod { path } = Cli::try_parse_from(with(&args)).unwrap().command else { panic!("not the check") };
            assert_eq!(path, Path::new("my-mod"));
        }
    }

    #[cfg(windows)]
    #[test]
    fn one_start_without_mods_is_an_option_of_play() {
        let with = |a: &[&str]| super::with_play(a.iter().map(Into::into).collect());
        let super::Command::Play(play) = Cli::try_parse_from(with(&["enginehook", "--no-mods"])).unwrap().command else { panic!("not play") };
        assert!(play.no_mods);
    }

    use std::path::Path;

    #[test]
    fn config_policy_reports_all_violations() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let paths = [root.join("cache"), root.join("data")];
        let mut lines = Vec::new();
        let error = super::report_policy_violations(&paths, |line| {
            lines.push(line.to_owned());
        })
        .unwrap_err();

        assert_eq!(lines.len(), 2);
        assert!(lines
            .iter()
            .all(|line| line.starts_with("POLICY VIOLATION: ")));
        assert!(error.to_string().contains('2'));
    }

    #[test]
    fn config_policy_accepts_outside_paths() {
        let outside = std::env::temp_dir().join("enginehook-config-policy-outside");
        let mut lines = Vec::new();
        super::report_policy_violations([&outside], |line| lines.push(line.to_owned())).unwrap();
        assert!(lines.is_empty());
    }
}
