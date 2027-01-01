use std::path::Path;

use enginehook_adapter::benchmark::Flown;
use enginehook_d3d12::present::late::PresentedFrame;
use enginehook_host::layout;
use enginehook_settings::model::{FpsCap, PresentMode, Settings, Upscaler};

use super::figures::Figures;
use super::folder::Folders;
use super::report::{self, Pc, Summary, card, changed, text};

fn frames(times: &[(usize, u32)]) -> Vec<PresentedFrame> {
    let frame = |us| PresentedFrame { us, ..PresentedFrame::default() };
    times.iter().flat_map(|&(count, us)| vec![frame(us); count]).collect()
}

#[test]
fn the_lows_are_the_mean_of_the_slowest_frames() {
    // 1000 frames: 990 of 10 ms, nine of 20, one of 40.
    let f = Figures::of(&frames(&[(500, 10_000), (9, 20_000), (1, 40_000), (490, 10_000)])).unwrap();
    assert_eq!((f.frames, f.worst_ms), (1000, 40.0));
    assert!((f.seconds - 10.12).abs() < 1e-9 && (f.average - 1000.0 / 10.12).abs() < 1e-9);
    assert!((f.low_1.unwrap() - 1000.0 / 22.0).abs() < 1e-9, "ten frames, 220 ms");
    assert!((f.low_01.unwrap() - 25.0).abs() < 1e-9, "the slowest alone");
    assert!((f.percentile_99.unwrap() - 100.0).abs() < 1e-9, "990 frames took 10 ms");
}

#[test]
fn too_few_frames_give_no_low() {
    let f = Figures::of(&frames(&[(999, 10_000)])).unwrap();
    assert!(f.low_1.is_some() && f.low_01.is_none());
    let f = Figures::of(&frames(&[(99, 10_000)])).unwrap();
    assert!(f.low_1.is_none() && f.percentile_99.is_none());
    assert!(Figures::of(&[]).is_none() && Figures::of(&frames(&[(3, 0)])).is_none());
}

#[test]
fn what_held_the_frames_is_counted() {
    let mut list = frames(&[(4, 10_000)]);
    (list[0].gpu_behind, list[1].compiling, list[1].over_budget) = (true, true, true);
    let f = Figures::of(&list).unwrap();
    assert_eq!((f.gpu_behind, f.compiling, f.over_budget), (25.0, 1, 1));
}

fn pc() -> Pc {
    Pc { card: "A card".into(), driver: "1.2.3.4".into(), windows: "10.0.1".into(), build: "1.0 (standard, abc)".into(), limits: None }
}

fn result(flown: &Flown, settings: &Settings, changed: bool) -> Summary {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join(report::file_name("20261227-120000"));
    std::fs::write(&file, text(flown, settings, changed, &pc())).unwrap();
    assert_eq!(report::newest(dir.path()).as_ref(), Some(&file));
    Summary::read(file).unwrap()
}

#[test]
fn the_first_lines_say_the_figures_the_upscaling_and_the_limits() {
    let flown = Flown { frames: frames(&[(1000, 10_000)]), ..Flown::default() };
    let scaled = Settings { upscaler: Upscaler::Temporal, render_scale: 67, fps_cap: FpsCap::whole(120), present: PresentMode::Vsync, ..Settings::default() };
    let shown = result(&flown, &scaled, false);
    let lines: Vec<&str> = shown.lines.lines().collect();
    assert!(shown.valid && lines[0].starts_with("Average 100.0 fps   1 % low 100.0 fps   0.1 % low 100.0 fps"), "{lines:?}");
    let ((rw, rh), (ow, oh)) = (scaled.render_size(), scaled.output_size());
    assert!(lines[1].starts_with("UPSCALED with FSR 4") && lines[1].contains(&format!("rendered at {rw}x{rh}, shown at {ow}x{oh}")), "{lines:?}");
    assert!(lines[2].contains("frame cap 120 fps and V-sync"), "{lines:?}");
    for part in ["A card", "1.2.3.4", "1.0 (standard, abc)", "RT sun quality", "route 1", "1000 frames"] {
        assert!(shown.text.contains(part), "{part} in {}", shown.text);
    }
    let native = Settings { upscaler: Upscaler::Native, fps_cap: FpsCap::Uncapped, present: PresentMode::TearingVrr, ..Settings::default() };
    let shown = result(&flown, &native, false);
    assert!(shown.lines.contains("native: no upscaling") && shown.lines.contains("No frame cap") && !shown.text.contains("UPSCALED"));
    let chilled = Pc { limits: Some("Radeon Chill 60 to 144 fps".into()), ..pc() };
    let shown = text(&flown, &native, false, &chilled);
    assert!(shown.contains("\nNo frame cap, no V-sync, but the driver's panel is set to Radeon Chill 60 to 144 fps\n"), "{shown}");
}

#[test]
fn a_spoiled_run_says_so_first() {
    let flown = Flown { frames: frames(&[(1000, 10_000)]), spoiled: Some("the game was paused"), file_waits: 0 };
    let shown = result(&flown, &Settings::default(), false);
    assert!(!shown.valid && shown.lines.starts_with("Not valid: the game was paused"));
    let flown = Flown { spoiled: None, ..flown };
    assert!(result(&flown, &Settings::default(), true).lines.contains("the settings were changed"));
    assert!(!result(&Flown::default(), &Settings::default(), false).valid, "no frame");
}

