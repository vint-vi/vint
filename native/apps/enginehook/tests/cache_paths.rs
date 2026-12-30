// VINT, 2026-12-30. Exercise the renamed binary.
use std::{fs, process::Command};

#[cfg(windows)]
#[test]
fn a_play_error_before_tracing_is_saved_under_the_configured_home() {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("EngineHook 空 é");
    // In a folder of its own: the data folder may not be in the game's.
    let title = tmp.path().join("game").join("missing.exe");
    let output = Command::new(env!("CARGO_BIN_EXE_vint-native"))
        .current_dir(tmp.path())
        .arg("play")
        .arg(&title)
        .env("LOCALAPPDATA", tmp.path().join("AppData"))
        .env("USERPROFILE", tmp.path())
        .env("ENGINEHOOK_HOME", &home)
        .output()
        .unwrap();

    assert!(!output.status.success());
    let mut logs = fs::read_dir(home.join("logs")).unwrap();
    let log = logs.next().unwrap().unwrap().path();
    assert!(logs.next().is_none());
    assert!(log.file_name().unwrap().to_string_lossy().starts_with("enginehook-play-"));
    let contents = fs::read_to_string(&log).unwrap();
    assert!(contents.starts_with("# version="));
    // The folder's name stays out of both (docs/debugging.md, "Tokens in the logs").
    assert!(contents.contains("Error preparing to play: no <") && contents.contains("/missing.exe"), "{contents}");
    let name = log.file_name().unwrap().to_string_lossy();
    assert!(String::from_utf8_lossy(&output.stderr).contains(&format!("Log: <data>/logs/{name}")));
}
