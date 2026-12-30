//! Opens the data folder ([`crate::layout`]) before anything is written:
//! refuses a place that must not hold it, makes it when it is not there and
//! checks that it can be written. Nothing in it is moved or rearranged.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::config::{Chosen, file::Folder};
use crate::{Config, layout, policy};

/// The name of the refusal of a folder of ours inside the game folder.
pub const IN_GAME: &str = "data-folder-in-game-folder";

/// Opens this program's data folder.
pub fn open() -> Result<Config> {
    open_for(None)
}

/// [`open`] for a command that may name the title: its executable, or the
/// folder it is in.
pub fn open_for(title: Option<&Path>) -> Result<Config> {
    open_with(Config::load()?, title)
}

fn open_with(config: Config, title: Option<&Path>) -> Result<Config> {
    check_place_for(&config, title)?;
    make_writable(&config)?;
    Ok(config)
}

/// A folder of ours that would be in the game folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InGame {
    pub folder: Folder,
    /// The settings file can name another one: no environment variable chose
    /// it, and the file itself is not in the game folder.
    pub can_choose: bool,
    /// What is wrong and how to go on, for the player.
    pub text: String,
}

/// The first folder of ours that is in the game folder `game`, or in any other
/// folder with the game in it. Only reads.
pub fn in_game(config: &Config, game: &Path) -> Result<Option<InGame>> {
    for (folder, what, ours) in [
        (Folder::Data, "data", [layout::SAVES, layout::CACHE, layout::LOGS]),
        (Folder::Cache, "cache", [layout::CONVERTED, layout::IMAGES, layout::TEMP]),
    ] {
        let dir = config.folder(folder);
        if !policy::in_game_folder(&dir, game)? {
            continue;
        }
        let from = config.chosen(folder);
        let settings_in_game = policy::in_game_folder(&config.file, game)?;
        let by = if *from == Chosen::Default { String::new() } else { format!(" ({from})") };
        let mut text = format!("the {what} folder is in the game folder, where EngineHook writes nothing: {}{by}. ", dir.display());
        match from {
            Chosen::Env(name) => text += &format!("Name another folder in {name}, or remove that variable."),
            _ if settings_in_game => {
                text += "Move EngineHook (enginehook.exe and all that came with it, and enginehook.toml) out of the game folder, to a folder of its own.";
            }
            _ => text += &format!("Choose another one in the launcher, or with `{}` under [paths] in {}.", folder.key(), layout::CONFIG),
        }
        let there: Vec<&str> = ours.into_iter().filter(|name| dir.join(name).exists()).collect();
        if !there.is_empty() {
            text += &format!(" Then move what EngineHook made ({}) into the new {what} folder yourself, and leave the game's own files: nothing was moved or deleted.", there.join(", "));
        }
        text += &format!(" [{IN_GAME}]");
        return Ok(Some(InGame { folder, can_choose: !matches!(from, Chosen::Env(_)) && !settings_in_game, text }));
    }
    Ok(None)
}

/// Refuses a folder of ours inside the game folder `game`.
pub(crate) fn outside_game(config: &Config, game: &Path) -> Result<()> {
    match in_game(config, game)? {
        Some(found) => bail!("{}", found.text),
        None => Ok(()),
    }
}

/// [`check_place`], and the same for the title a command names ([`open_for`]).
pub fn check_place_for(config: &Config, title: Option<&Path>) -> Result<()> {
    check_place(config)?;
    let Some(title) = title else { return Ok(()) };
    let folder = if title.is_dir() { title } else { title.parent().unwrap_or(title) };
    outside_game(config, if folder.as_os_str().is_empty() { Path::new(".") } else { folder })
}

/// The saves are in here: never in the game's folder, never in a source
/// checkout, never in a folder a build tool deletes.
pub fn check_place(config: &Config) -> Result<()> {
    outside_game(config, &config.game())?;
    check_kept(config)
}

/// Whether what is in the data folder stays: no checkout, no build folder.
pub(crate) fn check_kept(config: &Config) -> Result<()> {
    let data = &config.data_dir;
    let what = if policy::ensure_outside_repo(data).is_err() {
        "a source checkout"
    } else if policy::in_build_output(data)? {
        "a build folder, which `cargo clean` deletes"
    } else {
        return Ok(());
    };
    bail!(
        "the data folder with your saves would be inside {what}: {} ({}). Name a folder elsewhere",
        data.display(),
        config.data_from
    )
}

fn make_writable(config: &Config) -> Result<()> {
    let data = &config.data_dir;
    let probe = data.join(format!(".enginehook-write-{}", std::process::id()));
    let made = std::fs::create_dir_all(data).and_then(|()| std::fs::write(&probe, b"")).and_then(|()| std::fs::remove_file(&probe));
    made.with_context(|| {
        format!(
            "cannot write in the data folder {} ({}). Move the program's folder to a place you can write, \
             or name another data folder with `data_dir` under [paths] in {}",
            data.display(),
            config.data_from,
            config.file.display()
        )
    })
}

/// `name` in the logs folder, made: where diagnostics put more than one file.
pub fn dump_dir(name: &str) -> Option<PathBuf> {
    let dir = match crate::logging::log_dir() {
        Some(dir) => dir.join(name),
        None => Config::load().ok()?.logs().ok()?.join(name),
    };
    std::fs::create_dir_all(&dir).ok().map(|()| dir)
}

#[cfg(test)]
#[path = "data_folder_tests.rs"]
mod tests;
