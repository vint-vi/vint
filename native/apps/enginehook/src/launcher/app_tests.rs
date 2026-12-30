use super::*;
use enginehook_settings::first_start::Found;
use enginehook_settings::model::{Field, FpsCap, Upscaler};

/// A launcher whose program is in `dir`.
fn app_in(dir: &Path) -> App {
    App::of(Ok(Config {
        data_dir: dir.join("data"),
        cache_dir: dir.join("data").join("cache"),
        file: dir.join(layout::CONFIG),
        program_dir: dir.to_path_buf(),
        ..Config::default()
    }))
}

#[test]
fn a_change_is_saved_at_once_in_the_file_the_game_reads() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path());
    let cap = Item::Setting(Field::FpsCap);
    app.step(cap, true);
    assert_eq!(app.notice, None);
    let saved = file::load(&dir.path().join("data").join(file::FILE_NAME)).unwrap();
    assert_eq!(saved.fps_cap, FpsCap::whole(75));
    app.choose(cap, cap.default_choice(&app).unwrap());
    assert_eq!(app.settings.as_ref().unwrap(), &app.defaults);
    assert_eq!(saved, Settings { fps_cap: FpsCap::whole(75), ..Settings::before_first_start() }, "the picture waits for the card's answer");
}

/// The launcher has not asked the card: it writes no upscaler of its own.
#[test]
fn only_a_choice_of_the_player_puts_an_upscaler_in_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data").join(file::FILE_NAME);
    let open = |field| file::load(&path).unwrap().undecided.has(field);
    let mut app = app_in(dir.path());
    app.step(Item::Setting(Field::Subtitles), true);
    assert!([Field::Internal, Field::Upscaler, Field::RenderScale, Field::Fsr4Model].into_iter().all(open));

    let row = Item::Setting(Field::Upscaler);
    let rockstar = row.choices(&app).iter().position(|name| name == Upscaler::Rockstar.label()).unwrap();
    app.choose(row, rockstar);
    app.load_settings();
    assert_eq!((app.settings.as_ref().unwrap().upscaler, open(Field::Upscaler), open(Field::Internal)), (Upscaler::Rockstar, false, true));
    app.step(Item::Setting(Field::Subtitles), true);
    assert_eq!((file::load(&path).unwrap().upscaler, open(Field::Upscaler)), (Upscaler::Rockstar, false), "another change keeps it");

    // A file the first start has decided stays as it is until a row is reset.
    let first = Settings::first_start(Some((2560, 1440)), Found::Lite);
    file::save(&path, &first).unwrap();
    app.load_settings();
    app.step(Item::Setting(Field::Subtitles), true);
    assert_eq!(file::load(&path).unwrap(), Settings { subtitles: !first.subtitles, ..first });
    assert!(row.changed(&app));
    app.reset(row);
    assert!(open(Field::Upscaler) && open(Field::Fsr4Model) && !open(Field::Internal) && !row.changed(&app));
}

#[test]
fn a_broken_settings_file_is_shown_and_only_replaced_when_asked() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data").join(file::FILE_NAME);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, "fps_cap = 61fps\n").unwrap();
    let mut app = app_in(dir.path());
    assert!(app.settings.as_ref().unwrap_err().contains("line 1"));
    app.step(Item::Setting(Field::Subtitles), true);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "fps_cap = 61fps\n");
    app.replace_settings();
    assert_eq!(file::load(&path).unwrap(), app.defaults);
    assert_eq!(std::fs::read_to_string(path.with_extension("ini.old1")).unwrap(), "fps_cap = 61fps\n");
}

#[test]
fn a_folder_from_the_environment_is_named_and_not_changed() {
    let mut app = App::for_test();
    let config = app.config.as_mut().unwrap();
    config.data_from = Chosen::Env("ENGINEHOOK_HOME");
    assert_eq!(app.folder_locked(Folder::Data).unwrap(), "Set by the environment variable ENGINEHOOK_HOME. Change it there");
    assert_eq!(app.folder_locked(Folder::Cache), None);
    app.set_folder(Folder::Data, Some(Path::new(r"D:\elsewhere")));
    assert!(app.notice.as_ref().is_some_and(|n| n.bad && n.text.contains("ENGINEHOOK_HOME")), "{:?}", app.notice);
}

#[test]
fn play_waits_for_a_valid_folder_and_a_readable_configuration() {
    let mut app = App::for_test();
    assert!(app.blocked().is_some(), "still checking");
    app.game = State::NoExecutable;
    assert!(app.blocked().unwrap().contains("Executable missing"));
    app.game = State::Found("1.0");
    assert_eq!(app.blocked(), None);
    let broken = App::of(Err(anyhow::anyhow!("parsing enginehook.toml: line 2")));
    assert!(broken.blocked().unwrap().contains("enginehook.toml"));
    assert!(broken.question().is_none());
}

