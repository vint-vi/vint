//! VINT, 2026-12-30. The desktop launcher protocol, without a title or a card.
use super::*;
use clap::Parser;

#[test]
fn flags_belong_only_to_the_supervisor() {
    for name in ["play", "prewarm", "benchmark", "status", "check-game-files"] {
        crate::Cli::try_parse_from(["vint-native", name, "game.exe", "--progress-json"]).unwrap();
    }
    assert!(crate::Cli::try_parse_from(["vint-native", "play", "game.exe", "--progress-json", "--launcher-channel=2:3:4"]).is_err());
    assert!(!requested(["play", "--", "--progress-json"].into_iter().map(OsString::from)));
    assert!(requested(["play", "--progress-json", "--"].into_iter().map(OsString::from)));
}

#[test]
fn json_stays_on_one_line_and_never_marks_progress_ready() {
    assert_eq!(quote("a\\b \"c\" é\n\t\r\0"), "\"a\\\\b \\\"c\\\" é\\n\\t\\r\\u0000\"");
    let at = Snapshot {
        stage: crate::progress::TEXTURES, step: 1, name: "one\ntwo".into(),
        index: 1, count: 3, done: 17, total: 17, seconds: 5,
    };
    let event = Event::progress(&at, 123, Kind::Prepare, false).line();
    assert_eq!(event.lines().count(), 1);
    assert!(event.contains(r#""stage_index":2,"stage_count":4,"group_index":2,"group_count":3"#));
    let compact = Snapshot { stage: crate::progress::COMPACT, count: 0, ..at };
    let event2 = Event::progress(&compact, 123, Kind::Prepare, false).line();
    assert!(event2.contains(r#""stage_index":2,"stage_count":4,"group_index":0,"group_count":0"#));
    assert!(event.contains("\"stage\":\"textures\",\"done\":17,\"total\":17"));
    assert!(event.contains("\"ready\":false"));
    assert!(event.contains("\"pid\":123"));
}

#[test]
fn json_scrubs_both_message_and_log_before_encoding() {
    let event = Event {
        log: "private-name@mail.example.com",
        ..Event::new("error", "error", "Error at 203.0.113.77")
    }.line();
    assert!(!event.contains("private-name"));
    assert!(!event.contains("203.0.113.77"));
    assert!(event.starts_with(r#"{"type":"error","stage":"error","#));
    assert!(event.ends_with("\"}\n"));
}

#[test]
fn stop_and_lost_input_end_preparation() {
    let mut commands = io::Cursor::new(b"\r\nstop\r\nnext\n");
    wait_for_stop(&mut commands);
    wait_for_stop(io::empty());
}

#[test]
fn desktop_benchmark_progress_and_report_keep_their_own_meaning() {
    let at = Snapshot {
        stage: crate::progress::FLIGHT, step: 0, name: "Warm-up flight".into(),
        index: 0, count: 0, done: 15, total: 60, seconds: 0,
    };
    let event = Event::progress(&at, 42, Kind::Benchmark, false);
    assert_eq!((event.stage_count, event.stage_index), (0, 0));
    assert_eq!((event.message, event.done, event.total), ("Warm-up flight", 15, 60));
    assert!(Event::result(&at).is_err());
    let mut report = Snapshot { stage: crate::progress::REPORT, name: "../other.txt".into(), ..at };
    assert!(Event::result(&report).is_err());
    report.name = "enginehook-benchmark-20261231-120000.txt".into();
    let line = Event::result(&report).unwrap().line();
    assert!(line.contains(r#""type":"result""#) && line.contains(&report.name));
}

#[test]
fn pipeline_only_is_an_unlimited_non_destructive_preparation() {
    let args = ["vint-native", "prewarm", "game.exe", "--pipelines-only"];
    for flag in ["--progress-json", "--launcher-channel=2:3:4"] {
        let parsed = crate::Cli::try_parse_from(args.into_iter().chain([flag])).unwrap();
        assert!(matches!(parsed.command, Command::Prewarm { pipelines_only: true, limit: None, fresh_driver_cache: false, .. }));
    }
    for flag in ["--limit=0", "--dry-run", "--fresh-driver-cache", "--for-game"] {
        assert!(crate::Cli::try_parse_from(args.into_iter().chain([flag])).is_err(), "{flag}");
    }
    assert!(!Kind::Pipelines.is_the_game());
    for (step, stage) in [(2, crate::progress::SHADERS), (3, crate::progress::PIPELINES)] {
        let at = Snapshot { stage, step, name: String::new(), index: 0, count: 1, done: 8, total: 9, seconds: 0 };
        // VINT, 2026-12-31. Direct omits the texture pass.
        let direct = Event::progress(&at, 42, Kind::Prepare, true);
        assert_eq!((direct.stage_index, direct.stage_count), (step, 3));
        let event = Event::progress(&at, 42, Kind::Pipelines, false);
        assert_eq!((event.stage_index, event.stage_count, event.done, event.total), (step - 1, 2, 8, 9));
        assert!(!event.ready);
    }
}
