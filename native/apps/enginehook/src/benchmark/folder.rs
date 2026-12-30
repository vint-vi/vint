//! The benchmark's folders in the player's data folder: `run`, the data folder
//! of a run, and `results`. The player's own files are only read.

use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use enginehook_host::layout;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Folders {
    /// The data folder of the run.
    pub run: PathBuf,
    pub results: PathBuf,
}

/// The player's choices, which a run is made with.
const COPIED: [&str; 3] = [enginehook_settings::file::FILE_NAME, layout::LAUNCHER_SETTINGS, layout::KEYS];

impl Folders {
    pub fn of(data: &Path) -> Folders {
        let own = data.join(layout::BENCHMARK);
        Folders { run: own.join(layout::BENCHMARK_RUN), results: own.join(layout::BENCHMARK_RESULTS) }
    }

    /// Where a run writes its logs.
    pub fn logs(&self) -> PathBuf {
        self.run.join(layout::LOGS)
    }

    /// Empties the run's folder but for its logs, so that every run is a new
    /// game, and copies the player's settings from `player`.
    pub fn make_ready(&self, player: &Path) -> Result<()> {
        std::fs::create_dir_all(&self.run).with_context(|| format!("creating {}", self.run.display()))?;
        // Emptied below: only a folder that is really here.
        let real = std::fs::symlink_metadata(&self.run).with_context(|| format!("checking {}", self.run.display()))?;
        anyhow::ensure!(real.is_dir() && !real.is_symlink(), "{} is a link to another folder: remove it", self.run.display());
        for entry in std::fs::read_dir(&self.run).with_context(|| format!("reading {}", self.run.display()))? {
            let entry = entry?;
            if entry.file_name() == layout::LOGS {
                continue;
            }
            let path = entry.path();
            let gone = if entry.file_type()?.is_dir() { std::fs::remove_dir_all(&path) } else { std::fs::remove_file(&path) };
            gone.with_context(|| format!("removing the last run's {}", path.display()))?;
        }
        for name in COPIED {
            match std::fs::copy(player.join(name), self.run.join(name)) {
                Ok(_) => {}
                // The game then decides it, as at a player's first start.
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(e).with_context(|| format!("copying {name} for the benchmark")),
            }
        }
        Ok(())
    }
}
