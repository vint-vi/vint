//! VINT, 2026-12-30. The desktop launcher's JSON-lines interface.
//!
//! Keep the converter, title and their console output in the ordinary child.
//! Its existing private pipes give us progress, cooperative stop and the
//! distinction between a completed preparation and an early exit with code 0.

use std::ffi::OsString;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use anyhow::{Context, Result, ensure};
use enginehook_host::{Config, data_folder, layout};

use crate::launcher::child::{Ended, Failure};
use crate::launcher::session::{Kind, Outcome, Session};
use crate::progress::{Snapshot, wire};
use crate::{Command, benchmark, play, precompile};

pub(crate) mod status;

pub(crate) fn requested(args: impl Iterator<Item = OsString>) -> bool {
    args.take_while(|s| s != "--").any(|s| s == "--progress-json")
}

/// The title may receive arbitrary arguments of its own after "--". Never
/// interpret any of those as instructions for the supervisor.
pub(crate) fn run(command: &Command) -> Option<Result<()>> {
    match command {
        Command::CheckGameFiles { exe, progress_json } => Some(check_game_files(exe, *progress_json)),
        Command::Status { exe, progress_json, preview } => Some(status::show(exe, *progress_json, *preview)),
        Command::Play(options) if options.launcher.progress_json => {
            Some(supervise(Kind::Play, options.exe.as_deref(), &options.title_args, options.vint_data_mods, options.vint_vise, options.vint_saves.as_deref()))
        }
        Command::Benchmark(options) if options.launcher.progress_json => {
            Some(supervise(Kind::Benchmark, options.exe.as_deref(), &[], false, None, None))
        }
        Command::Prewarm { launcher, exe, limit, dry_run, for_game, fresh_driver_cache, pipelines_only } if launcher.progress_json => {
            if limit.is_some() || *dry_run || *for_game {
                return Some(Err(anyhow::anyhow!("--progress-json requires an unlimited preparation")));
            }
            let kind = if *pipelines_only { Kind::Pipelines } else if *fresh_driver_cache { Kind::Clean } else { Kind::Prepare };
            Some(supervise(kind, Some(exe), &[], false, None, None))
        }
        _ => None,
    }
}

struct Inputs {
    config: Config,
    exe: PathBuf,
    title: precompile::Title,
}

impl Inputs {
    fn checked(given: Option<&Path>) -> Result<Self> {
        let config = Config::load()?;
        let exe = match given {
            Some(path) => std::path::absolute(path)?,
            None => config.game_exe()?,
        };
        let folder = exe.parent().context("Choose the game executable")?;
        enginehook_host::privacy::game(folder);
        data_folder::check_place_for(&config, Some(&exe))?;
        enginehook_host::ensure_outside_repo(&config.cache_dir)?;
        let title = precompile::Title::of(&exe).context("Cannot read the game executable")?;
        let build = enginehook_game::identify(&title.image_hash)
            .context("VINT doesn't support this version of the game")?;
        let missing = crate::run::missing_archives(folder, build.archives);
        ensure!(missing.is_empty(), "Game archive missing: {}", missing[0].0);
        if let Some(path) = crate::run::damaged_archives(folder).first() {
            anyhow::bail!("Damaged game archive: {}", path.display());
        }
        let package = enginehook_game::check_package(build, folder);
        if let Some(file) = package.missing.first() {
            anyhow::bail!("Game file missing: {}", file.path);
        }
        if let Some((file, _)) = package.other_size.first() {
            anyhow::bail!("Game file has an unexpected size: {}", file.path);
        }
        play::check_build()?;
        Ok(Self { config, exe, title })
    }
}

// VINT, 2026-12-31. This action never opens the data folder, creates a
// store, compiles a pipeline or starts the game. Keep stdout bounded for
// the launcher, even on a warm file cache.
fn check_game_files(exe: &Path, json: bool) -> Result<()> {
    use enginehook_adapter::dstorage::piece_store::{convert, direct};
    let inputs = Inputs::checked(Some(exe))?;
    let image = std::fs::read(&inputs.exe)?;
    ensure!(blake3::hash(&image).to_hex().as_str() == inputs.title.image_hash, "Game changed during check");
    let stop = Arc::new(AtomicBool::new(false));
    if json {
        let signal = stop.clone();
        std::thread::Builder::new().name("vint-check-stop".into()).spawn(move || {
            wait_for_stop(io::stdin());
            signal.store(true, Ordering::Release);
        })?;
    }
    let last = std::sync::Mutex::new(std::time::Instant::now());
    let source = std::sync::Mutex::new(String::new());
    let progress = |file: &str, index: usize, count: usize, done: u64, total: u64| {
        if done == 0 { *source.lock().unwrap() = file.to_owned(); }
        if !json { return; }
        let mut at = last.lock().unwrap();
        if done != 0 && done != total && at.elapsed().as_millis() < 150 { return; }
        *at = std::time::Instant::now();
        let event = Event {
            done, total, stage_index: 1, stage_count: 1, group_index: index + 1, group_count: count,
            ..Event::new("progress", "check", file)
        };
        if event.send().is_err() { stop.store(true, Ordering::Release); }
    };
    let checked = direct::verify::check(inputs.exe.parent().expect("checked"), &image, &inputs.title.image_hash, &stop, &progress);
    let report = match checked {
        Ok(report) => report,
        Err(convert::CANCELLED) => return Ok(Event::new("stopped", "check", "Game file check stopped.").send()?),
        Err(r) => anyhow::bail!("Game file check failed in {} ({})", source.lock().unwrap(), r.name()),
    };
    let message = format!("Checked {} streamed ranges in {} game archives.", report.requests, report.files);
    if json { Event::new("verified", "check", &message).send()?; } else { println!("{message}"); }
    Ok(())
}

