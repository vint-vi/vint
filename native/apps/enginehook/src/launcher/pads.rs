//! The options that are not in `enginehook-settings.ini`: controllers, mouse,
//! the full-screen start and the intro skip. The host reads each once, from its environment;
//! the launcher keeps them as `NAME=value` lines in `enginehook-settings.txt`
//! in the data folder (the file `enginehook pads` reads too) and gives them
//! to the game it starts. A variable set outside wins, as everywhere.

use std::path::Path;

use anyhow::{Context, Result};

/// One value of an option: its name in the window, and in the file (`None`:
/// the host's own default, no line).
type Choice = (&'static str, Option<&'static str>);

pub(super) struct PadOption {
    pub key: &'static str,
    pub label: &'static str,
    pub help: &'static str,
    pub choices: &'static [Choice],
    /// Used only with [`KEYBOARD`] on.
    pub with_keyboard: bool,
}

const fn option(key: &'static str, label: &'static str, help: &'static str, choices: &'static [Choice]) -> PadOption {
    PadOption { key, label, help, choices, with_keyboard: false }
}

/// Read by `lifecycle::fullscreen` when the title makes its window.
pub(super) const FULLSCREEN: PadOption = option(
    "ENGINEHOOK_FULLSCREEN",
    "Start in full screen",
    "Borderless, over the whole screen. F11 switches it in game",
    &[("Off", None), ("On", Some("1"))],
);

/// Read by `gameinput::controls` and `mouse_config`.
const KEYBOARD: PadOption = option(
    "ENGINEHOOK_MNK",
    "Keyboard and mouse",
    "Used together with controllers, no choice needed. The keys are under Keys",
    &[("Off", Some("0")), ("On", None)],
);

/// The Controls page, in order.
pub(super) const CONTROLS: &[PadOption] = &[
    // Read by `run::playstation_selected`.
    option(
        "ENGINEHOOK_PROMPTS",
        "Button pictures",
        "The controller buttons the game shows. It shows keys while you play with the keyboard",
        &[("Xbox", None), ("PlayStation", Some("playstation")), ("By connected controller", Some("auto"))],
    ),
    // Read by `enginehook_pads::settings::sony`.
    option(
        "ENGINEHOOK_DUALSENSE",
        "PlayStation controllers",
        "Read directly. Choose Off when Steam or another program already translates them",
        &[("If no Xbox controller", None), ("Always", Some("1")), ("Off", Some("0"))],
    ),
    // Read by `enginehook_pads::settings::generic`.
    option(
        "ENGINEHOOK_GENERIC_PADS",
        "Other controllers",
        "USB and Bluetooth ones that are neither Xbox nor PlayStation",
        &[("Off", Some("0")), ("On", None)],
    ),
    KEYBOARD,
    // Read by `gameinput::mouse_config`: from 0.00005 to 0.05, 0.0015 unset.
    PadOption {
        with_keyboard: true,
        ..option(
            "ENGINEHOOK_MOUSE_SENS",
            "Mouse speed",
            "How fast the camera follows the mouse. The [ and ] keys change it in game",
            &[
                ("Very slow", Some("0.0005")),
                ("Slow", Some("0.001")),
                ("Normal", None),
                ("Fast", Some("0.0025")),
                ("Very fast", Some("0.004")),
            ],
        )
    },
    PadOption {
        with_keyboard: true,
        ..option(
            "ENGINEHOOK_MOUSE_INVERT_Y",
            "Invert the mouse",
            "Moving the mouse up looks down",
            &[("Off", None), ("On", Some("1"))],
        )
    },
    // Read by `mousehook::auto_center`.
    PadOption {
        with_keyboard: true,
        ..option(
            "ENGINEHOOK_VEHICLE_AUTO_CENTER",
            "Vehicle camera turns back",
            "Behind the vehicle by itself. The F7 key changes it in game",
            &[("When the mouse rests", None), ("Always", Some("1")), ("Never", Some("0"))],
        )
    },
];

/// The launcher's own line for "Skip intro". Not a variable: the game gets
/// it as an argument of its title ([`PadFile::title_args`]).
pub(super) const SKIP_INTRO: &str = "skip_intro";

/// The file's text, kept whole: lines of other options stay.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(super) struct PadFile(String);

impl PadFile {
    /// A missing file is empty.
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => Ok(PadFile(text)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(PadFile::default()),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        let folder = path.parent().context("the options file's folder")?;
        std::fs::create_dir_all(folder)
            .and_then(|()| enginehook_contract::durable::save(path, &self.0))
            .with_context(|| format!("writing {}", path.display()))
    }

