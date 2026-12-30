//! Writes one folder into the settings file `enginehook.toml`: what the
//! launcher's window does with the folder a player picks.
//!
//! Only the one line changes: every other line, comment and line end of the
//! user's file stays as it is. The new text is checked before anything is
//! written (it still parses, says the same about everything else, and gives
//! folders [`Config`] accepts), and the file is replaced by a rename, so a
//! crash never leaves half of one. A folder an environment variable chose is
//! refused: the line would have no effect.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail, ensure};

use super::{Chosen, Config, FileConfig};
use crate::policy;

/// A folder the settings file can name.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Folder {
    Game,
    Data,
    Cache,
}

impl Folder {
    /// The key under `[paths]`.
    pub const fn key(self) -> &'static str {
        match self {
            Folder::Game => "game_dir",
            Folder::Data => "data_dir",
            Folder::Cache => "cache_dir",
        }
    }
}

impl Config {
    /// What chose `folder`.
    pub fn chosen(&self, folder: Folder) -> &Chosen {
        match folder {
            Folder::Game => &self.game_from,
            Folder::Data => &self.data_from,
            Folder::Cache => &self.cache_from,
        }
    }

    /// Where `folder` is now.
    pub fn folder(&self, folder: Folder) -> PathBuf {
        match folder {
            Folder::Game => self.game(),
            Folder::Data => self.data_dir.clone(),
            Folder::Cache => self.cache_dir.clone(),
        }
    }
}

/// [`Config::set_folder`] with the environment given.
pub(super) fn set(config: &Config, folder: Folder, to: Option<&Path>, env: impl Fn(&str) -> Option<OsString>) -> Result<Config> {
    if let Chosen::Env(name) = config.chosen(folder) {
        bail!("the environment variable {name} chooses this folder. Change it there, or remove it first");
    }
    let file = std::path::absolute(&config.file).unwrap_or_else(|_| config.file.clone());
    let base = file.parent().context("the settings file's own folder")?;
    let old = match std::fs::read_to_string(&file) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("reading {}", file.display())),
    };
    let value = to.map(|to| value_for(to, base)).transpose()?;
    let new = edit(&old, folder.key(), value.as_deref());
    check_edit(&old, &new, folder, value.as_deref()).with_context(|| {
        format!("{} was left as it is. Write `{}` under [paths] in it yourself", file.display(), folder.key())
    })?;
    let parsed: FileConfig = toml::from_str(&new)?;
    let next = Config::resolve(parsed.paths.based(base), Some(config.file.clone()), config.file.clone(), &config.program_dir, env)?;
    let game = next.game();
    if folder != Folder::Game && to.is_some() {
        let chosen = next.folder(folder);
        ensure!(
            !policy::in_game_folder(&chosen, &game)?,
            "{} is in the game folder, where EngineHook writes nothing. Choose another folder",
            chosen.display()
        );
        policy::ensure_outside_repo(&chosen)?;
        if folder == Folder::Data {
            crate::data_folder::check_kept(&next)?;
        }
    }
    if new != old {
        ensure!(
            !policy::in_game_folder(&file, &game)?,
            "EngineHook is in the game folder, where it writes nothing: this choice cannot be kept. \
             Move enginehook.exe and all that came with it to a folder of its own"
        );
        replace(&file, &new)?;
    }
    Ok(next)
}

/// The text of the value: a folder beside the settings file is written
/// relative to it, so that the whole folder can still be moved.
fn value_for(to: &Path, base: &Path) -> Result<String> {
    let to = std::path::absolute(to).unwrap_or_else(|_| to.to_path_buf());
    let near = to.strip_prefix(base).ok().filter(|p| !p.as_os_str().is_empty());
    let text = near.unwrap_or(&to).to_str().with_context(|| format!("{} has characters the settings file cannot hold", to.display()))?;
    Ok(text.to_owned())
}

