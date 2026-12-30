use super::*;
use crate::layout;

const FILE: &str = "# My own notes\r\n[paths]\r\n# the big disk\r\ngame_dir = 'D:\\Old' # moved in May\r\n\r\n# cache_dir = 'F:\\later'\r\n";

fn none(_: &str) -> Option<OsString> {
    None
}

fn config(dir: &Path) -> Config {
    Config::load_from(dir, Some(dir), none).unwrap()
}

#[test]
fn a_value_changes_and_the_rest_of_the_file_stays() {
    let new = edit(FILE, "game_dir", Some(r"E:\Games\Mine"));
    assert_eq!(new, FILE.replace("'D:\\Old'", "'E:\\Games\\Mine'"));
}

#[test]
fn a_new_key_goes_into_its_section_and_a_commented_one_stays_a_comment() {
    let new = edit(FILE, "cache_dir", Some(r"F:\cache"));
    assert!(new.contains("moved in May\r\ncache_dir = 'F:\\cache'\r\n\r\n# cache_dir = 'F:\\later'\r\n"), "{new}");
    assert_eq!(edit("", "game_dir", Some("g")), "[paths]\ngame_dir = 'g'\n");
    assert_eq!(edit("# only a note", "game_dir", Some("g")), "# only a note\n\n[paths]\ngame_dir = 'g'\n");
    assert_eq!(edit("[paths] # mine\n", "game_dir", Some("g")), "[paths] # mine\ngame_dir = 'g'\n");
    assert_eq!(edit("[paths]\ndata_dir = 'x'", "game_dir", Some("g")), "[paths]\ndata_dir = 'x'\ngame_dir = 'g'\n");
}

#[test]
fn a_key_is_taken_out_alone() {
    assert_eq!(edit(FILE, "game_dir", None), FILE.replace("game_dir = 'D:\\Old' # moved in May\r\n", ""));
    assert_eq!(edit(FILE, "data_dir", None), FILE);
}

#[test]
fn odd_paths_are_quoted_so_they_read_back() {
    for path in [r"D:\Tom's # games", r"D:\plain", "D:\\\u{e8} \"x\""] {
        let new = edit("[paths]\ngame_dir = \"a # b\" # note\n", "game_dir", Some(path));
        let parsed: FileConfig = toml::from_str(&new).unwrap();
        assert_eq!(parsed.paths.game_dir.as_deref(), Some(Path::new(path)), "{new}");
        assert!(new.ends_with(" # note\n"), "{new}");
    }
}

#[test]
fn the_file_is_written_and_read_back() {
    let dir = tempfile::tempdir().unwrap();
    let game = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(layout::CONFIG), "# note\n[paths]\ntest_titles = ['x']\n").unwrap();
    let next = set(&config(dir.path()), Folder::Game, Some(game.path()), none).unwrap();
    assert_eq!(next.game(), game.path());
    assert_eq!(next.game_from, Chosen::File("game_dir"));
    let read = config(dir.path());
    assert_eq!(read.game(), game.path());
    let text = std::fs::read_to_string(dir.path().join(layout::CONFIG)).unwrap();
    assert!(text.starts_with("# note\n[paths]\ntest_titles = ['x']\ngame_dir = "), "{text}");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "no temporary file is left");

    let back = set(&read, Folder::Game, None, none).unwrap();
    assert_eq!(back.game_from, Chosen::Default);
}

#[test]
fn a_folder_beside_the_program_is_written_relative() {
    let dir = tempfile::tempdir().unwrap();
    let next = set(&config(dir.path()), Folder::Game, Some(&dir.path().join("mine")), none).unwrap();
    assert_eq!(next.game(), dir.path().join("mine"));
    assert_eq!(std::fs::read_to_string(dir.path().join(layout::CONFIG)).unwrap(), "[paths]\ngame_dir = 'mine'\n");
}

#[test]
fn a_folder_the_environment_chose_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let env = |k: &str| (k == "ENGINEHOOK_GAME_DIR").then(|| OsString::from(r"D:\env"));
    let config = Config::load_from(dir.path(), Some(dir.path()), env).unwrap();
    let error = set(&config, Folder::Game, Some(Path::new(r"D:\x")), env).unwrap_err().to_string();
    assert!(error.contains("ENGINEHOOK_GAME_DIR"), "{error}");
    assert!(!dir.path().join(layout::CONFIG).exists());
}

#[test]
fn a_form_that_cannot_be_edited_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(layout::CONFIG);
    let text = "paths = { game_dir = 'D:\\Old' }\n";
    std::fs::write(&file, text).unwrap();
    let error = set(&config(dir.path()), Folder::Game, Some(Path::new(r"D:\x")), none).unwrap_err().to_string();
    assert!(error.contains("game_dir"), "{error}");
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
}

#[test]
fn folders_that_would_harm_are_refused_and_nothing_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let game = tempfile::tempdir().unwrap();
    let config = set(&config(dir.path()), Folder::Game, Some(game.path()), none).unwrap();
    let before = std::fs::read_to_string(dir.path().join(layout::CONFIG)).unwrap();
    let in_game = set(&config, Folder::Cache, Some(&game.path().join("cache")), none).unwrap_err().to_string();
    assert!(in_game.contains("game folder"), "{in_game}");
    // The data folder inside the cache: the cache may be deleted at any time.
    let cache = tempfile::tempdir().unwrap();
    let config = set(&config, Folder::Cache, Some(cache.path()), none).unwrap();
    let with_cache = std::fs::read_to_string(dir.path().join(layout::CONFIG)).unwrap();
    assert_ne!(before, with_cache);
    assert!(set(&config, Folder::Data, Some(&cache.path().join("data")), none).is_err());
    assert_eq!(std::fs::read_to_string(dir.path().join(layout::CONFIG)).unwrap(), with_cache);
}

/// A folder with the game in it.
fn with_game(dir: &Path) -> PathBuf {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join(layout::GAME_EXE), "MZ").unwrap();
    dir.to_path_buf()
}

/// The game folder comes later than the data folder that is in it: the choice
/// is kept, the data folder refused until another one is named.
#[test]
fn a_game_folder_picked_later_leaves_the_data_folder_to_be_chosen_anew() {
    let (dir, disk) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let game = disk.path().join("game");
    let first = set(&config(dir.path()), Folder::Data, Some(&game.join("mine")), none).unwrap();
    with_game(&game);
    let picked = set(&first, Folder::Game, Some(&game), none).unwrap();
    let found = crate::data_folder::in_game(&picked, &picked.game()).unwrap().unwrap();
    assert!(found.can_choose && found.folder == Folder::Data && found.text.contains("data_dir"), "{}", found.text);
    assert!(set(&picked, Folder::Data, Some(&game.join("other")), none).is_err());
    let next = set(&picked, Folder::Data, Some(&disk.path().join("mine")), none).unwrap();
    crate::data_folder::check_place(&next).unwrap();
    assert!(!game.join("mine").exists() && !disk.path().join("mine").exists(), "choosing makes no folder");
}

/// The settings file is beside the program: no choice is written there when
/// that is the game folder.
#[test]
fn a_program_in_the_game_folder_keeps_no_choice() {
    let (dir, other) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let game = with_game(&dir.path().join("game"));
    let config = config(&game);
    for (folder, to) in [(Folder::Game, game.as_path()), (Folder::Data, other.path())] {
        let error = set(&config, folder, Some(to), none).unwrap_err().to_string();
        assert!(error.contains("Move enginehook.exe"), "{error}");
    }
    assert_eq!(std::fs::read_dir(&game).unwrap().count(), 1);
}
