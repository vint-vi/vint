//! Whether a folder holds the game: the checks a start makes (`run`), before
//! the start and in words for the window.

use std::path::{Path, PathBuf};

use enginehook_host::layout::GAME_EXE;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum State {
    /// Being looked at.
    Checking,
    /// No folder was ever named and none is beside the program.
    NotChosen,
    NoFolder,
    NoExecutable,
    /// The executable cannot be read.
    Unreadable(String),
    /// Archives, or another file, the game stops without.
    Missing(Vec<String>),
    /// Archives cut short or overwritten.
    Damaged(Vec<String>),
    /// Whole, but not a version this program was made for.
    OtherVersion,
    Found(&'static str),
}

impl State {
    /// The game may be started.
    pub fn starts(&self) -> bool {
        matches!(self, State::Found(_))
    }

    /// The state in a few words.
    pub fn title(&self) -> &'static str {
        match self {
            State::Checking => "Checking the folder",
            State::NotChosen => "No game folder yet",
            State::NoFolder => "Folder not found",
            State::NoExecutable => "Executable missing",
            State::Unreadable(_) => "Executable unreadable",
            State::Missing(_) => "Files missing",
            State::Damaged(_) => "Files damaged",
            State::OtherVersion => "Unknown version",
            State::Found(_) => "Game found",
        }
    }

    /// What that means and what to do.
    pub fn detail(&self) -> String {
        match self {
            State::Checking => "This takes a moment the first time.".to_owned(),
            State::NotChosen => format!("Choose the folder that holds {GAME_EXE}. EngineHook only reads your copy of the game."),
            State::NoFolder => "This folder does not exist, or its drive is not connected.".to_owned(),
            State::NoExecutable => format!("{GAME_EXE} is not directly in this folder. Choose the folder that holds it."),
            State::Unreadable(why) => format!("{GAME_EXE} cannot be read: {why}"),
            State::Missing(names) => format!("Not in the folder: {}. Copy the game's files again.", list(names)),
            State::Damaged(names) => format!("Damaged, often by an interrupted copy: {}. Copy them again.", list(names)),
            State::OtherVersion => {
                let known: Vec<String> = enginehook_game::KNOWN_BUILDS.iter().map(|b| format!("{} (BLAKE3 {}...)", b.label, &b.blake3[..8])).collect();
                format!("EngineHook does not know this version of {GAME_EXE} and cannot start it. It works with: {}.", known.join(", "))
            },
            State::Found(build) => format!("Version: {build}. All archives are there."),
        }
    }
}

/// The first names, and how many more there are.
fn list(names: &[String]) -> String {
    const MOST: usize = 4;
    let shown = names.iter().take(MOST).cloned().collect::<Vec<_>>().join(", ");
    if names.len() > MOST { format!("{shown} and {} more", names.len() - MOST) } else { shown }
}

/// The folder a player means: the folder itself, the executable in it, or a
/// folder with the game one level down.
pub(super) fn meant(given: &Path) -> PathBuf {
    let is_exe = |p: &Path| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("exe"));
    if is_exe(given) && !given.is_dir() {
        return given.parent().unwrap_or(given).to_path_buf();
    }
    if !given.join(GAME_EXE).is_file() {
        let inside = std::fs::read_dir(given).into_iter().flatten().flatten().map(|e| e.path());
        let mut with_game = inside.filter(|p| p.join(GAME_EXE).is_file());
        if let (Some(one), None) = (with_game.next(), with_game.next()) {
            return one;
        }
    }
    given.to_path_buf()
}

/// The executable's hash and what it was taken of, so that looking again at
/// an unchanged file reads nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Hashed {
    path: PathBuf,
    len: u64,
    changed: Option<std::time::SystemTime>,
    hash: String,
}

/// Looks at `folder` (`chosen`: somebody named it). `known`: the last hash.
pub(super) fn check(folder: &Path, chosen: bool, known: &mut Option<Hashed>) -> State {
    let exe = folder.join(GAME_EXE);
    if !exe.is_file() {
        return match (chosen, folder.is_dir()) {
            (false, _) => State::NotChosen,
            (true, false) => State::NoFolder,
            (true, true) => State::NoExecutable,
        };
    }
    let hash = match hash(&exe, known) {
        Ok(hash) => hash,
        Err(why) => return State::Unreadable(why.to_string()),
    };
    match enginehook_game::identify(&hash) {
        Some(build) => check_files(folder, build),
        None => State::OtherVersion,
    }
}

