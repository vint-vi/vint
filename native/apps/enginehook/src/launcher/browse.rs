//! The launcher's own list of folders, for a pad: Windows' window for
//! choosing a folder takes only the mouse and the keyboard. Drives, then the
//! folders in them; the ones that hold the game say so. The mouse and the
//! keyboard keep Windows' own window.

use std::path::{Path, PathBuf};

use enginehook_host::config::file::Folder;
use enginehook_host::layout::GAME_EXE;

use super::canvas::{Fit, Rect};
use super::palette as p;
use super::scene::{BODY, Button, HEAD, Id, Scene};
use super::words;

/// The most folders of one place that are listed.
const MOST: usize = 2000;
const ROW: i32 = 36;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Entry {
    pub name: String,
    pub path: PathBuf,
    /// The game's executable is directly in it.
    pub game: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Browse {
    pub folder: Folder,
    /// The folder whose inside is listed; `None`: the drives.
    pub at: Option<PathBuf>,
    pub entries: Vec<Entry>,
    /// Why the folder could not be read.
    pub error: Option<String>,
    pub scroll: i32,
}

/// The drives that are there, by Windows' own list of letters.
fn drives() -> Vec<Entry> {
    // SAFETY: a plain query.
    let letters = unsafe { windows_sys::Win32::Storage::FileSystem::GetLogicalDrives() };
    let all = (0..26u8).filter(|i| letters & (1 << i) != 0).map(|i| format!("{}:\\", char::from(b'A' + i)));
    all.map(|name| Entry { path: PathBuf::from(&name), game: Path::new(&name).join(GAME_EXE).is_file(), name }).collect()
}

/// The folders in `at`, by name; those that hold the game first.
fn folders(at: &Path) -> Result<Vec<Entry>, String> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(at).map_err(|e| e.to_string())?.flatten().take(MOST * 4) {
        let name = entry.file_name().to_string_lossy().into_owned();
        // Windows' own hidden places say nothing to a player.
        if name.starts_with('$') || name.starts_with('.') || name == "System Volume Information" {
            continue;
        }
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            let path = entry.path();
            out.push(Entry { game: path.join(GAME_EXE).is_file(), name, path });
        }
        if out.len() >= MOST {
            break;
        }
    }
    out.sort_by_key(|e| (!e.game, e.name.to_lowercase()));
    Ok(out)
}

impl Browse {
    /// Opens at `from`, or at the nearest folder above it that is there.
    pub fn open(folder: Folder, from: &Path) -> Browse {
        let at = from.ancestors().find(|p| !p.as_os_str().is_empty() && p.is_dir()).map(Path::to_path_buf);
        let mut browse = Browse { folder, at: None, entries: Vec::new(), error: None, scroll: 0 };
        browse.go(at);
        browse
    }

    fn go(&mut self, at: Option<PathBuf>) {
        let listed = at.as_deref().map_or_else(|| Ok(drives()), folders);
        (self.error, self.entries) = match listed {
            Ok(entries) => (None, entries),
            Err(why) => (Some(why), Vec::new()),
        };
        (self.at, self.scroll) = (at, 0);
    }

    /// Into entry `index`.
    pub fn enter(&mut self, index: usize) {
        if let Some(entry) = self.entries.get(index) {
            self.go(Some(entry.path.clone()));
        }
    }

    /// To the folder above, then to the drives. The entry that was left comes
    /// back, so that the focus can stay on it; `None`: already at the drives.
    pub fn up(&mut self) -> Option<usize> {
        let here = self.at.clone()?;
        self.go(here.parent().map(Path::to_path_buf));
        Some(self.entries.iter().position(|e| e.path == here).unwrap_or(0))
    }

    /// The game is in the folder that is listed.
    pub fn holds_game(&self) -> bool {
        self.at.as_ref().is_some_and(|at| at.join(GAME_EXE).is_file())
    }

    /// The folder "this one" would take.
    pub fn taken(&self) -> Option<&Path> {
        self.at.as_deref()
    }
}

