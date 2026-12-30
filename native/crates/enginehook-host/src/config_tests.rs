use super::*;
use std::ffi::OsString;

/// The configuration of a program in `dir`, started there.
fn load(dir: &Path, env: impl Fn(&str) -> Option<OsString>) -> Result<Config> {
    Config::load_from(dir, Some(dir), env)
}

fn resolve(file: FilePaths, env: impl Fn(&str) -> Option<OsString>) -> Result<Config> {
    let program = std::env::temp_dir().join("enginehook-config-tests");
    Config::resolve(file, None, program.join(layout::CONFIG), &program, env)
}

#[test]
fn default_config_path_cannot_be_a_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("enginehook.toml");
    std::fs::create_dir(&path).unwrap();

    let error = load(tmp.path(), |_| None).unwrap_err().to_string();
    assert!(error.contains("enginehook.toml"), "{error}");
    assert!(error.contains("not a regular file"), "{error}");
}

#[test]
fn explicit_config_path_cannot_be_a_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("custom.toml");
    std::fs::create_dir(&path).unwrap();
    let env = |k: &str| (k == "ENGINEHOOK_CONFIG").then(|| path.clone().into_os_string());

    let error = load(tmp.path(), env)
        .unwrap_err()
        .to_string();
    assert!(error.contains("custom.toml"), "{error}");
    assert!(error.contains("not a regular file"), "{error}");
}

#[test]
fn missing_default_config_is_optional() {
    let tmp = tempfile::tempdir().unwrap();
    let cfg = load(tmp.path(), |_| None).unwrap();
    assert!(cfg.source.is_none());
}

#[test]
fn missing_explicit_config_does_not_fall_back_to_default() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("custom.toml");
    let default = tmp.path().join("enginehook.toml");
    std::fs::write(&default, "[paths]\n").unwrap();
    let env = |k: &str| (k == "ENGINEHOOK_CONFIG").then(|| path.clone().into_os_string());

    let error = load(tmp.path(), env).unwrap_err().to_string();
    assert!(
        error.contains("ENGINEHOOK_CONFIG") && error.contains("custom.toml"),
        "{error}"
    );
    assert!(error.contains("does not exist"), "{error}");
}

#[cfg(unix)]
#[test]
fn default_config_can_link_to_a_regular_file() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("enginehook.toml");
    std::fs::write(
        tmp.path().join("shared.toml"),
        "[paths]\ngame_dir = 'my-game'\n",
    )
    .unwrap();
    std::os::unix::fs::symlink("shared.toml", &path).unwrap();

    let cfg = load(tmp.path(), |_| None).unwrap();
    assert_eq!(cfg.source, Some(path));
    assert_eq!(cfg.game_dir, Some(tmp.path().join("my-game")));
}

#[cfg(unix)]
#[test]
fn dangling_default_config_link_is_not_treated_as_missing() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("enginehook.toml");
    std::os::unix::fs::symlink("missing.toml", &path).unwrap();

    let error = load(tmp.path(), |_| None).unwrap_err().to_string();
    assert!(
        error.contains("resolving") && error.contains("enginehook.toml"),
        "{error}"
    );
}

#[test]
fn environment_overrides_file() {
    let file = FilePaths {
        game_dir: Some("from-file".into()),
        cache_dir: Some("cache-from-file".into()),
        ..Default::default()
    };
    let env = |k: &str| (k == "ENGINEHOOK_GAME_DIR").then(|| OsString::from("from-env"));
    let cfg = resolve(file, env).unwrap();
    assert_eq!(cfg.game_dir.unwrap(), std::path::absolute("from-env").unwrap());
    assert_eq!(cfg.cache_dir, PathBuf::from("cache-from-file"));
}

#[test]
fn empty_env_values_are_ignored() {
    let file = FilePaths {
        game_dir: Some("from-file".into()),
        ..Default::default()
    };
    let env = |k: &str| (k == "ENGINEHOOK_GAME_DIR").then(OsString::new);
    let cfg = resolve(file, env).unwrap();
    assert_eq!(cfg.game_dir.unwrap(), PathBuf::from("from-file"));
}

#[test]
fn empty_test_titles_env_is_ignored() {
    let file = FilePaths {
        test_titles: vec!["from-file".into()],
        ..Default::default()
    };
    let env = |k: &str| (k == "ENGINEHOOK_TEST_TITLES").then(OsString::new);
    let cfg = resolve(file, env).unwrap();
    assert_eq!(cfg.test_titles, vec![PathBuf::from("from-file")]);
}

