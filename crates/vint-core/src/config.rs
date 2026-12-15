//! File locations from the environment, with per-user cache and data defaults.

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, ensure};

use crate::policy::ensure_outside_repo;

#[derive(Debug, Default, Clone)]
pub struct Config {
    /// The user's dump of the title (`VINT_GAME_DIR`).
    pub game_dir: Option<PathBuf>,
    /// Root for derived data (`VINT_CACHE_DIR`). Keep it outside the repository.
    pub cache_dir: PathBuf,
    /// Persistent storage (`VINT_DATA_DIR`). Keep it outside the disposable cache.
    pub data_dir: PathBuf,
}

impl Config {
    /// Resolves the configured roots. Subdirectory creation checks the output policy.
    pub fn load() -> Result<Self> {
        Self::from_env(|key| std::env::var_os(key))
    }

    fn from_env(read: impl Fn(&str) -> Option<OsString>) -> Result<Self> {
        let env_path = |key: &str| read(key).filter(|v| !v.is_empty()).map(PathBuf::from);
        let default_dir = |name: &str| -> Result<PathBuf> {
            let base = env_path("LOCALAPPDATA")
                .or_else(|| env_path("XDG_CACHE_HOME"))
                .or_else(|| env_path("HOME").map(|home| home.join(".cache")))
                .context(
                    "cannot determine a user directory; set VINT_CACHE_DIR and VINT_DATA_DIR",
                )?;
            Ok(base.join("vint").join(name))
        };
        let cache_dir = env_path("VINT_CACHE_DIR").map_or_else(|| default_dir("cache"), Ok)?;
        let data_dir = env_path("VINT_DATA_DIR").map_or_else(|| default_dir("data"), Ok)?;
        Ok(Config {
            game_dir: env_path("VINT_GAME_DIR"),
            cache_dir,
            data_dir,
        })
    }

    /// Returns `<cache>/<sub>`, creating it, after checking that it is outside the source tree.
    pub fn cache_subdir(&self, sub: &str) -> Result<PathBuf> {
        subdir(&self.cache_dir, sub)
    }

    /// Returns `<data>/<sub>`, creating it, after checking that it is outside the source tree.
    pub fn data_subdir(&self, sub: &str) -> Result<PathBuf> {
        subdir(&self.data_dir, sub)
    }
}

fn subdir(root: &Path, sub: &str) -> Result<PathBuf> {
    // A rooted path replaces the base in Path::join, including a Windows
    // drive-relative prefix such as D:folder.
    ensure!(
        Path::new(sub)
            .components()
            .all(|c| matches!(c, Component::Normal(_) | Component::CurDir)),
        "expected a relative subdirectory of {}, got {sub:?}",
        root.display()
    );
    let dir = root.join(sub);
    ensure_outside_repo(&dir)?;
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_roots_work_without_a_home_and_empty_variables_do_not_select_the_cwd() {
        let config = Config::from_env(|key| match key {
            "VINT_CACHE_DIR" => Some("warm-cache".into()),
            "VINT_DATA_DIR" => Some("isolated-data".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(config.cache_dir, Path::new("warm-cache"));
        assert_eq!(config.data_dir, Path::new("isolated-data"));
        assert!(config.game_dir.is_none());

        let config = Config::from_env(|key| match key {
            "LOCALAPPDATA" | "VINT_DATA_DIR" => Some(OsString::new()),
            "XDG_CACHE_HOME" => Some("xdg".into()),
            "HOME" => Some("home".into()),
            _ => None,
        })
        .unwrap();
        assert_eq!(config.cache_dir, Path::new("xdg/vint/cache"));
        assert_eq!(config.data_dir, Path::new("xdg/vint/data"));
        assert!(Config::from_env(|_| Some(OsString::new())).is_err());
    }
}