#[test]
fn only_the_picture_counts_as_a_change() {
    let from = Settings::default();
    assert!(!changed(&from, &Settings { overlay_scale: 3, ..from.clone() }));
    assert!(changed(&from, &Settings { fps_cap: FpsCap::Uncapped, ..from.clone() }));
}

#[test]
fn the_card_is_read_from_the_start_line() {
    let read = card("\"AMD Radeon RX 9070 XT\" id=1002:7550 driver version=32.0.1.2");
    assert_eq!(read, ("AMD Radeon RX 9070 XT".to_owned(), "32.0.1.2".to_owned()));
    assert_eq!(card(""), ("unknown".to_owned(), "unknown".to_owned()));
}

fn put(folder: &Path, name: &str, text: &str) {
    std::fs::create_dir_all(folder.join(name).parent().unwrap()).unwrap();
    std::fs::write(folder.join(name), text).unwrap();
}

#[test]
fn a_run_starts_without_a_save_and_the_players_files_stay() {
    use enginehook_contract::privacy::write_new_file;

    let data = tempfile::tempdir().unwrap();
    let player = data.path();
    let ini = enginehook_settings::file::FILE_NAME;
    put(player, ini, "fps_cap = 60\n");
    put(player, "saves/1/storage/save", "mine");
    let folders = Folders::of(player);
    put(&folders.run, "saves/1/storage/save", "the last run's");
    put(&folders.run, ini, "fps_cap = 30\n");
    put(&folders.run, layout::KEYS, "the last run's");
    put(&folders.logs(), "a.log", "kept");
    let held = folders.make_ready(player).unwrap();
    let read = |path: std::path::PathBuf| std::fs::read_to_string(path).unwrap();
    assert_eq!(read(folders.run.join(ini)), "fps_cap = 60\n");
    assert!(!folders.run.join("saves").exists() && !folders.run.join(layout::KEYS).exists());
    assert_eq!(read(folders.logs().join("a.log")), "kept");
    assert_eq!(read(player.join("saves/1/storage/save")), "mine");
    assert_eq!(read(player.join(ini)), "fps_cap = 60\n");
    assert!(std::fs::rename(&folders.run, player.join("moved")).is_err());
    for folder in [&folders.run, &folders.logs(), &folders.results] {
        let state = folder.join("state");
        enginehook_contract::durable::save(&state, b"first").unwrap();
        enginehook_contract::durable::save(&state, b"updated").unwrap();
        assert_eq!(read(state), "updated");
    }
    let report = folders.results.join("flight.txt");
    write_new_file(&report, "complete").unwrap();
    assert_eq!(write_new_file(&report, "collision").unwrap_err().kind(), std::io::ErrorKind::AlreadyExists);
    assert_eq!(read(report), "complete");
    drop(held);
    std::fs::rename(&folders.run, player.join("moved")).unwrap();
}

#[test]
fn benchmark_cleanup_keeps_configured_inputs_out_of_the_run() {
    let data = tempfile::tempdir().unwrap();
    let mut player = enginehook_host::Config {
        data_dir: data.path().join("data"),
        program_dir: data.path().to_owned(),
        cache_dir: data.path().join("cache"),
        file: data.path().join("enginehook.toml"),
        ..Default::default()
    };
    let folders = Folders::of(&player.data_dir);
    folders.checked_config(&player, None).unwrap();
    let nested = folders.run.join("game");
    assert!(folders.checked_config(&player, Some(&nested.join("game.exe"))).is_err());
    player.game_dir = Some(nested);
    assert!(folders.checked_config(&player, None).is_err());
    let alternate = data.path().join("alternate/game.exe");
    if cfg!(windows) && !Path::new(r"Q:\").exists() {
        player.game_dir = Some(r"Q:\game".into());
        folders.checked_config(&player, Some(&alternate)).unwrap();
    }
    player.game_dir = None;
    player.cache_dir = folders.run.join("cache");
    assert!(folders.checked_config(&player, None).is_err());
    player.cache_dir = player.data_dir.join(layout::BENCHMARK);
    assert!(folders.checked_config(&player, None).is_err());
    assert!(!folders.run.exists());
    let game = folders.run.join("installed");
    std::fs::create_dir_all(&game).unwrap();
    player.cache_dir = data.path().join("cache");
    player.game_dir = Some(game);
    assert!(folders.checked_config(&player, Some(&alternate)).is_err());
}

#[test]
fn benchmark_junctions_are_refused_before_cleanup() {
    for path in ["benchmark", r"benchmark\run", r"benchmark\run\logs", r"benchmark\results"] {
        let data = tempfile::tempdir().unwrap();
        let player = data.path();
        let outside = player.join("outside");
        let link = player.join(path);
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::fs::create_dir(&outside).unwrap();
        let made = std::process::Command::new("cmd")
            .current_dir(player)
            .args(["/d", "/c", "mklink", "/J", path, "outside"])
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        let folders = Folders::of(player);
        // Put the sentinel at the real location even on systems where following
        // a junction is disabled for the current test process.
        let run = match path {
            "benchmark" => outside.join("run"),
            r"benchmark\run" => outside,
            _ => folders.run.clone(),
        };
        put(&run, "previous", "keep");
        assert!(folders.make_ready(player).is_err(), "{path}");
        assert_eq!(std::fs::read(run.join("previous")).unwrap(), b"keep");
        std::fs::remove_dir(link).unwrap();
    }
}
