//! Where everything is: the one place that decides folders.
//!
//! | Folder | First that is set |
//! |---|---|
//! | data  | `ENGINEHOOK_HOME`, `[paths].data_dir`, `data` beside the program |
//! | cache | `ENGINEHOOK_CACHE_DIR`, `[paths].cache_dir`, `cache` in the data folder |
//! | game  | the command's argument, `ENGINEHOOK_GAME_DIR`, `[paths].game_dir`, `game` beside the program |
//!
//! "Beside the program" is `EngineHook-play` beside the source code for a
//! program in cargo's `target` ([`crate::policy::play_folder`]).
//!
//! `[paths]` is in `enginehook.toml` beside the program (`ENGINEHOOK_CONFIG`
//! names another file); a relative path there starts at the file's folder.
//! No folder of ours may be in the game folder ([`crate::data_folder::in_game`]).
//! `[shaders.savings]` turns passes of the shader translator on and off,
//! `[diagnostics]` what only a profiler or a test needs.
//! Names are in [`crate::layout`]; making and checking the data
//! folder is [`crate::data_folder`].

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::Deserialize;

use crate::layout;
use crate::policy::{ensure_outside_repo, is_within, play_folder};

/// What chose a folder.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub enum Chosen {
    /// Nothing was set: beside the program.
    #[default]
    Default,
    /// An environment variable.
    Env(&'static str),
    /// A key under `[paths]` of the settings file.
    File(&'static str),
}

impl fmt::Display for Chosen {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Chosen::Default => f.write_str("the default: beside the program, or for a program in cargo's target in EngineHook-play beside the source code"),
            Chosen::Env(name) => write!(f, "the environment variable {name}"),
            Chosen::File(key) => write!(f, "`{key}` in {}", layout::CONFIG),
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct Config {
    /// The game folder, when one was set ([`Config::game`] has the default).
    pub game_dir: Option<PathBuf>,
    pub game_from: Chosen,
    pub cache_dir: PathBuf,
    pub cache_from: Chosen,
    /// The data folder: everything the program writes.
    pub data_dir: PathBuf,
    pub data_from: Chosen,
    pub test_titles: Vec<PathBuf>,
    /// `[shaders.savings]`: passes of the shader translator that only make a
    /// program cheaper, each on or off. The translator knows their names.
    pub shader_savings: BTreeMap<String, bool>,
    /// `[diagnostics] gpu_events`: the passes of the GPU have names for a
    /// profiler.
    pub gpu_events: bool,
    /// `[diagnostics] gpu_validation`: the debug layer of a diagnostics build
    /// also checks what the shaders read and write.
    pub gpu_validation: bool,
    /// The settings file, when there is one.
    pub source: Option<PathBuf>,
    /// Where the settings file is, or would be.
    pub file: PathBuf,
    /// The program's folder, or what stands for it (`play_folder`).
    pub program_dir: PathBuf,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileConfig {
    #[serde(default)]
    paths: FilePaths,
    #[serde(default)]
    shaders: FileShaders,
    #[serde(default)]
    diagnostics: FileDiagnostics,
}

#[derive(Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileDiagnostics {
    #[serde(default)]
    gpu_events: bool,
    #[serde(default)]
    gpu_validation: bool,
}

#[derive(Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileShaders {
    #[serde(default)]
    savings: BTreeMap<String, bool>,
}

#[derive(Debug, Default, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
struct FilePaths {
    game_dir: Option<PathBuf>,
    cache_dir: Option<PathBuf>,
    data_dir: Option<PathBuf>,
    #[serde(default)]
    test_titles: Vec<PathBuf>,
}

impl FilePaths {
    /// Empty values are not set; relative ones start at `base`.
    fn based(self, base: &Path) -> Self {
        let at = |p: PathBuf| base.join(p);
        let one = |p: Option<PathBuf>| p.filter(|p| !p.as_os_str().is_empty()).map(at);
        FilePaths {
            game_dir: one(self.game_dir),
            cache_dir: one(self.cache_dir),
            data_dir: one(self.data_dir),
            test_titles: self.test_titles.into_iter().map(at).collect(),
        }
    }
}

impl Config {
    pub fn load() -> Result<Self> {
        let program = std::env::current_exe().context("this program's own path")?;
        let program = program.parent().context("this program's own folder")?;
        let config = Self::load_from(&play_folder(program), std::env::current_dir().ok().as_deref(), |k| std::env::var_os(k))?;
        crate::privacy::config(&config);
        Ok(config)
    }

    /// Where the settings file is, or would be: for a window that shows why
    /// [`Config::load`] refused it.
    pub fn file_path() -> Option<PathBuf> {
        let beside = || Some(play_folder(std::env::current_exe().ok()?.parent()?).join(layout::CONFIG));
        explicit_config_path(|k| std::env::var_os(k)).or_else(beside)
    }

    pub(crate) fn load_from(program: &Path, cwd: Option<&Path>, env: impl Fn(&str) -> Option<OsString>) -> Result<Self> {
        let explicit = explicit_config_path(&env);
        let path = explicit.clone().unwrap_or_else(|| program.join(layout::CONFIG));
        let (source, parsed) = match std::fs::symlink_metadata(&path) {
            Err(err) if err.kind() == ErrorKind::NotFound => {
                anyhow::ensure!(
                    explicit.is_none(),
                    "ENGINEHOOK_CONFIG points at {}, which does not exist",
                    path.display()
                );
                // Read from here by earlier versions: its folders would be
                // left out in silence, and a new cache made.
                if let Some(stray) = cwd.map(|cwd| cwd.join(layout::CONFIG)).filter(|stray| stray.is_file()) {
                    anyhow::bail!(
                        "{} is not read: the settings file is {}. Move it there, or name it with ENGINEHOOK_CONFIG",
                        stray.display(),
                        path.display()
                    );
                }
                (None, FileConfig::default())
            }
            result => {
                let metadata = result.with_context(|| format!("checking {}", path.display()))?;
                let metadata = if metadata.is_symlink() {
                    std::fs::metadata(&path)
                        .with_context(|| format!("resolving {}", path.display()))?
                } else {
                    metadata
                };
                anyhow::ensure!(
                    metadata.is_file(),
                    "{} is not a regular file",
                    path.display()
                );
                let text = std::fs::read_to_string(&path)
                    .with_context(|| format!("reading {}", path.display()))?;
                let parsed: FileConfig =
                    toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
                (Some(path.clone()), parsed)
            }
        };
        let absolute = std::path::absolute(&path).unwrap_or_else(|_| path.clone());
        let paths = parsed.paths.based(absolute.parent().unwrap_or(program));
        let config = Self::resolve(paths, source, path, program, env)?;
        Ok(Config {
            shader_savings: parsed.shaders.savings,
            gpu_events: parsed.diagnostics.gpu_events,
            gpu_validation: parsed.diagnostics.gpu_validation,
            ..config
        })
    }

    fn resolve(
        file: FilePaths,
        source: Option<PathBuf>,
        at: PathBuf,
        program: &Path,
        env: impl Fn(&str) -> Option<OsString>,
    ) -> Result<Self> {
        let env_path = |k: &str| env(k).filter(|v| !v.is_empty()).map(PathBuf::from);
        anyhow::ensure!(
            env_path("ENGINEHOOK_DATA_DIR").is_none(),
            "ENGINEHOOK_DATA_DIR is no longer read: ENGINEHOOK_HOME names the whole data folder"
        );
        let choose = |var: &'static str, key: &'static str, in_file: Option<PathBuf>| {
            env_path(var)
                .map(|p| (std::path::absolute(&p).unwrap_or(p), Chosen::Env(var)))
                .or_else(|| in_file.map(|p| (p, Chosen::File(key))))
        };
        let test_titles = match env("ENGINEHOOK_TEST_TITLES") {
            Some(v) if !v.is_empty() => std::env::split_paths(&v)
                .filter(|p| !p.as_os_str().is_empty())
                .collect(),
            _ => file.test_titles,
        };
        let (data_dir, data_from) = choose("ENGINEHOOK_HOME", "data_dir", file.data_dir)
            .unwrap_or_else(|| (program.join(layout::DATA), Chosen::Default));
        let (cache_dir, cache_from) = choose("ENGINEHOOK_CACHE_DIR", "cache_dir", file.cache_dir)
            .unwrap_or_else(|| (data_dir.join(layout::CACHE), Chosen::Default));
        let (game_dir, game_from) = choose("ENGINEHOOK_GAME_DIR", "game_dir", file.game_dir)
            .map_or((None, Chosen::Default), |(dir, from)| (Some(dir), from));
        if is_within(&data_dir, &cache_dir)? {
            anyhow::bail!(
                "data_dir ({}) must not be the cache_dir ({}) or inside it: the cache may be \
                 deleted at any time",
                data_dir.display(),
                cache_dir.display()
            );
        }
        Ok(Config {
            game_dir,
            game_from,
            cache_dir,
            cache_from,
            data_dir,
            data_from,
            test_titles,
            shader_savings: BTreeMap::new(),
            gpu_events: false,
            gpu_validation: false,
            source,
            file: at,
            program_dir: program.to_path_buf(),
        })
    }

    /// The game folder: the one that was set, else `game` beside the program.
    pub fn game(&self) -> PathBuf {
        self.game_dir.clone().unwrap_or_else(|| self.program_dir.join(layout::GAME))
    }

    /// The title's executable in the game folder, or what is expected there.
    pub fn game_exe(&self) -> Result<PathBuf> {
        let folder = self.game();
        let exe = folder.join(layout::GAME_EXE);
        anyhow::ensure!(
            exe.is_file(),
            "no {} in the game folder {} ({}). That folder must hold your own complete copy of the game, \
             with this file directly in it. Copy the game there, or name its folder with `game_dir` under [paths] in {}",
            layout::GAME_EXE,
            folder.display(),
            self.game_from,
            self.file.display()
        );
        Ok(exe)
    }

    /// Names `to` as `folder` in the settings file (`None`: the default
    /// again) and returns the configuration then in force ([`file`]).
    pub fn set_folder(&self, folder: file::Folder, to: Option<&Path>) -> Result<Self> {
        let next = file::set(self, folder, to, |k| std::env::var_os(k))?;
        crate::privacy::config(&next);
        Ok(next)
    }

    /// A folder in the cache, made: never in the game folder.
    pub fn cache_subdir(&self, sub: &str) -> Result<PathBuf> {
        crate::data_folder::outside_game(self, &self.game())?;
        subdir(&self.cache_dir, sub)
    }

    /// A folder in the data folder, made: never in the game folder.
    pub fn data_subdir(&self, sub: &str) -> Result<PathBuf> {
        crate::data_folder::outside_game(self, &self.game())?;
        subdir(&self.data_dir, sub)
    }

    /// The logs folder: also crash records and telemetry.
    pub fn logs(&self) -> Result<PathBuf> {
        self.data_subdir(layout::LOGS)
    }
}

fn explicit_config_path(env: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    env("ENGINEHOOK_CONFIG")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

fn subdir(root: &Path, sub: &str) -> Result<PathBuf> {
    checked_dir(root.join(sub))
}

fn checked_dir(dir: PathBuf) -> Result<PathBuf> {
    ensure_outside_repo(&dir)?;
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    Ok(dir)
}

/// `%LOCALAPPDATA%`: the driver's own cache is there. Nothing of ours is.
pub fn local_app_data() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty())?))
}

#[path = "config_file.rs"]
pub mod file;

#[cfg(test)]
#[path = "config_tests.rs"]
mod tests;
