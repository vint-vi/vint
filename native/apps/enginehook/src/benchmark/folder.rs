//! The benchmark's folders in the player's data folder: `run`, the data folder
//! of a run, and `results`. The player's own files are only read.

use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, ensure};
use enginehook_host::{Config, data_folder, layout, policy::is_within};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Folders {
    /// The data folder of the run.
    pub run: PathBuf,
    pub results: PathBuf,
}

/// The player's choices, which a run is made with.
const COPIED: [&str; 3] = [enginehook_settings::file::FILE_NAME, layout::LAUNCHER_SETTINGS, layout::KEYS];

fn pin(path: &Path) -> Result<File> {
    match fs::create_dir(path) {
        Ok(()) => {}
        Err(e) if e.kind() == ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e).with_context(|| format!("creating {}", path.display())),
    }
    // Atomic state writes rename a temporary file in its parent directory.
    // Windows requires write sharing for that rename. Keep delete sharing
    // off so the pinned directory itself cannot move during a flight.
    data_folder::pin_directory(path, true)
}

impl Folders {
    pub fn of(data: &Path) -> Folders {
        let own = data.join(layout::BENCHMARK);
        Folders { run: own.join(layout::BENCHMARK_RUN), results: own.join(layout::BENCHMARK_RESULTS) }
    }

    /// Where a run writes its logs.
    pub fn logs(&self) -> PathBuf {
        self.run.join(layout::LOGS)
    }

    /// The player's data folder passed its own checks. Check the disposable
    /// subfolder separately, in both directions, before removing anything.
    pub fn checked_config(&self, player: &Config, title: Option<&Path>) -> Result<Config> {
        let own = Config { data_dir: self.run.clone(), ..player.clone() };
        data_folder::check_place_for(&own, title)?;
        ensure!(!is_within(&self.run, &player.cache_dir)?, "benchmark run is inside the cache");
        // A title override can point to a local copy while the configured
        // game drive is disconnected. Protect both when both are present.
        let game = player.game();
        let configured = (title.is_none() || game.try_exists()?).then_some(game.as_path());
        let inputs = [player.cache_dir.as_path(), &player.file, &player.program_dir];
        for input in inputs.into_iter().chain(configured).chain(title) {
            ensure!(!is_within(input, &self.run)?, "benchmark cleanup would remove {}", input.display());
        }
        Ok(own)
    }

    /// Empties the run's folder but for its logs, so that every run is a new
    /// game, and copies the player's settings from `player`. Keep the returned
    /// handles through the last log and report writes.
    pub fn make_ready(&self, player: &Path) -> Result<[File; 4]> {
        // A junction at benchmark/ can redirect cleanup even if run/ itself is
        // plain. Pin each parent before creating or opening the next component.
        let held = [
            pin(&player.join(layout::BENCHMARK))?,
            pin(&self.run)?,
            pin(&self.logs())?,
            pin(&self.results)?,
        ];
        for entry in fs::read_dir(&self.run).with_context(|| format!("reading {}", self.run.display()))? {
            let entry = entry?;
            if entry.file_name().eq_ignore_ascii_case(layout::LOGS) {
                continue;
            }
            let path = entry.path();
            let gone = if entry.file_type()?.is_dir() { fs::remove_dir_all(&path) } else { fs::remove_file(&path) };
            gone.with_context(|| format!("removing the last run's {}", path.display()))?;
        }
        for name in COPIED {
            match fs::copy(player.join(name), self.run.join(name)) {
                Ok(_) => {}
                // The game then decides it, as at a player's first start.
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(e).with_context(|| format!("copying {name} for the benchmark")),
            }
        }
        Ok(held)
    }
}