#[test]
fn test_titles_env_splits_paths() {
    let value = std::env::join_paths(["first", "second"]).unwrap();
    let file = FilePaths::default();
    let env = |k: &str| (k == "ENGINEHOOK_TEST_TITLES").then(|| value.clone());
    let cfg = resolve(file, env).unwrap();
    assert_eq!(
        cfg.test_titles,
        vec![PathBuf::from("first"), PathBuf::from("second")]
    );
}

#[test]
fn empty_config_env_is_ignored() {
    let empty = |k: &str| (k == "ENGINEHOOK_CONFIG").then(OsString::new);
    assert_eq!(explicit_config_path(empty), None);
    let set = |k: &str| (k == "ENGINEHOOK_CONFIG").then(|| OsString::from("custom.toml"));
    assert_eq!(
        explicit_config_path(set),
        Some(PathBuf::from("custom.toml"))
    );
}

#[test]
fn example_config_parses() {
    let text = include_str!("../../../enginehook.example.toml");
    let parsed: FileConfig = toml::from_str(text).unwrap();
    assert!(parsed.paths.game_dir.is_some());
}

#[test]
fn cache_inside_repo_is_refused() {
    let inside = Path::new(env!("CARGO_MANIFEST_DIR")).join("cache");
    let cfg = Config {
        cache_dir: inside,
        ..Default::default()
    };
    assert!(cfg.cache_subdir("x").is_err());
}

#[test]
fn data_inside_repo_is_refused() {
    let inside = Path::new(env!("CARGO_MANIFEST_DIR")).join("data");
    let cfg = Config {
        data_dir: inside,
        ..Default::default()
    };
    assert!(cfg.data_subdir("x").is_err());
}

fn resolve_dirs(cache: &Path, data: &Path) -> Result<Config> {
    let file = FilePaths {
        cache_dir: Some(cache.to_path_buf()),
        data_dir: Some(data.to_path_buf()),
        ..Default::default()
    };
    resolve(file, |_| None)
}

#[test]
fn data_dir_equal_to_cache_dir_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    assert!(resolve_dirs(tmp.path(), tmp.path()).is_err());
}

#[test]
fn data_dir_inside_cache_dir_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("cache");
    assert!(resolve_dirs(&cache, &cache.join("data")).is_err());
    assert!(resolve_dirs(&cache, &cache.join("a/../data")).is_err());
}

#[test]
fn sibling_with_similar_prefix_and_cache_inside_data_are_allowed() {
    let tmp = tempfile::tempdir().unwrap();
    let cache = tmp.path().join("cache");
    assert!(resolve_dirs(&cache, &tmp.path().join("cache-old")).is_ok());
    let data = tmp.path().join("data");
    assert!(resolve_dirs(&data.join("cache"), &data).is_ok());
}

#[test]
fn everything_is_beside_the_program_by_default() {
    let tmp = tempfile::tempdir().unwrap();
    let program = tmp.path().join("Engine Hook 空 é");
    std::fs::create_dir_all(&program).unwrap();
    let cfg = Config::load_from(&program, Some(tmp.path()), |_| None).unwrap();
    assert_eq!(cfg.data_dir, program.join("data"));
    assert_eq!(cfg.cache_dir, program.join("data").join("cache"));
    assert_eq!(cfg.game(), program.join("game"));
    assert_eq!(cfg.file, program.join("enginehook.toml"));
    assert_eq!([&cfg.data_from, &cfg.cache_from, &cfg.game_from], [&Chosen::Default; 3]);
}