fn supervise(kind: Kind, given: Option<&Path>, title_args: &[String], data_mods: bool, vise: Option<crate::vise::Mode>, saves: Option<&Path>) -> Result<()> {
    let inputs = Inputs::checked(given)?;
    let data = &inputs.config.data_dir;
    let direct = matches!(kind, Kind::Prepare | Kind::Clean)
        && enginehook_settings::file::load(&data.join(enginehook_settings::file::FILE_NAME))
            .map_err(|e| anyhow::anyhow!("Invalid renderer settings: {e}"))?.storage_mode
            == enginehook_settings::model::StorageMode::Direct;
    let logs = if kind == Kind::Benchmark { benchmark::Folders::of(data).logs() } else { data.join(layout::LOGS) };
    let mut command = std::process::Command::new(std::env::current_exe()?);
    match kind {
        Kind::Play => {
            command.arg("play").arg(&inputs.exe).arg("--vint-launcher");
            if let Some(root) = saves {
                command.arg("--vint-saves").arg(root);
            }
            if let Some(mode) = vise {
                crate::vise::validate(data, mode)?;
                command.arg("--vint-vise").arg(mode.key());
            } else if data_mods {
                command.arg("--vint-data-mods");
            } else {
                command.arg("--no-mods");
            }
        }
        Kind::Benchmark => {
            command.arg("benchmark").arg(&inputs.exe).arg("--vint-launcher");
        }
        Kind::Prepare | Kind::Pipelines | Kind::Clean => {
            command.arg("prewarm").arg(&inputs.exe);
            if kind == Kind::Pipelines {
                command.arg("--pipelines-only");
            } else if kind == Kind::Clean {
                command.arg("--fresh-driver-cache");
            }
        }
    }
    let title_args: Vec<&str> = title_args.iter().map(String::as_str).collect();
    let owner = std::thread::current();
    let stop = Arc::new(AtomicBool::new(false));
    let (signal, wake) = (stop.clone(), owner.clone());
    std::thread::Builder::new().name("vint-stop".into()).spawn(move || {
        // EOF includes a closed launcher. Unknown input is a broken protocol.
        wait_for_stop(io::stdin());
        signal.store(true, Ordering::Release);
        wake.unpark();
    })?;
    let session = Session::start(&mut command, &title_args, kind, logs, move || owner.unpark())?;
    let mut previous = None;
    let mut output_lost = false;
    loop {
        if (stop.load(Ordering::Acquire) || output_lost) && !session.stopping() {
            session.stop();
        }
        if let Some(at) = session.at()
            && previous.as_ref() != Some(&at)
        {
            let event = if kind == Kind::Benchmark && at.stage == crate::progress::FLIGHT && previous.as_ref().is_none_or(|p: &Snapshot| p.stage != at.stage) {
                Event { pid: session.pid(), ..Event::new("started", "flight", &at.name) }
            } else {
                Event::progress(&at, session.pid(), kind, direct)
            };
            if !output_lost && at.stage != crate::progress::REPORT && event.send().is_err() {
                output_lost = true;
                session.stop();
            }
            previous = Some(at);
        }
        match session.take_outcome() {
            None => std::thread::park(),
            Some(Outcome::Stopped) => {
                let message = if kind == Kind::Benchmark { "Benchmark stopped." } else { "Preparation stopped. Completed work was kept." };
                Event::new("stopped", "stopped", message).send()?;
                return Ok(());
            }
            Some(Outcome::Failed(failure)) => return Err(failure.into()),
            Some(Outcome::Prepared) => {
                // An exit code and a completed walk alone say nothing about
                // the other stores. Recheck after the child released its lock.
                let status = status::inspect(&inputs)?;
                ensure!(status.ready, "Preparation is incomplete: {}", status.message);
                return status.event("ready").send().map_err(Into::into);
            }
            Some(Outcome::Playing(game)) if kind == Kind::Benchmark => {
                // The desktop benchmark sends Done only after the report.
                // Read the session again in case the last two messages arrived
                // together, then wait for a clean process exit.
                if let Ended::Failed(failure) = game.wait() {
                    return Err(failure.into());
                }
                let at = session.at().context("The benchmark ended without a report")?;
                Event::result(&at)?.send()?;
                return Ok(());
            }
            Some(Outcome::Playing(game)) => {
                let sent = Event { pid: game.pid(), ..Event::new("started", "game", "Game started") }.send();
                match game.wait() {
                    Ended::Failed(failure) => return Err(failure.into()),
                    Ended::Normal => return sent.map_err(Into::into),
                }
            }
        }
    }
}