#[test]
fn a_blocked_game_is_never_started() {
    let mut app = App::for_test();
    app.game = State::NotChosen;
    assert!(!app.start(Path::new("cmd.exe"), Kind::Play, || {}) && app.preparing.is_none());
}

/// The tests' own build may not start the game or the preparation.
#[test]
fn the_program_of_cargo_test_starts_nothing_and_says_so() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path());
    app.game = State::Found("1.0");
    for kind in [Kind::Play, Kind::Benchmark, Kind::Prepare, Kind::Clean] {
        assert!(!app.start(Path::new("cmd.exe"), kind, || {}));
        let notice = app.notice.take().unwrap();
        assert!(notice.bad && notice.text.contains("Run `cargo build`"), "{}", notice.text);
    }
    assert!(!dir.path().join("data").exists(), "nothing is written before the refusal");
}

#[test]
fn the_end_of_a_preparation_is_said_on_the_page_it_belongs_to() {
    let mut app = App::for_test();
    let mut end = |outcome| {
        app.preparing = Some(Session::pretend(None, outcome));
        assert!(app.follow().is_none());
        (app.preparing.is_some(), app.notice.take(), app.failure.take())
    };
    assert_eq!(end(None), (true, None, None), "it still works");
    let (_, stopped, failure) = end(Some(Outcome::Stopped));
    let stopped = stopped.unwrap();
    assert!(!stopped.bad && stopped.title == "Stopped" && stopped.text.contains("continues from there") && failure.is_none());
    assert!(end(Some(Outcome::Prepared)).1.is_some_and(|n| !n.bad && n.title == "Done"));
    let failure = Failure { during: child::During::Preparation, line: Some("a reason".into()), ..Failure::without_log() };
    let (preparing, notice, shown) = end(Some(Outcome::Failed(failure.clone())));
    assert_eq!((preparing, notice, shown), (false, None, Some(failure)));
}

#[test]
fn a_preparation_that_goes_on_in_another_process_is_no_failure() {
    let mut app = App::for_test();
    let failure = |line: String| Failure { during: child::During::Preparation, line: Some(line), ..Failure::without_log() };
    app.failure = Some(failure(format!("Error: {}: nearly all is new", crate::prewarm::NEW_DRIVER_CACHE)));
    assert!(app.goes_on() && app.failure.is_none());
    app.failure = Some(failure("Error: a reason".into()));
    assert!(!app.goes_on() && app.failure.is_some());
}

#[test]
fn old_shaders_are_deleted_once_and_play_waits_for_it() {
    let mut app = App::for_test();
    app.game = State::Found("1.0");
    assert!(app.delete_old_shaders().is_none(), "not measured");
    app.shaders.sets = Some(Ok(ShaderSets { current: 1, old: 2, old_list: false, old_bytes: 9 }));
    app.shaders.confirm = true;
    assert!(app.delete_old_shaders().is_some() && !app.shaders.confirm);
    assert!(app.delete_old_shaders().is_none(), "one at a time");
    assert!(app.blocked().unwrap().contains("old shaders"));
    app.old_shaders_deleted(Err("a reason".into()));
    assert!(app.blocked().is_none() && app.notice.unwrap().bad);
}

#[test]
fn a_first_start_is_shown_and_left_to_the_game_until_something_changes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data").join(file::FILE_NAME);
    let mut app = app_in(dir.path());
    assert!(app.first && app.settings.as_ref().unwrap() == &app.defaults);
    // What it starts with: not the crate's defaults.
    app.defaults.subtitles = !app.defaults.subtitles;
    app.settings = Ok(app.defaults.clone());
    let cap = Item::Setting(Field::FpsCap);
    app.choose(cap, cap.current(&app).unwrap());
    let subtitles = Item::Setting(Field::Subtitles);
    app.choose(subtitles, subtitles.default_choice(&app).unwrap());
    app.load_settings();
    assert!(app.first && !path.exists(), "looking and resetting write nothing");

    app.defaults.subtitles = !app.defaults.subtitles;
    app.settings = Ok(app.defaults.clone());
    let kept = app.defaults.subtitles;
    app.step(cap, true);
    let saved = file::load(&path).unwrap();
    assert_eq!((saved.fps_cap, saved.subtitles, app.first), (FpsCap::whole(75), kept, false), "the change on top of the first settings");
    app.step(subtitles, true);
    app.choose(subtitles, subtitles.default_choice(&app).unwrap());
    assert_eq!(app.settings.as_ref().unwrap().subtitles, kept, "back to the first start's value");
}

