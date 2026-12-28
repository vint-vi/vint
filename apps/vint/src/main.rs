//! `vint`: the command-line front end.
//!
//! Keep derived files, saved data and diagnostic output outside the repository.

mod advisor;
mod agility;
mod census;
mod copyback;
mod heap_events;
mod hooks;
mod inspect;
mod mips;
mod mods;
#[cfg(windows)]
mod nvprofile;
mod pieces;
#[cfg(test)]
mod release_version;
mod run;
mod shader;
mod subrender;
mod translate;
mod rain;
mod weather;
mod ziplogs;

use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};

use anyhow::Result;
use clap::{Args, Parser, Subcommand, ValueEnum};

/// The process's allocator: mimalloc, whose per-thread heaps keep the
/// translation workers and the title's threads from queueing on the system
/// heap's locks. It replaces no `malloc`: only what goes through Rust's
/// global allocator comes from mimalloc, while the title's CRT `malloc`,
/// `XMemVirtualAlloc`, the graphics runtime and the driver keep the system's
/// heaps and `VirtualAlloc`, and no block is freed by an allocator other than
/// its own.
#[cfg(not(feature = "diagnostics"))]
#[global_allocator]
static HEAP: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// In diagnostics builds every block of ours is counted on its way to
/// mimalloc (`vint_gpu` `copystat`'s memory lines).
#[cfg(feature = "diagnostics")]
#[global_allocator]
static HEAP: vint_gpu::Counting<mimalloc::MiMalloc> = vint_gpu::Counting(mimalloc::MiMalloc);

#[derive(Parser)]
#[command(
    name = "vint",
    version,
    long_version = concat!(env!("CARGO_PKG_VERSION"), " (", env!("VINT_CPU_BUILD"), ")"),
    about = "Run an Xbox Series title natively on Windows"
)]
struct Cli {
    /// Display language (e.g. en, de, fr, pl, tr, zh-CN, zh-TW, auto).
    #[arg(long, global = true, value_name = "TAG")]
    lang: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Summarise one PE image: headers, sections, imports, TLS, build id.
    Inspect {
        file: PathBuf,
        /// List every imported function.
        #[arg(long)]
        imports: bool,
        /// List every exported function.
        #[arg(long)]
        exports: bool,
    },
    /// Aggregate the imports of every PE image under the given paths and
    /// show which ones our runtime covers. Defaults to the game directory
    /// (`VINT_GAME_DIR`).
    Census {
        paths: Vec<PathBuf>,
        /// Do not count host pass-through as covered.
        #[arg(long)]
        strict: bool,
        /// List every missing `dll!function`, most used first.
        #[arg(long)]
        missing: bool,
    },
    /// List the `dll!export` pairs an import library describes.
    LibExports {
        lib: PathBuf,
        /// List every export, not just per-DLL counts.
        #[arg(long)]
        list: bool,
    },
    /// Find shader containers in files or directories (also inside engine
    /// archives, if uncompressed) and report their layout.
    ShaderInfo {
        paths: Vec<PathBuf>,
        /// Print one line per container found.
        #[arg(long)]
        verbose: bool,
        /// Also list the decoded native instructions (implies --verbose).
        #[arg(long)]
        disasm: bool,
    },
    /// Run every shader found (containers, SGD5 files) through the
    /// translator and report what it cannot handle yet.
    Translate {
        paths: Vec<PathBuf>,
        /// Check emitted DXIL with dxil.dll's validator (`VINT_DXIL`,
        /// else the newest Windows SDK's).
        #[arg(long)]
        validate: bool,
        /// Also create a host D3D12 pipeline for each emitted shader.
        #[arg(long)]
        pipelines: bool,
        /// Print one line per program and outcome.
        #[arg(long)]
        list: bool,
        /// Worker threads (default: every logical core).
        #[arg(long)]
        jobs: Option<NonZeroUsize>,
    },
    /// Prepare, map and bind a title executable; with --execute, run it.
    Run(RunArgs),
    /// Show the paths the environment gives (`VINT_GAME_DIR`,
    /// `VINT_CACHE_DIR`, `VINT_DATA_DIR`) and check them.
    Config,
    /// Bundle logs and settings into a ZIP with Windows profile paths redacted.
    /// Review the archive before sharing it.
    ZipLogs,
    /// Compile every shader pipeline earlier runs met, without the game (the launcher's Compile Shaders), on every
    /// core; they are kept on disk for the game's next start.
    Precompile,
    /// Inspect or set NVIDIA's shader heap (driver setting `0x001ABC0F`) to
    /// 1024 or 2048 MiB to prevent `0x887A0005` Device Lost crashes.
    #[cfg(windows)]
    NvProfile {
        /// Set the shader heap to 1024 or 2048 MiB (requires Administrator).
        #[arg(long, value_name = "MB")]
        mb: Option<u32>,
        /// Remove the "Vint (shader heap)" profile (requires Administrator).
        #[arg(long, conflicts_with = "mb")]
        remove: bool,
        /// Extra executable names to include alongside `vint.exe`.
        #[arg(long = "exe", value_name = "EXE")]
        exes: Vec<String>,
    },
}

