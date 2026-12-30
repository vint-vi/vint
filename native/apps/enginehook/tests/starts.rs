// VINT, 2026-12-30. Exercise the renamed binary.
//! The measuring build leads entries of `ntdll.dll` elsewhere in its first
//! line, while the threads that load its libraries still run in them. A slip
//! there ends one start in several, so one start proves nothing.
#![cfg(all(windows, feature = "telemetry-memory"))]

use std::process::{Command, Stdio};

#[test]
fn every_start_reaches_its_end() {
    const STARTS: usize = 60;
    let data = std::env::temp_dir().join("enginehook-starts");
    std::fs::create_dir_all(&data).unwrap();
    let failed: Vec<_> = (0..STARTS)
        .filter_map(|at| {
            let mut program = Command::new(env!("CARGO_BIN_EXE_vint-native"));
            program.env("ENGINEHOOK_HOME", &data).arg("config");
            let end = program.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().unwrap();
            (!end.success()).then(|| format!("{at}: {end}"))
        })
        .collect();
    assert!(failed.is_empty(), "{} of {STARTS} starts failed: {failed:?}", failed.len());
}