fn check_files(folder: &Path, build: &'static enginehook_game::KnownBuild) -> State {
    if !crate::run::archive_check_off() {
        let missing: Vec<String> = crate::run::missing_archives(folder, build.archives).into_iter().map(|(name, _)| name).collect();
        if !missing.is_empty() {
            return State::Missing(missing);
        }
        let damaged = crate::run::damaged_archives(folder);
        if !damaged.is_empty() {
            let name = |p: &PathBuf| p.strip_prefix(folder).unwrap_or(p).display().to_string();
            return State::Damaged(damaged.iter().map(name).collect());
        }
    }
    let missing = enginehook_game::check_package(build, folder).missing;
    if !missing.is_empty() && !crate::run::file_check_off() {
        return State::Missing(missing.iter().map(|f| f.path.to_owned()).collect());
    }
    State::Found(build.label)
}

fn hash(exe: &Path, known: &mut Option<Hashed>) -> std::io::Result<String> {
    let meta = std::fs::metadata(exe)?;
    let (len, changed) = (meta.len(), meta.modified().ok());
    if let Some(k) = known.as_ref().filter(|k| k.path == exe && k.len == len && k.changed == changed) {
        return Ok(k.hash.clone());
    }
    let mut hasher = blake3::Hasher::new();
    std::io::copy(&mut std::io::BufReader::with_capacity(1 << 20, std::fs::File::open(exe)?), &mut hasher)?;
    let hash = hasher.finalize().to_hex().to_string();
    *known = Some(Hashed { path: exe.to_path_buf(), len, changed, hash: hash.clone() });
    Ok(hash)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build() -> &'static enginehook_game::KnownBuild {
        &enginehook_game::KNOWN_BUILDS[0]
    }

    #[test]
    fn a_folder_without_the_game_says_what_is_wrong() {
        let dir = tempfile::tempdir().unwrap();
        let gone = dir.path().join("gone");
        assert_eq!(check(&gone, false, &mut None), State::NotChosen);
        assert_eq!(check(&gone, true, &mut None), State::NoFolder);
        assert_eq!(check(dir.path(), true, &mut None), State::NoExecutable);
        for state in [State::NotChosen, State::NoFolder, State::NoExecutable, State::Checking] {
            assert!(!state.starts(), "{state:?}");
        }
    }

    #[test]
    fn another_executable_is_an_unknown_version_and_is_hashed_once() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(GAME_EXE), b"MZ not the game").unwrap();
        let mut known = None;
        assert_eq!(check(dir.path(), true, &mut known), State::OtherVersion);
        assert!(!State::OtherVersion.starts());
        assert!(State::OtherVersion.detail().contains(&build().blake3[..8]));
        let first = known.clone().unwrap();
        // The remembered hash is used: a false one shows.
        known.as_mut().unwrap().hash = build().blake3.to_owned();
        assert!(matches!(check(dir.path(), true, &mut known), State::Missing(_)));
        assert_ne!(first.hash, build().blake3);
    }

    #[test]
    fn missing_and_damaged_archives_are_named() {
        let dir = tempfile::tempdir().unwrap();
        let State::Missing(names) = check_files(dir.path(), build()) else { panic!("nothing is there") };
        assert_eq!(names.len(), build().archives.len());
        let detail = State::Missing(names).detail();
        assert!(detail.contains(build().archives[0]) && detail.contains(" more"), "{detail}");
        for name in build().archives {
            std::fs::write(dir.path().join(name), b"9FPR").unwrap();
        }
        let State::Missing(names) = check_files(dir.path(), build()) else { panic!("the other files are missing") };
        assert_eq!(names, [build().required_files[0].path]);
        std::fs::write(dir.path().join(build().archives[1]), [0; 8]).unwrap();
        assert_eq!(check_files(dir.path(), build()), State::Damaged(vec![build().archives[1].to_owned()]));
        std::fs::write(dir.path().join(build().archives[1]), b"9FPR").unwrap();
        for file in build().required_files {
            let path = dir.path().join(file.path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"x").unwrap();
        }
        assert_eq!(check_files(dir.path(), build()), State::Found(build().label));
    }

    #[test]
    fn the_folder_is_understood_from_what_was_picked() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("Mine");
        std::fs::create_dir(&game).unwrap();
        std::fs::write(game.join(GAME_EXE), b"MZ").unwrap();
        assert_eq!(meant(&game), game);
        assert_eq!(meant(&game.join(GAME_EXE)), game, "the executable");
        assert_eq!(meant(dir.path()), game, "one level up");
        assert_eq!(meant(&dir.path().join("gone")), dir.path().join("gone"));
    }
}