    /// The value in the file; the last line of a repeated name counts.
    pub fn get(&self, key: &str) -> Option<String> {
        crate::play::parse_menu(&self.0).into_iter().rev().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub fn set(&mut self, key: &str, value: Option<&str>) {
        let is_it = |line: &str| line.split_once('=').is_some_and(|(k, _)| k.trim() == key);
        let mut line = value.map(|v| format!("{key}={v}"));
        let mut lines: Vec<String> = Vec::new();
        for old in self.0.lines() {
            if is_it(old) {
                lines.extend(line.take());
            } else {
                lines.push(old.to_owned());
            }
        }
        lines.extend(line);
        self.0 = lines.iter().map(|l| format!("{l}\n")).collect();
    }

    /// What the game is started with: the window's options and the pad
    /// settings a player wrote by hand, without those the environment has.
    pub fn for_the_game(&self) -> Vec<(String, String)> {
        let ours = |k: &str| std::iter::once(&FULLSCREEN).chain(CONTROLS).any(|o| o.key == k);
        let mut out: Vec<(String, String)> = Vec::new();
        for (key, value) in crate::play::parse_menu(&self.0).into_iter().rev() {
            let wanted = ours(&key) || crate::play::is_pad_setting(&key);
            if wanted && crate::play::set_outside(&key).is_none() && !out.iter().any(|(k, _)| *k == key) {
                out.push((key, value));
            }
        }
        out
    }

    pub fn skip_intro(&self) -> bool {
        let last = self.0.lines().rev().filter_map(|l| l.split_once('=')).find(|(k, _)| k.trim() == SKIP_INTRO);
        last.is_some_and(|(_, v)| v.trim() == "1")
    }

    /// The title's own arguments the player's choices ask for.
    pub fn title_args(&self) -> &'static [&'static str] {
        if self.skip_intro() { &[enginehook_hle::modules::xgame::SKIP_INTRO] } else { &[] }
    }

    pub fn keyboard_on(&self) -> bool {
        crate::play::set_outside(KEYBOARD.key).or_else(|| self.get(KEYBOARD.key)).is_none_or(|v| v != "0")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_option_changes_and_the_other_lines_stay() {
        let mut file = PadFile("# mine\nENGINEHOOK_PAD_BUTTONS=1 2 3\nENGINEHOOK_DUALSENSE=1\nENGINEHOOK_DUALSENSE=0\n".into());
        assert_eq!(file.get("ENGINEHOOK_DUALSENSE").as_deref(), Some("0"));
        file.set("ENGINEHOOK_DUALSENSE", Some("1"));
        assert_eq!(file.0, "# mine\nENGINEHOOK_PAD_BUTTONS=1 2 3\nENGINEHOOK_DUALSENSE=1\n");
        file.set("ENGINEHOOK_DUALSENSE", None);
        file.set("ENGINEHOOK_PROMPTS", Some("auto"));
        assert_eq!(file.0, "# mine\nENGINEHOOK_PAD_BUTTONS=1 2 3\nENGINEHOOK_PROMPTS=auto\n");
    }

    #[test]
    fn the_game_gets_the_known_options_only() {
        let file = PadFile("ENGINEHOOK_PAD_BUTTONS=1\nENGINEHOOK_MNK=1\nENGINEHOOK_CAPTURE=1\nother=2\n".into());
        let mut given = file.for_the_game();
        given.sort();
        let pair = |k: &str| (k.to_owned(), "1".to_owned());
        assert_eq!(given, [pair("ENGINEHOOK_MNK"), pair("ENGINEHOOK_PAD_BUTTONS")]);
    }

    #[test]
    fn the_file_is_made_with_its_folder_and_read_back() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("data").join("options.txt");
        let mut file = PadFile::load(&path).unwrap();
        assert!(file.keyboard_on(), "on unless the player says no");
        file.set(KEYBOARD.key, Some("0"));
        file.save(&path).unwrap();
        assert!(!PadFile::load(&path).unwrap().keyboard_on());
    }

    #[test]
    fn every_option_has_one_default_and_a_help_line() {
        for o in std::iter::once(&FULLSCREEN).chain(CONTROLS) {
            assert_eq!(o.choices.iter().filter(|c| c.1.is_none()).count(), 1, "{}", o.key);
            assert!(!o.help.is_empty() && o.key.starts_with("ENGINEHOOK_"));
        }
    }
}
