//! The shader capture's host arguments. Exists
//! only in the `shader-capture` build.

use std::path::PathBuf;
use std::time::Duration;

use anyhow::{Context, Result};

#[derive(clap::Args, Clone, Debug)]
pub(crate) struct Options {
    /// The programs whose inputs are taken: a table with one program per
    /// line, named by its stage ids joined by `+`.
    #[arg(long, requires = "shader_capture_dir")]
    shader_capture: Option<PathBuf>,
    /// Where the captures go. Game data: outside the repository.
    #[arg(long)]
    shader_capture_dir: Option<PathBuf>,
    /// Seconds before the first capture.
    #[arg(long, default_value_t = 60)]
    shader_capture_after: u64,
    /// Captures per program.
    #[arg(long, default_value_t = 1)]
    shader_capture_count: u32,
    /// Calls of a program that pass before its first capture.
    #[arg(long, default_value_t = 0)]
    shader_capture_skip: u32,
}

impl Options {
    /// Turns the capture on, before the title makes its device.
    pub(crate) fn start(self) -> Result<()> {
        let Some(list) = self.shader_capture else { return Ok(()) };
        let dir = std::path::absolute(self.shader_capture_dir.context("--shader-capture-dir is missing")?)?;
        enginehook_host::ensure_outside_repo(&dir).map_err(|e| anyhow::anyhow!("{e}"))?;
        std::fs::create_dir_all(&dir)?;
        enginehook_d3d12::measure::capture::configure(enginehook_d3d12::measure::capture::Config {
            list,
            dir,
            after: Duration::from_secs(self.shader_capture_after),
            count: self.shader_capture_count,
            skip: self.shader_capture_skip,
        })
        .map_err(|e| anyhow::anyhow!(e))?;
        Ok(())
    }
}
