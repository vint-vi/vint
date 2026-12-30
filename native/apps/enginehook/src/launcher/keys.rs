//! The Keys page: the player's bindings (`enginehook_keys::bindings`), kept
//! as the text of their file so that lines written by hand stay.

use std::path::Path;

use anyhow::{Context, Result, bail};
use enginehook_keys::bindings::{self, Action, Bindings, Keys, MOST_KEYS};
use enginehook_keys::controls::LETTER_POSITIONS;

pub(super) struct KeyFile {
    text: String,
    bindings: Bindings,
    /// The lines the game would not use.
    pub wrong: Vec<String>,
}

impl Default for KeyFile {
    fn default() -> Self {
        KeyFile::of(bindings::file_text(&Bindings::default()))
    }
}

impl KeyFile {
    fn of(text: String) -> KeyFile {
        let (bindings, wrong) = Bindings::parse(&text);
        KeyFile { text, bindings, wrong }
    }

    pub fn load(path: &Path) -> Result<KeyFile> {
        bindings::bring_up_to_date(path).with_context(|| format!("bringing {} up to date", path.display()))?;
        bindings::load(path).map(KeyFile::of).with_context(|| format!("reading {}", path.display()))
    }

    /// The file with other keys for `action`, saved.
    fn saved(&self, path: &Path, action: Action, keys: Keys) -> Result<KeyFile> {
        let next = KeyFile::of(bindings::with_keys(&self.text, action, keys));
        bindings::save(path, &next.text).with_context(|| format!("writing {}", path.display()))?;
        Ok(next)
    }

    /// `key` in the place of the action's first key; its other keys stay.
    pub fn with_first(&self, path: &Path, action: Action, key: u8) -> Result<KeyFile> {
        if bindings::reserved(key) {
            bail!("{} has a use of its own in the game window", bindings::key_name(key));
        }
        let others = self.bindings.keys(action).iter().skip(1).filter(|&k| k != key);
        let all: Vec<u8> = std::iter::once(key).chain(others).take(MOST_KEYS).collect();
        self.saved(path, action, Keys::of(&all))
    }

    pub fn with_default(&self, path: &Path, action: Action) -> Result<KeyFile> {
        self.saved(path, action, action.about().default)
    }

    /// The keys as the player's keyboard prints them.
    pub fn shown(&self, action: Action, printed: &[u8; 26]) -> String {
        let keys = self.bindings.keys(action);
        if keys.is_empty() {
            return "No key".to_owned();
        }
        let name = |key: u8| match key {
            b'A'..=b'Z' => char::from(printed[usize::from(key - b'A')]).to_string(),
            _ => bindings::key_name(key),
        };
        keys.iter().map(name).collect::<Vec<_>>().join(", ")
    }

    pub fn help(&self, action: Action) -> String {
        let help = action.about().help;
        let shared: Vec<&str> = self.bindings.shared_with(action).map(|a| a.label).collect();
        if shared.is_empty() { help.to_owned() } else { format!("{help}. Same key as: {}", shared.join("; ")) }
    }
}

/// The key of a key-down message: a letter by its place on the keyboard, as
/// the game reads it. `None`: a letter where a US keyboard has none.
pub(super) fn of_message(virtual_key: u16, lparam: isize) -> Option<u8> {
    let (scan, extended) = ((lparam >> 16) as u32 & 0xFF, lparam & 1 << 24 != 0);
    let letter = LETTER_POSITIONS.iter().find(|&&(at, _)| at == scan && !extended).map(|&(_, letter)| letter);
    let key = u8::try_from(virtual_key).ok().filter(|key| (1..0xFF).contains(key));
    letter.or(key.filter(|key| !key.is_ascii_uppercase()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const US: [u8; 26] = *b"ABCDEFGHIJKLMNOPQRSTUVWXYZ";

    #[test]
    fn a_new_key_takes_the_first_place_and_is_in_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("keys.ini");
        let keys = KeyFile::load(&path).unwrap().with_first(&path, Action::A, b'G').unwrap();
        assert_eq!(keys.shown(Action::A, &US), "G");
        let again = KeyFile::load(&path).unwrap().with_first(&path, Action::A, 0x0D).unwrap();
        assert_eq!(again.shown(Action::A, &US), "Enter");
        let back = again.with_default(&path, Action::A).unwrap();
        assert_eq!(back.shown(Action::Rb, &US), "Q, Mouse5");
        assert!(back.with_first(&path, Action::A, 0x78).is_err(), "F9 is the program's");
        assert!(back.wrong.is_empty());
    }

    #[test]
    fn a_key_used_twice_is_said() {
        let dir = tempfile::tempdir().unwrap();
        let keys = KeyFile::default().with_first(&dir.path().join("k.ini"), Action::Y, b'R').unwrap();
        assert!(keys.help(Action::Y).ends_with("Same key as: Reload, hit"));
        assert_eq!(keys.help(Action::X), Action::X.about().help);
    }

    #[test]
    fn letters_are_taken_by_place_and_shown_as_printed() {
        let at = |scan: isize| scan << 16;
        assert_eq!(of_message(u16::from(b'Z'), at(0x11)), Some(b'W'), "a French keyboard");
        assert_eq!(of_message(0x20, at(0x39)), Some(0x20));
        assert_eq!(of_message(0x6F, at(0x35) | 1 << 24), Some(0x6F));
        assert_eq!(of_message(u16::from(b'M'), at(0x27)), None);
        let mut french = US;
        french[usize::from(b'W' - b'A')] = b'Z';
        assert_eq!(KeyFile::default().shown(Action::Forward, &french), "Z");
    }
}
