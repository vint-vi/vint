// VINT, 2026-12-30. Exercise the renamed binary.
//! The program's folders from outside: the built executable, in temporary
//! program folders, with temporary `%LOCALAPPDATA%` and `%USERPROFILE%`.
#![cfg(windows)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

struct Pc {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    program: PathBuf,
}

impl Pc {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("PC 空 é");
        let program = root.join("Engine Hook");
        fs::create_dir_all(&program).unwrap();
        let built = Path::new(env!("CARGO_BIN_EXE_vint-native"));
        let exe = program.join("enginehook.exe");
        if fs::hard_link(built, &exe).is_err() {
            fs::copy(built, &exe).unwrap();
        }
        Pc { _tmp: tmp, root, program }
    }

    fn run(&self, exe: &Path, args: &[&str]) -> Output {
        let mut command = Command::new(exe);
        for (name, _) in std::env::vars_os().filter(|(name, _)| name.to_string_lossy().starts_with("ENGINEHOOK_")) {
            command.env_remove(name);
        }
        command
            .args(args)
            .current_dir(&self.root)
            .env("LOCALAPPDATA", self.root.join("User/AppData/Local"))
            .env("USERPROFILE", self.root.join("User"))
            .stdin(Stdio::null())
            .output()
            .unwrap()
    }

    fn start(&self, args: &[&str]) -> Output {
        self.run(&self.program.join("enginehook.exe"), args)
    }
}

fn text(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned() + &String::from_utf8_lossy(&output.stderr)
}

#[test]
fn a_start_without_a_game_says_so_and_logs_beside_the_program() {
    let pc = Pc::new();
    let output = pc.start(&["play"]);
    let said = text(&output);
    assert!(!output.status.success());
    assert!(said.contains("game_scarlett_master.exe") && said.contains("complete copy"), "{said}");
    let logs: Vec<_> = fs::read_dir(pc.program.join("data/logs")).unwrap().flatten().collect();
    assert_eq!(logs.len(), 1);
    assert!(fs::read_to_string(logs[0].path()).unwrap().contains("complete copy"));
    assert!(!pc.root.join("User").exists(), "nothing under AppData");
}

#[test]
fn a_build_keeps_its_files_out_of_the_build_folder() {
    let pc = Pc::new();
    let built = Path::new(env!("CARGO_BIN_EXE_vint-native"));
    let output = pc.run(built, &["config"]);
    let said = text(&output);
    assert!(output.status.success() && said.contains("EngineHook-play"), "{said}");
    assert!(!built.with_file_name("data").exists());
}

#[test]
fn the_settings_file_beside_the_program_names_other_places() {
    let pc = Pc::new();
    fs::write(pc.program.join("enginehook.toml"), "[paths]\ndata_dir = '../other data'\ngame_dir = '../dump'\n").unwrap();
    let said = text(&pc.start(&["config"]));
    assert!(said.contains("`data_dir` in enginehook.toml") && said.contains("`game_dir` in enginehook.toml"), "{said}");
    let said = text(&pc.start(&["play"]));
    assert!(said.contains("dump"), "{said}");
    assert!(pc.root.join("other data/logs").is_dir() && !pc.program.join("data").exists());
}
