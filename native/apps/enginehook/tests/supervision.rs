//! VINT, 2026-12-30. Exercise the public CLI before any title or device opens.
#![cfg(windows)]

use std::process::Command;

#[test]
fn unknown_title_is_refused_before_any_output_folder_or_child_is_created() {
    let tmp = tempfile::tempdir().unwrap();
    let game = tmp.path().join("game");
    std::fs::create_dir(&game).unwrap();
    let exe = game.join("game_scarlett_master.exe");
    std::fs::write(&exe, b"not a supported title").unwrap();
    let data = tmp.path().join("data");
    let cache = tmp.path().join("cache");
    for action in ["status", "prewarm", "play", "benchmark"] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_vint-native"));
        for (name, _) in std::env::vars_os().filter(|(name, _)| name.to_string_lossy().starts_with("ENGINEHOOK_")) {
            command.env_remove(name);
        }
        let output = command.current_dir(tmp.path()).env("ENGINEHOOK_HOME", &data).env("ENGINEHOOK_CACHE_DIR", &cache)
            .env("ENGINEHOOK_GAME_DIR", &game).arg(action).arg(&exe).arg("--progress-json").output().unwrap();
        assert!(!output.status.success(), "{action}");
        let line = String::from_utf8(output.stdout).unwrap();
        assert_eq!(line.lines().count(), 1, "{action} {line}");
        assert!(line.starts_with("{\"type\":\"error\""), "{action} {line}");
        assert!(line.contains("doesn't support this version"), "{action} {line}");
        assert!(!data.exists() && !cache.exists(), "{action}");
        assert_eq!(std::fs::read_dir(&game).unwrap().count(), 1);
    }
}
