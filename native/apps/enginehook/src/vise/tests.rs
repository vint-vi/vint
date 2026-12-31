// VINT, 2026-12-30. No game, input hooks or GPU needed.
use super::*;
use clap::Parser;
mod watcher;

#[test]
fn pinned_sites_are_still_the_reviewed_layout() {
    assert_eq!(SITE_HASH, REVIEWED);
    assert_eq!(SITES.len(), 1061);
    assert!(SITES.iter().any(|&(at, _, tab)| at == SETTINGS && tab));
    check_sites().unwrap();
}

#[test]
fn bundled_selections_exclude_arbitrary_files() {
    for (mode, menu, kerosene) in [
        (Mode::Both, true, true),
        (Mode::Kerosene, false, true),
        (Mode::Menu, true, false),
    ] {
        let files = mode.files();
        assert_eq!(files.contains(&MENU), menu);
        assert_eq!(files.contains(&KEROSENE), kerosene);
        assert!(files.contains(&CORE[0]));
    }
    for name in [
        "plugins/untrusted.asi",
        "plugins/Kerosene/a.dll",
        "profiles/extra.json",
        "mods/new.exe",
        "games/another.luau",
    ] {
        assert!(!allowed_data(name));
    }
    assert!(allowed_data("plugins/Kerosene/settings.ini"));
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("vise.ini");
    fs::write(&file, INI).unwrap();
    let hash = blake3::hash(INI).to_hex();
    let lock = pinned(&file, &hash).unwrap();
    assert!(fs::write(&file, b"changed").is_err());
    drop(lock);
    fs::write(&file, b"changed").unwrap();
    assert!(pinned(&file, &hash).is_err());
}

#[test]
fn both_plugins_must_match_the_active_image() {
    let mut state = Status {
        state: 1,
        size: size_of::<Status>() as u32,
        ..Default::default()
    };
    assert!(!state.accepted(1, 2, 0).unwrap());
    state.state = 2;
    state.base = 1;
    state.loaded = 1;
    assert!(state.accepted(1, 1, 0).unwrap());
    assert!(state.accepted(1, 2, 0).is_err());
    state.loaded = 2;
    assert!(state.accepted(1, 2, 0).unwrap());
    assert!(state.accepted(2, 2, 0).is_err());
    // A plugin count alone never proves that VISE started discovery.
    assert!(state.accepted(1, 2, 1).is_err());
    state.luau_watch_active = 1;
    assert!(state.accepted(1, 2, 1).unwrap());
    assert!(state.accepted(1, 2, 0).is_err());
    state.size = 24;
    assert!(state.accepted(1, 2, 1).is_err());
    state.size = size_of::<Status>() as u32;
    state.luau_watch_active = 0;
    state.failed = 1;
    assert!(state.accepted(1, 2, 0).is_err());
    state.state = 3;
    assert!(state.accepted(1, 1, 0).is_err());
}

#[test]
fn only_play_accepts_reviewed_menu_modes() {
    let read = |args: &[&str]| {
        crate::Cli::try_parse_from(["vint-native"].into_iter().chain(args.iter().copied()))
    };
    for mode in [Mode::Menu, Mode::Kerosene, Mode::Both] {
        let crate::Command::Play(play) =
            read(&["play", "--progress-json", "--vint-vise", mode.key()])
                .unwrap()
                .command
        else {
            panic!()
        };
        assert_eq!(play.vint_vise, Some(mode));
    }
    let key = format!("custom-{}", "a".repeat(64));
    assert!(read(&["play", "--vint-vise", &key]).is_ok());
    assert!(read(&["play", "--vint-vise", "custom-../bad"]).is_err());
    assert!(read(&["play", "--vint-vise", "unreviewed"]).is_err());
    assert!(read(&["play", "--no-mods", "--vint-vise", "menu"]).is_err());
    assert!(read(&["prewarm", "game.exe", "--vint-vise", "menu"]).is_err());
    let crate::Command::Play(play) = read(&["play", "--", "--vint-vise", "both"])
        .unwrap()
        .command
    else {
        panic!()
    };
    assert!(play.vint_vise.is_none());
}

// Run after tools/test-vise.ps1 with the three isolated launcher trees.
// Resolving the actual DLL's exports needs no mapped game or guest code.
#[test]
#[ignore = "needs the desktop launcher's isolated VISE fixtures"]
fn staged_core_matches_the_launcher_and_exports_the_host_abi() {
    let dir = PathBuf::from(
        std::env::var_os("ENGINEHOOK_HOME").expect("set ENGINEHOOK_HOME to native-data"),
    );
    for mode in [Mode::Menu, Mode::Kerosene, Mode::Both] {
        validate(&dir, mode).unwrap();
    }
    let mut snapshots = 0;
    let mut with_scripts = 0;
    for entry in fs::read_dir(dir.join("vise")).unwrap() {
        let key = entry.unwrap().file_name().into_string().unwrap();
        if key.starts_with("custom-") {
            let mode = key.parse::<Mode>().unwrap();
            let chosen = validate(&dir, mode).unwrap();
            assert!(chosen.plugins > 0);
            if chosen.scripts > 0 {
                if with_scripts == 0 {
                    watcher::exercise(&chosen);
                }
                with_scripts += 1;
                let path = chosen.root.join("selected/scripts/sample.luau");
                assert!(File::options().write(true).open(path).is_err());
            }
            snapshots += 1;
        }
    }
    assert!(
        with_scripts > 0 && with_scripts < snapshots,
        "stage the custom fixture with tools/test-vise.ps1"
    );
    let bundle = validate(&dir, Mode::Both).unwrap();
    let core = Core::open(&bundle).unwrap();
    let mut status = Status {
        size: size_of::<Status>() as u32,
        ..Default::default()
    };
    // SAFETY: query just the public status prefix of the pinned, idle DLL.
    assert_eq!(unsafe { (core.status)(&mut status) }, 1);
    assert_eq!((status.size, status.luau_watch_active), (40, 0));
    assert_eq!(
        (status.state, status.loaded, status.failed, status.base),
        (0, 0, 0, 0)
    );
}
