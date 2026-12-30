use super::*;
use std::ffi::OsString;
use std::fs;

/// A temporary program folder.
struct Pc {
    _tmp: tempfile::TempDir,
    program: PathBuf,
}

impl Pc {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let program = tmp.path().join("PC 空 é").join("Engine Hook");
        fs::create_dir_all(&program).unwrap();
        Pc { _tmp: tmp, program }
    }

    fn data(&self) -> PathBuf {
        self.program.join("data")
    }

    fn open(&self, env: impl Fn(&str) -> Option<OsString>) -> Result<Config> {
        open_with(Config::load_from(&self.program, None, env)?, None)
    }

    /// [`Pc::open`], refused: the whole message.
    fn refused(&self) -> String {
        format!("{:#}", self.open(|_| None).err().expect("a stop"))
    }
}

#[test]
fn a_first_start_makes_an_empty_folder_beside_the_program() {
    let pc = Pc::new();
    assert_eq!(pc.open(|_| None).unwrap().data_dir, pc.data());
    assert_eq!(fs::read_dir(pc.data()).unwrap().count(), 0);
}

#[test]
fn a_folder_with_files_stays_as_it_is() {
    let pc = Pc::new();
    let named = pc.program.with_file_name("named");
    let slot = named.join("data/7952987A/saves/slot1");
    fs::create_dir_all(slot.parent().unwrap()).unwrap();
    fs::write(&slot, "save").unwrap();
    let config = pc.open(|k| (k == "ENGINEHOOK_HOME").then(|| OsString::from(&named))).unwrap();
    assert_eq!(config.data_dir, named);
    assert_eq!((fs::read_to_string(&slot).unwrap().as_str(), fs::read_dir(&named).unwrap().count()), ("save", 1));
    assert!(!pc.data().exists());
}

#[test]
fn a_folder_that_cannot_be_written_is_a_stop() {
    let pc = Pc::new();
    fs::write(pc.data(), "a file in its place").unwrap();
    let error = pc.refused();
    assert!(error.contains("cannot write in the data folder") && error.contains("data_dir"), "{error}");
}

/// A folder Windows refuses to write in, as Program Files.
#[cfg(windows)]
#[test]
fn a_protected_folder_is_the_same_stop() {
    let pc = Pc::new();
    let icacls = |args: &[&str]| std::process::Command::new("icacls").arg(&pc.program).args(args).output().unwrap();
    assert!(icacls(&["/deny", "*S-1-1-0:(WD,AD)"]).status.success());
    let error = pc.refused();
    icacls(&["/remove:d", "*S-1-1-0"]);
    assert!(error.contains("cannot write in the data folder"), "{error}");
}

#[test]
fn a_checkout_and_a_build_folder_are_refused_and_nothing_is_made() {
    for (mark, text, says) in [
        (crate::policy::ROOT_MARKER, "", "a source checkout"),
        (".cargo-lock", "", "cargo clean"),
        ("CACHEDIR.TAG", "created by cargo", "cargo clean"),
    ] {
        let pc = Pc::new();
        fs::write(pc.program.join(mark), text).unwrap();
        let error = pc.refused();
        assert!(error.contains(says) && error.contains("Name a folder elsewhere"), "{error}");
        assert!(!pc.data().exists());
    }
}

/// A game folder with the game's own `data` in it, and what is in it.
struct Game {
    tmp: tempfile::TempDir,
    dir: PathBuf,
}

impl Game {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("Long Game Folder");
        fs::create_dir_all(dir.join("data/own")).unwrap();
        fs::write(dir.join(layout::GAME_EXE), "MZ").unwrap();
        Game { tmp, dir }
    }

    /// Every file and folder in it, by name.
    fn holds(&self) -> Vec<PathBuf> {
        fn walk(dir: &Path, all: &mut Vec<PathBuf>) {
            for entry in fs::read_dir(dir).unwrap().flatten() {
                all.push(entry.path());
                if entry.path().is_dir() {
                    walk(&entry.path(), all);
                }
            }
        }
        let mut all = Vec::new();
        walk(&self.dir, &mut all);
        all.sort();
        all
    }
}

/// Opened with the game at `game` and the data folder at `data`.
fn open_at(pc: &Pc, game: &Path, data: &Path, title: Option<&Path>) -> Result<Config> {
    let env = |k: &str| match k {
        "ENGINEHOOK_GAME_DIR" => Some(OsString::from(game)),
        "ENGINEHOOK_HOME" => Some(OsString::from(data)),
        _ => None,
    };
    open_with(Config::load_from(&pc.program, None, env)?, title)
}