#[test]
fn a_variable_wins_over_the_file_and_the_file_over_the_default() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::write(tmp.path().join("enginehook.toml"), "[paths]\ndata_dir = 'my data'\ncache_dir = ''\ngame_dir = '../dump'\n").unwrap();
    let cfg = load(tmp.path(), |_| None).unwrap();
    assert_eq!((cfg.data_dir.clone(), cfg.data_from.clone()), (tmp.path().join("my data"), Chosen::File("data_dir")));
    assert_eq!((cfg.cache_dir.clone(), cfg.cache_from.clone()), (cfg.data_dir.join("cache"), Chosen::Default), "an empty value is not set");
    assert_eq!((cfg.game(), cfg.game_from.clone()), (tmp.path().join("../dump"), Chosen::File("game_dir")));

    let elsewhere = tmp.path().join("elsewhere");
    let env = |k: &str| {
        let name = match k {
            "ENGINEHOOK_HOME" => "home",
            "ENGINEHOOK_CACHE_DIR" => "fast",
            "ENGINEHOOK_GAME_DIR" => "game",
            _ => return None,
        };
        Some(elsewhere.join(name).into_os_string())
    };
    let cfg = load(tmp.path(), env).unwrap();
    assert_eq!((cfg.data_dir, cfg.data_from), (elsewhere.join("home"), Chosen::Env("ENGINEHOOK_HOME")));
    assert_eq!((cfg.cache_dir, cfg.cache_from), (elsewhere.join("fast"), Chosen::Env("ENGINEHOOK_CACHE_DIR")));
    assert_eq!((cfg.game_dir, cfg.game_from), (Some(elsewhere.join("game")), Chosen::Env("ENGINEHOOK_GAME_DIR")));
}

#[test]
fn a_settings_file_left_in_the_current_folder_is_a_stop() {
    let tmp = tempfile::tempdir().unwrap();
    let program = tmp.path().join("program");
    std::fs::create_dir_all(&program).unwrap();
    std::fs::write(tmp.path().join("enginehook.toml"), "[paths]\ncache_dir = 'big'\n").unwrap();
    let error = Config::load_from(&program, Some(tmp.path()), |_| None).unwrap_err().to_string();
    assert!(error.contains("is not read") && error.contains("ENGINEHOOK_CONFIG"), "{error}");
}

#[test]
fn the_retired_variable_is_a_stop() {
    let tmp = tempfile::tempdir().unwrap();
    let error = load(tmp.path(), |k| (k == "ENGINEHOOK_DATA_DIR").then(|| "x".into())).unwrap_err().to_string();
    assert!(error.contains("ENGINEHOOK_HOME"), "{error}");
}

#[test]
fn a_missing_game_says_what_is_expected_and_where() {
    let tmp = tempfile::tempdir().unwrap();
    let cfg = load(tmp.path(), |_| None).unwrap();
    let error = cfg.game_exe().unwrap_err().to_string();
    for part in [layout::GAME_EXE, "game_dir", "complete copy", &tmp.path().join("game").display().to_string()] {
        assert!(error.contains(part), "{part}: {error}");
    }
    std::fs::create_dir(tmp.path().join("game")).unwrap();
    std::fs::write(tmp.path().join("game").join(layout::GAME_EXE), "").unwrap();
    assert_eq!(cfg.game_exe().unwrap(), tmp.path().join("game").join(layout::GAME_EXE));
}

#[test]
fn the_shader_passes_are_read_as_they_are_named() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("enginehook.toml");
    std::fs::write(&path, "[shaders.savings]\nabove = false\nneighbours = true\n").unwrap();
    let read = load(tmp.path(), |_| None).unwrap().shader_savings;
    assert_eq!(read, BTreeMap::from([("above".to_owned(), false), ("neighbours".to_owned(), true)]));
    std::fs::write(&path, "[shaders]\nabove = false\n").unwrap();
    assert!(load(tmp.path(), |_| None).is_err(), "a pass outside its table");
}

#[test]
fn the_gpu_events_are_off_unless_the_file_asks() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("enginehook.toml");
    let read = |text: &str| {
        std::fs::write(&path, text).unwrap();
        load(tmp.path(), |_| None).map(|config| config.gpu_events)
    };
    assert!(!read("").unwrap() && !read("[diagnostics]\n").unwrap());
    assert!(read("[diagnostics]\ngpu_events = true\n").unwrap());
    assert!(read("[diagnostics]\ngpu_event = true\n").is_err(), "a name that is none");
}

#[test]
fn the_gpu_validation_is_off_unless_the_file_asks() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("enginehook.toml");
    let read = |text: &str| {
        std::fs::write(&path, text).unwrap();
        load(tmp.path(), |_| None).map(|config| (config.gpu_events, config.gpu_validation)).unwrap()
    };
    assert_eq!(read("[diagnostics]\n"), (false, false));
    assert_eq!(read("[diagnostics]\ngpu_validation = true\n"), (false, true));
}