#[derive(Args)]
struct RunArgs {
    exe: PathBuf,
    /// What unimplemented imports do when called.
    #[arg(long, value_enum, default_value_t = Unimplemented::Trap)]
    unimplemented: Unimplemented,
    /// Disable host pass-through (everything must be implemented by us).
    #[arg(long)]
    strict: bool,
    /// Actually start the title. Without it, stop after binding.
    #[arg(long)]
    execute: bool,
    /// Console profile. PS5 Pro uses Series X hardware with LMB graphics defaults.
    #[arg(long, value_enum, default_value_t = Console::SeriesX)]
    console: Console,
    /// The title's budget for streamed memory (texture levels and
    /// geometry) in MB, in place of the one it sets for the console it
    /// sees: for a card with less memory than that console. Lower
    /// only; the title drops levels to fit.
    #[arg(long, value_name = "MB", value_parser = clap::value_parser!(u64).range(..=(u64::MAX >> 20)))]
    stream_budget: Option<u64>,
    /// The budget of the card's memory the layer goes by, in MB, in
    /// place of the system's where it is lower: for a card other
    /// programs share, or to run as a smaller card.
    #[arg(long, value_name = "MB", value_parser = clap::value_parser!(u64).range(..=(u64::MAX >> 20)))]
    card_budget: Option<u64>,
    /// Arguments for the title, after `--` (it reads the whole command
    /// line; a title that relaunches itself passes some).
    #[arg(last = true)]
    title_args: Vec<String>,
}

#[derive(Clone, Copy, ValueEnum)]
enum Unimplemented {
    Trap,
    Zero,
}

#[derive(Clone, Copy, ValueEnum)]
enum Console {
    SeriesX,
    SeriesS,
    Ps5Pro,
}

fn main() -> Result<()> {
    // Only the instrumented image used by the builder accepts this command.
    // Do not initialise the player, input, logging or any title files.
    #[cfg(vint_pgo_train)]
    if std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--pgo-exercise")
    {
        vint_gpu::pgo::exercise();
        return Ok(());
    }
    vint_core::logging::init();
    // Before any library or thread of ours takes the low 4 GiB: the title's
    // 32-bit memory needs nearly all of it (`vint_hle::reserve_low_bank`).
    vint_hle::reserve_low_bank();
    vint_tracy::thread_name("vint-main");
    vint_tracy::wait_for_profiler();
    let cli = Cli::parse();
    vint_core::i18n::initialize(cli.lang.as_deref());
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
        Command::ShaderInfo {
            paths,
            verbose,
            disasm,
        } => shader::run(paths, verbose || disasm, disasm),
        Command::Translate {
            paths,
            validate,
            pipelines,
            list,
            jobs,
        } => {
            // `VINT_VIEW_LIMIT=<null slot>`: translate as on a host whose view heap is capped
            // there, with the end of the title's slots that follows from it.
            if let Some(n) = view_limit_from_env(std::env::var("VINT_VIEW_LIMIT").ok().as_deref()) {
                vint_hle::translate_as_host(n);
            }
            translate::run(paths, validate, pipelines, list, jobs)
        }
        Command::Run(args) => {
            // For the overlay's profile row (`vint_gpu::overlay::perf`).
            // SAFETY: at the start, before any other thread reads the environment.
            unsafe {
                std::env::set_var(
                    "VINT_CONSOLE_SHOWN",
                    match args.console {
                        Console::SeriesX => "SERIES X",
                        Console::SeriesS => "SERIES S",
                        Console::Ps5Pro => "PS5 PRO (SERIES X)",
                    },
                )
            };
            if args.execute {
                advisor::check();
                mods::load_mfg();
                mods::load_mods();
            }
            run::run(&args)
        }
        Command::Config => show_config(),
        Command::ZipLogs => ziplogs::run(),
        Command::Precompile => {
            let cfg = vint_core::Config::load()?;
            open_shaders(&cfg)?;
            let n = vint_hle::modules::d3d12x::precompile().map_err(anyhow::Error::msg)?;
            if n == 0 {
                println!(
                    "No pipeline jobs were scheduled. Play once to record pipelines for this cache."
                );
                std::process::exit(3);
            }
            println!("Pipeline preparation finished with {n} jobs scheduled.");
            Ok(())
        }
        #[cfg(windows)]
        Command::NvProfile { mb, remove, exes } => {
            let own = std::env::current_exe()
                .ok()
                .and_then(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()));
            let names = nvprofile::exe_names(own.as_deref(), &exes);
            if remove {
                nvprofile::remove()
            } else if let Some(mb) = mb {
                nvprofile::install(mb, &names)
            } else {
                nvprofile::status(&names)
            }
        }
    }
}

/// Play and Precompile must use the same cache and shader replacements.
fn open_shaders(cfg: &vint_core::Config) -> Result<()> {
    vint_hle::modules::d3d12x::use_shader_cache(cfg.cache_subdir("shaders")?);
    vint_hle::modules::d3d12x::shader_replace::open().map_err(anyhow::Error::msg)
}