pub(super) fn build(browse: &Browse, s: &mut Scene, area: Rect) {
    let title = match browse.folder {
        Folder::Game => words::browse_title_game(),
        Folder::Data => words::browse_title_data(),
        Folder::Cache => words::browse_title_cache(),
    };
    // VINT, 2026-12-30. Use the shared high-DPI heading height.
    s.text(Rect::new(area.x, area.y, area.w, super::scene::HEAD_HEIGHT), title, HEAD, Fit::Left, p::TEXT);
    let here = browse.at.as_ref().map_or_else(|| words::browse_drives().to_owned(), |at| at.display().to_string());
    s.text(Rect::new(area.x, area.y + 42, area.w, 22), here, BODY, Fit::Path, p::DIM);
    let foot = area.bottom() - 44;
    let list = Rect::new(area.x, area.y + 76, area.w, foot - 12 - area.y - 76);
    s.card(list);
    let inner = list.inset(4);
    s.clip(Some(inner));
    let mut y = inner.y - browse.scroll;
    if browse.at.is_some() {
        s.button(Id::BrowseUp, Rect::new(inner.x, y, inner.w - 12, ROW - 2), words::browse_up(), Button::Quiet, true, true);
        y += ROW;
    }
    for (i, entry) in browse.entries.iter().enumerate() {
        let row = Rect::new(inner.x, y, inner.w - 12, ROW - 2);
        // Only what shows is drawn: a folder can hold thousands.
        if row.bottom() > inner.y - ROW && row.y < inner.bottom() + ROW {
            s.button(Id::Entry(i), Rect { w: row.w - if entry.game { 190 } else { 0 }, ..row }, &entry.name, Button::Quiet, true, true);
            if entry.game {
                s.state(Rect::new(row.right() - 180, row.y, 176, row.h), words::browse_game_here(), p::GOOD);
            }
        } else {
            s.target(Id::Entry(i), row, true, true);
        }
        y += ROW;
    }
    if let Some(why) = &browse.error {
        s.state(Rect::new(inner.x + 12, y + 6, inner.w - 24, 24), words::browse_unreadable(), p::WARNING);
        s.text(Rect::new(inner.x + 38, y + 32, inner.w - 50, 20), why.as_str(), BODY, Fit::Left, p::DIM);
        y += 60;
    } else if browse.entries.is_empty() {
        s.text(Rect::new(inner.x + 16, y + 6, inner.w - 32, 24), words::browse_empty(), BODY, Fit::Left, p::DIM);
        y += 36;
    }
    let height = y + browse.scroll - inner.y;
    s.clip(None);
    s.list = Some((inner, height));
    super::page_settings::scroll_bar(s, inner, height, browse.scroll);
    let take = if browse.holds_game() && browse.folder == Folder::Game { words::browse_take_game() } else { words::browse_take() };
    s.button(Id::BrowseTake, Rect::new(area.right() - 320, foot, 320, 44), take, Button::Main, browse.at.is_some(), true);
    s.button(Id::BrowseCancel, Rect::new(area.x, foot + 4, 110, 36), words::button_cancel(), Button::Plain, true, true);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_are_listed_by_name_with_the_game_first_and_the_way_up_comes_back() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["beta", "Alpha", "$hidden", "game"] {
            std::fs::create_dir(dir.path().join(name)).unwrap();
        }
        std::fs::write(dir.path().join("a file"), b"x").unwrap();
        std::fs::write(dir.path().join("game").join(GAME_EXE), b"MZ").unwrap();
        let mut browse = Browse::open(Folder::Game, &dir.path().join("not there").join("deeper"));
        assert_eq!(browse.at.as_deref(), Some(dir.path()), "the nearest folder that is there");
        let names: Vec<&str> = browse.entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["game", "Alpha", "beta"]);
        assert!(browse.entries[0].game && !browse.holds_game());
        browse.enter(0);
        assert!(browse.holds_game() && browse.entries.is_empty() && browse.taken() == Some(&*dir.path().join("game")));
        assert_eq!(browse.up(), Some(0), "back on the folder it came from");
        assert_eq!(browse.at.as_deref(), Some(dir.path()));
    }

    #[test]
    fn above_a_drive_are_the_drives_and_nothing_above_them() {
        let mut browse = Browse::open(Folder::Data, Path::new(r"C:\"));
        assert!(browse.up().is_some());
        assert!(browse.at.is_none() && browse.entries.iter().any(|e| e.name == r"C:\"));
        assert_eq!(browse.up(), None);
        browse.go(Some(PathBuf::from(r"C:\no such folder of ours")));
        assert!(browse.error.is_some() && browse.entries.is_empty());
    }
}