#[test]
fn skip_intro_is_off_until_chosen_and_then_reaches_the_title() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path());
    let item = Item::SkipIntro;
    assert_eq!(item.switch(&app), Some(false));
    assert!(app.pads.title_args().is_empty(), "nothing is passed by default");
    app.step(item, true);
    assert_eq!((item.switch(&app), app.notice.take()), (Some(true), None));
    app.load_settings();
    assert_eq!(app.pads.title_args(), ["-skipToIIS"], "kept in the file");
    assert!(app.pads.for_the_game().is_empty(), "no environment variable");
    app.choose(item, item.default_choice(&app).unwrap());
    assert!(app.pads.title_args().is_empty());
}

#[test]
fn a_benchmark_that_ended_shows_its_new_result_or_says_there_is_none() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = app_in(dir.path());
    let results = Folders::of(&app.config.as_ref().unwrap().data_dir).results;
    std::fs::create_dir_all(&results).unwrap();
    let old = results.join("enginehook-benchmark-20261227-100000.txt");
    std::fs::write(&old, "EngineHook benchmark\nAverage 60.0 fps\nNative\nNo cap\n\nmore\n").unwrap();
    std::fs::write(results.join("notes.txt"), "mine").unwrap();
    let before = app.newest_result();
    assert_eq!(before.as_ref(), Some(&old));
    app.benchmark_ended(before.clone());
    let notice = app.notice.take().unwrap();
    assert!(app.result.is_none() && !notice.bad && notice.title == "Benchmark stopped", "the old one is not shown as new");

    let new = results.join("enginehook-benchmark-20261227-110000.txt");
    std::fs::write(&new, "EngineHook benchmark\nNot valid: a pause\nAverage 9 fps\nNative\nNo cap\n").unwrap();
    app.benchmark_ended(before);
    let result = app.result.unwrap();
    assert_eq!((result.file, result.valid, result.lines.as_str()), (new, false, "Not valid: a pause\nAverage 9 fps\nNative"));
    assert!(app.notice.is_none());
}

/// A program in `dir` whose data folder is in the game folder `game`.
fn misplaced_in(dir: &Path, game: &Path) -> App {
    std::fs::create_dir_all(game).unwrap();
    std::fs::write(game.join(layout::GAME_EXE), "MZ").unwrap();
    std::fs::write(dir.join(layout::CONFIG), format!("[paths]\ngame_dir = '{0}'\ndata_dir = '{0}\\data'\n", game.display())).unwrap();
    App::of(Ok(Config {
        game_dir: Some(game.to_path_buf()),
        game_from: Chosen::File("game_dir"),
        data_dir: game.join("data"),
        data_from: Chosen::File("data_dir"),
        cache_dir: game.join("data").join("cache"),
        file: dir.join(layout::CONFIG),
        program_dir: dir.to_path_buf(),
        ..Config::default()
    }))
}

#[test]
fn a_data_folder_in_the_game_folder_stops_everything_until_another_is_chosen() {
    let dir = tempfile::tempdir().unwrap();
    let game = dir.path().join("Mine");
    let mut app = misplaced_in(dir.path(), &game);
    app.game = State::Found("1.0");
    let settings = game.join("data").join(file::FILE_NAME);
    std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
    std::fs::write(&settings, "fps_cap = 61fps\n").unwrap();
    app.load_settings();
    assert_eq!(app.misplaced.as_ref().unwrap().choose, Some(Folder::Data));
    assert!(app.blocked().unwrap().contains("data folder"));
    assert!(!app.start(Path::new("cmd.exe"), Kind::Play, || {}));
    app.replace_settings();
    app.choose(Item::SkipIntro, 1);
    app.set_key(Action::Y, Some(5));
    app.shaders.sets = Some(Ok(ShaderSets { current: 1, old: 2, old_list: false, old_bytes: 9 }));
    assert!(app.delete_old_shaders().is_none() && app.notice.take().is_some_and(|n| n.bad));
    let files: Vec<_> = std::fs::read_dir(game.join("data")).unwrap().flatten().map(|e| e.path()).collect();
    assert_eq!(files, [settings.clone()], "nothing is written, renamed or deleted");
    assert_eq!(std::fs::read_to_string(&settings).unwrap(), "fps_cap = 61fps\n");

    // VINT, 2026-12-30. A different spelling of the Windows game folder stays blocked.
    #[cfg(windows)]
    {
        app.set_folder(Folder::Data, Some(&dir.path().join("mine")));
        assert!(app.misplaced.is_some() && app.notice.as_ref().is_some_and(|n| n.bad));
        assert_eq!(std::fs::read_to_string(&settings).unwrap(), "fps_cap = 61fps\n");
    }
    app.set_folder(Folder::Data, Some(&dir.path().join("separate")));
    assert!(app.misplaced.is_none() && app.notice.as_ref().is_some_and(|n| !n.bad && n.text.contains("Nothing was moved")), "{:?}", app.notice);
    app.game = State::Found("1.0");
    assert_eq!(app.blocked(), None);
    assert!(settings.exists());
}