fn show_config() -> Result<()> {
    let cfg = vint_core::Config::load()?;
    let game = match &cfg.game_dir {
        Some(p) if p.exists() => format!("{}", p.display()),
        Some(p) => format!("{}  (does not exist)", p.display()),
        None => "(not set)".to_owned(),
    };
    let tag = vint_core::i18n::language();
    let lang_name = vint_core::i18n::language_name(tag).unwrap_or(tag);
    println!("language    : {tag} ({lang_name})");
    println!("game_dir    : {game}");
    println!("cache_dir   : {}", cfg.cache_dir.display());
    println!("data_dir    : {}", cfg.data_dir.display());
    let mut valid = true;
    for p in cfg.game_dir.iter().chain([&cfg.cache_dir, &cfg.data_dir]) {
        if let Err(e) = vint_core::ensure_outside_repo(p) {
            println!("POLICY VIOLATION: {e}");
            valid = false;
        }
    }
    anyhow::ensure!(
        valid,
        "one or more configured paths violate the output policy"
    );
    Ok(())
}

/// Paths given on the command line, or the game directory (`VINT_GAME_DIR`).
pub(crate) fn default_paths(paths: Vec<PathBuf>) -> Result<Vec<PathBuf>> {
    if !paths.is_empty() {
        return Ok(paths);
    }
    let game = vint_core::Config::load()?.game_dir;
    anyhow::ensure!(
        game.is_some(),
        "no paths given and VINT_GAME_DIR is not set"
    );
    Ok(game.into_iter().collect())
}

/// An inaccessible root is a command error. Report unreadable descendants
/// and keep scanning the rest of a directory.
fn files(root: &Path) -> impl Iterator<Item = Result<walkdir::DirEntry>> {
    walkdir::WalkDir::new(root)
        .into_iter()
        .filter_map(|entry| match entry {
            Ok(file) => file.file_type().is_file().then_some(Ok(file)),
            Err(e) if e.depth() == 0 => Some(Err(e.into())),
            Err(e) => {
                eprintln!("skipping {e}");
                None
            }
        })
}

/// Parses the diagnostic null-slot override. Trim shell-added whitespace, as other VINT switches do.
fn view_limit_from_env(value: Option<&str>) -> Option<u32> {
    value.and_then(|value| value.trim().parse().ok())
}

#[cfg(test)]
mod tests {
    use super::{Cli, Command, Parser, view_limit_from_env};

    #[test]
    fn a_missing_scan_root_is_an_error() {
        let missing = super::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml/missing");
        assert!(super::files(&missing).next().unwrap().is_err());
    }

    #[test]
    fn translation_requires_at_least_one_worker() {
        assert!(Cli::try_parse_from(["vint", "translate", "--jobs", "0"]).is_err());
        let cli = Cli::try_parse_from([
            "vint",
            "translate",
            "--jobs",
            "1",
            "--validate",
            "--pipelines",
        ])
        .unwrap();
        assert!(
            matches!(cli.command, Command::Translate { jobs: Some(n), validate: true, pipelines: true, .. } if n.get() == 1)
        );
    }

    #[test]
    fn run_options_keep_title_arguments_separate() {
        let cli = Cli::try_parse_from([
            "vint",
            "run",
            "image.exe",
            "--strict",
            "--card-budget",
            "4096",
            "--",
            "--execute",
            "-a",
        ])
        .unwrap();
        let Command::Run(args) = cli.command else {
            panic!("expected run")
        };
        assert!(args.strict);
        assert!(!args.execute);
        assert_eq!(args.card_budget, Some(4096));
        assert_eq!(args.title_args, ["--execute", "-a"]);
    }

    #[test]
    fn budget_in_mebibytes_must_fit_in_bytes() {
        for flag in ["--stream-budget", "--card-budget"] {
            let parse =
                |n: u64| Cli::try_parse_from(["vint", "run", "image.exe", flag, &n.to_string()]);
            assert!(parse(u64::MAX >> 20).is_ok());
            assert!(parse((u64::MAX >> 20) + 1).is_err());
        }
    }

    #[cfg(windows)]
    #[test]
    fn driver_install_and_removal_are_mutually_exclusive() {
        assert!(Cli::try_parse_from(["vint", "nv-profile", "--mb", "1024", "--remove"]).is_err());
    }

    #[test]
    fn view_limit_accepts_shell_whitespace() {
        assert_eq!(view_limit_from_env(Some(" 1024 ")), Some(1024));
        assert_eq!(view_limit_from_env(Some("1024 ")), Some(1024));
        assert_eq!(view_limit_from_env(Some("\t1024\n")), Some(1024));
    }

    #[test]
    fn view_limit_ignores_missing_or_invalid_values() {
        for value in [None, Some(""), Some("   "), Some("abc"), Some("4294967296")] {
            assert_eq!(view_limit_from_env(value), None, "{value:?}");
        }
    }
}