fn wait_for_stop(input: impl io::Read) {
    let mut lines = wire::Lines::of(input);
    while let Ok(Some(line)) = lines.next() {
        if !line.trim().is_empty() {
            // The only valid command is stop. Refuse an unknown command by
            // closing the session, as the private launcher channel does.
            if line.trim() != "stop" {
                eprintln!("Unknown launcher command. Stopping preparation.");
            }
            return;
        }
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.title())?;
        if let Some(line) = &self.line {
            write!(f, ". {line}")?;
        }
        Ok(())
    }
}

impl std::error::Error for Failure {}

pub(crate) fn report_error(error: &anyhow::Error) {
    let failure = error.downcast_ref::<Failure>();
    let log = failure.and_then(|f| f.log.as_deref()).and_then(Path::file_name).and_then(|s| s.to_str()).unwrap_or("");
    let _ = Event { log, ..Event::new("error", "error", &format!("{error:#}")) }.send();
}

#[derive(Default)]
struct Event<'a> {
    kind: &'a str,
    stage: &'a str,
    done: u64,
    total: u64,
    stage_index: usize,
    stage_count: usize,
    group_index: usize,
    group_count: usize,
    message: &'a str,
    ready: bool,
    remaining_bytes: u64,
    stored_bytes: u64,
    pid: u32,
    log: &'a str,
}

impl<'a> Event<'a> {
    fn new(kind: &'a str, stage: &'a str, message: &'a str) -> Self {
        Self { kind, stage, message, ..Self::default() }
    }

    fn result(at: &'a Snapshot) -> Result<Self> {
        ensure!(at.stage == crate::progress::REPORT && !at.name.is_empty() &&
            Path::new(&at.name).file_name() == Some(at.name.as_ref()), "The benchmark ended without a report");
        Ok(Self { log: &at.name, ..Self::new("result", "report", "Benchmark finished") })
    }

    fn progress(at: &'a Snapshot, pid: u32, kind: Kind, direct: bool) -> Self {
        if kind == Kind::Benchmark && at.stage == crate::progress::FLIGHT {
            return Self { pid, done: at.done, total: at.total, ..Self::new("progress", at.stage.id, &at.name) };
        }
        let (stage_index, stage_count) = if kind == Kind::Pipelines {
            // The child retains boot's original step numbers for its own view.
            (if at.stage.id == crate::progress::PIPELINES.id { 2 } else { 1 }, 2)
        } else if direct {
            let slot = match at.stage.id {
                "shaders" => 2,
                "pipelines" => 3,
                _ => 1,
            };
            (slot, 3)
        } else {
            let steps = crate::progress::STEPS.len();
            (at.step.saturating_add(1).min(steps), steps)
        };
        Self {
            done: at.done, total: at.total, pid,
            // The native view indexes stages and work groups from zero.
            // Compaction belongs to the same stage as its source store.
            stage_index, stage_count,
            group_index: at.index.saturating_add(1).min(at.count),
            group_count: at.count,
            ..Self::new("progress", at.stage.id, if at.name.is_empty() { at.stage.name } else { &at.name })
        }
    }

    fn line(&self) -> String {
        // Scrub variable text before encoding. Filtering a serialized event
        // can remove its closing quotes or change a fixed protocol token.
        use enginehook_contract::privacy::scrub;
        format!(
            concat!(
                "{{\"type\":{},\"stage\":{},\"done\":{},\"total\":{},\"message\":{},",
                "\"stage_index\":{},\"stage_count\":{},\"group_index\":{},\"group_count\":{},",
                "\"ready\":{},\"remaining_bytes\":{},\"stored_bytes\":{},\"pid\":{},\"log\":{}}}\n"
            ),
            quote(self.kind), quote(self.stage), self.done, self.total, quote(&scrub(self.message)),
            self.stage_index, self.stage_count, self.group_index, self.group_count,
            self.ready, self.remaining_bytes, self.stored_bytes, self.pid, quote(&scrub(self.log)),
        )
    }

    fn send(&self) -> io::Result<()> {
        let mut out = io::stdout().lock();
        out.write_all(self.line().as_bytes())?;
        out.flush()
    }
}

// Only strings need encoding. Keep stdout valid JSON when a path, a refusal
// or a translated name contains quotes, backslashes or a line break.
fn quote(text: &str) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\0'..='\u{1f}' => write!(out, "\\u{:04x}", ch as u32).expect("writing to a string"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests;