/// The new text says `value` for `folder` and what the old one said for the rest.
fn check_edit(old: &str, new: &str, folder: Folder, value: Option<&str>) -> Result<()> {
    let before: FileConfig = toml::from_str(old)?;
    let after: FileConfig = toml::from_str(new)?;
    let mut expected = before.paths;
    let value = value.map(PathBuf::from);
    match folder {
        Folder::Game => expected.game_dir = value,
        Folder::Data => expected.data_dir = value,
        Folder::Cache => expected.cache_dir = value,
    }
    ensure!(expected == after.paths, "its form is not one this program can edit");
    Ok(())
}

fn replace(file: &Path, text: &str) -> Result<()> {
    // A link stays a link: its target is replaced.
    let target = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    enginehook_contract::durable::save(&target, text).with_context(|| format!("writing {}", file.display()))
}

/// `text` with `key` under `[paths]` set to `value`, or without its line.
fn edit(text: &str, key: &str, value: Option<&str>) -> String {
    let end = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut lines: Vec<String> = text.split_inclusive('\n').map(str::to_owned).collect();
    let bare = |line: &str| line.trim_start_matches('\u{feff}').trim().to_owned();
    let header = lines.iter().position(|l| is_paths_header(&bare(l)));
    let section = header.map(|h| {
        let next = lines.iter().enumerate().skip(h + 1).find(|(_, l)| bare(l).starts_with('['));
        (h, next.map_or(lines.len(), |(i, _)| i))
    });
    let present = section.and_then(|(h, stop)| (h + 1..stop).find(|&i| key_of(&lines[i]).is_some_and(|k| k == key)));
    match (present, value) {
        (Some(at), Some(value)) => {
            let line = lines[at].clone();
            let equals = line.find('=').unwrap_or(line.len());
            let comment = comment_of(&line[equals..]).map(|c| format!(" {}", c.trim_end())).unwrap_or_default();
            let tail = if line.ends_with('\n') { end } else { "" };
            lines[at] = format!("{}= {}{comment}{tail}", &line[..equals], quoted(value));
        }
        (Some(at), None) => drop(lines.remove(at)),
        (None, Some(value)) => {
            let line = format!("{key} = {}{end}", quoted(value));
            if let Some(last) = lines.last_mut().filter(|l| !l.ends_with('\n')) {
                last.push_str(end);
            }
            match section {
                // After the section's last line that says something.
                Some((h, stop)) => {
                    let says = |l: &String| !bare(l).is_empty() && !bare(l).starts_with('#');
                    let after = (h..stop).rev().find(|&i| says(&lines[i])).unwrap_or(h);
                    lines.insert(after + 1, line);
                }
                None => {
                    if !lines.is_empty() {
                        lines.push(end.to_owned());
                    }
                    lines.push(format!("[paths]{end}"));
                    lines.push(line);
                }
            }
        }
        (None, None) => {}
    }
    lines.concat()
}

fn is_paths_header(line: &str) -> bool {
    line.strip_prefix('[')
        .and_then(|l| l.split_once(']'))
        .is_some_and(|(name, rest)| name.trim() == "paths" && (rest.trim().is_empty() || rest.trim_start().starts_with('#')))
}

/// The key a line sets (none: a comment, a blank, the middle of a value).
fn key_of(line: &str) -> Option<&str> {
    let (key, _) = line.split_once('=')?;
    Some(key.trim().trim_matches(['"', '\'']))
}

/// The comment after a one-line value: the first `#` outside quotes.
fn comment_of(value: &str) -> Option<&str> {
    let mut quote = None;
    let mut escaped = false;
    for (at, c) in value.char_indices() {
        match (quote, c) {
            _ if escaped => escaped = false,
            (Some('"'), '\\') => escaped = true,
            (Some(q), c) if c == q => quote = None,
            (None, '"' | '\'') => quote = Some(c),
            (None, '#') => return Some(&value[at..]),
            _ => {}
        }
    }
    None
}

/// A TOML string: literal when the text allows it, so a path stays readable.
fn quoted(value: &str) -> String {
    if !value.contains('\'') && !value.chars().any(char::is_control) {
        return format!("'{value}'");
    }
    let mut out = String::from("\"");
    for c in value.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            c if c.is_control() => out.push_str(&format!("\\u{:04X}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
#[path = "config_file_tests.rs"]
mod tests;