#[test]
fn a_data_folder_in_the_game_folder_is_refused_however_it_is_written() {
    let (pc, game) = (Pc::new(), Game::new());
    let text = game.dir.to_str().unwrap().to_owned();
    let mut ways = vec![game.dir.clone(), game.dir.join("data"), game.dir.join("not there/yet"), game.dir.join("data/../new")];
    ways.push(PathBuf::from(format!("{text}{}", std::path::MAIN_SEPARATOR)));
    #[cfg(windows)]
    {
        ways.push(PathBuf::from(text.to_uppercase()).join("DATA"));
        ways.push(PathBuf::from(format!("{}/x/", text.to_lowercase().replace('\\', "/"))));
        let link = game.tmp.path().join("link");
        let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&link).arg(&game.dir).output().unwrap();
        assert!(made.status.success(), "{made:?}");
        // Windows lets a process started by a service (an SSH session) follow
        // no junction an ordinary user made: nothing can be written there.
        match fs::read_dir(&link) {
            Err(e) => eprintln!("junctions cannot be followed here, not tested: {e}"),
            Ok(_) => {
                ways.extend([link.clone(), link.join("data"), link.join("not there")]);
                // Both ways round: the game named through the link.
                let error = open_at(&pc, &link, &game.dir.join("data"), None).unwrap_err().to_string();
                assert!(error.contains(IN_GAME), "{error}");
            }
        }
    }
    let before = game.holds();
    for data in ways {
        let error = open_at(&pc, &game.dir, &data, None).expect_err(&data.display().to_string());
        assert!(format!("{error:#}").contains(IN_GAME) && error.to_string().contains("ENGINEHOOK_HOME"), "{error:#}");
    }
    assert_eq!(game.holds(), before, "nothing is written, not even to try");
    let beside = game.tmp.path().join("Long Game Folder 2");
    assert_eq!(open_at(&pc, &game.dir, &beside, None).unwrap().data_dir, beside, "a like name is another folder");
}

/// Windows' short name of a folder, where the drive makes them.
#[cfg(windows)]
#[test]
fn a_short_name_is_the_same_folder() {
    let (pc, game) = (Pc::new(), Game::new());
    use std::os::windows::process::CommandExt as _;
    let ask = format!("/c for %I in (\"{}\") do @echo %~sI", game.dir.display());
    let out = std::process::Command::new("cmd").raw_arg(ask).output().unwrap();
    let short = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    if short.file_name() == game.dir.file_name() {
        eprintln!("this drive makes no short names: not tested");
        return;
    }
    assert!(open_at(&pc, &game.dir, &short.join("new"), None).unwrap_err().to_string().contains(IN_GAME), "{short:?}");
}

#[test]
fn a_game_nobody_named_and_the_one_a_command_names_are_the_same_rule() {
    let (pc, game) = (Pc::new(), Game::new());
    // Another folder is named, but this one has the game in it.
    let other = pc.program.with_file_name("other game");
    let error = open_at(&pc, &other, &game.dir.join("data"), None).unwrap_err().to_string();
    assert!(error.contains(IN_GAME), "{error}");
    // An executable of another name, in its folder: only the command tells.
    let title = pc.program.with_file_name("tests");
    fs::create_dir_all(&title).unwrap();
    fs::write(title.join("one.exe"), "MZ").unwrap();
    let data = title.join("data");
    for named in [title.join("one.exe"), title.clone()] {
        let error = open_at(&pc, &other, &data, Some(&named)).unwrap_err().to_string();
        assert!(error.contains(IN_GAME), "{error}");
    }
    assert!(!data.exists());
    open_at(&pc, &other, &data, None).unwrap();
}

/// 2.1 allowed it: the program unpacked into the game folder.
#[test]
fn a_program_in_the_game_folder_is_told_what_to_move_and_nothing_is_touched() {
    let game = Game::new();
    let load = || Config::load_from(&game.dir, None, |_| None).unwrap();
    let text = open_with(load(), None).unwrap_err().to_string();
    assert!(text.contains("Move EngineHook (enginehook.exe") && !text.contains("Then move"), "{text}");
    fs::create_dir_all(game.dir.join("data/saves")).unwrap();
    fs::create_dir_all(game.dir.join("data/logs")).unwrap();
    let before = game.holds();
    let config = load();
    let found = in_game(&config, &config.game()).unwrap().unwrap();
    assert!(!found.can_choose && found.folder == Folder::Data);
    assert!(found.text.contains("what EngineHook made (saves, logs)") && found.text.contains("leave the game's own files"), "{}", found.text);
    assert!(config.logs().is_err() && config.cache_subdir("x").is_err());
    assert_eq!(game.holds(), before);
}

#[test]
fn a_cache_in_the_game_folder_is_the_same_and_a_missing_drive_is_not() {
    let (pc, game) = (Pc::new(), Game::new());
    let cache = game.dir.join("cache");
    let env = |k: &str| match k {
        "ENGINEHOOK_CACHE_DIR" => Some(OsString::from(&cache)),
        _ => None,
    };
    let error = pc.open(env).unwrap_err().to_string();
    assert!(error.contains("the cache folder is in the game folder") && !cache.exists(), "{error}");
    if cfg!(windows) && !Path::new(r"Q:\").exists() {
        open_at(&pc, Path::new(r"Q:\game"), &pc.data(), None).unwrap();
    }
}
