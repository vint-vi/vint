use std::hint::black_box;
use std::time::Instant;

use super::*;

fn frame(us: u32) -> PresentedFrame {
    PresentedFrame { us, in_play: true, ..PresentedFrame::default() }
}

fn no_figures(frames: &[PresentedFrame], out: &mut String) {
    let _ = writeln!(out, "{} frames\n\nlast", frames.len());
}

#[test]
fn a_row_says_the_frame_and_what_was_read_with_it() {
    let mut recording = Recording::new(LIMITS);
    let sampled = Sampled { vram: 6 << 30, budget: (7 << 30) + (1 << 19), compiling: 2, disk_waits: 1, disk_wait_ms: 80 };
    let shown = Some(record::Shown { present: 12, shown: 10, refresh: 700 });
    let known = record::Known { input_to_present_us: 21_500, held_us: 4_100, call_us: 250, shown };
    recording.frame(frame(8_333), &Sampled::default());
    recording.frame(PresentedFrame { us: 41_250, gpu_behind: true, gpu_wait_us: 12_352, over_budget: true, compiling: true, in_play: false, known }, &sampled);
    assert_eq!(recording.rows().as_str(), "0.008333,8.333,0.000,0,1,0,0,0,0,0,0,0,,,,,,\n0.049583,41.250,12.352,1,0,1,1,6144,7168,2,1,80,21.500,4.100,0.250,12,10,700\n");
    assert_eq!(COLUMNS.split(',').count(), recording.rows().lines().next().unwrap().split(',').count(), "a name for each figure");
    for name in COLUMNS.split(',') {
        assert!(COLUMNS_SAID.lines().any(|line| line.split(' ').next() == Some(name)), "{name} is not explained");
    }
}

#[test]
fn the_disk_waits_count_from_the_start_of_the_recording() {
    let first = Sampled { disk_waits: 3, disk_wait_ms: 400, ..Sampled::default() };
    let now = Sampled { vram: 5, budget: 9, compiling: 1, disk_waits: 5, disk_wait_ms: 520 };
    assert_eq!(now.since(&first), Sampled { disk_waits: 2, disk_wait_ms: 120, ..now });
    assert_eq!(first.since(&first), Sampled::default());
}

#[test]
fn a_recording_ends_at_its_limits_and_takes_nothing_after() {
    let mut by_frames = Recording::new(Limits { frames: 3, us: u64::MAX });
    assert_eq!(by_frames.full(), None);
    (0..5).for_each(|_| by_frames.frame(frame(1_000), &Sampled::default()));
    assert_eq!((by_frames.full(), by_frames.rows().lines().count()), (Some(End::Frames), 3));
    assert!(by_frames.end(End::Frames, no_figures).starts_with("# Ended: the limit of 3 frames was reached"));

    let mut by_time = Recording::new(Limits { frames: 100, us: 120_000_000 });
    by_time.frame(frame(119_999_999), &Sampled::default());
    assert_eq!(by_time.full(), None);
    by_time.frame(frame(1), &Sampled::default());
    by_time.frame(frame(1), &Sampled::default());
    assert_eq!((by_time.full(), by_time.rows().lines().count()), (Some(End::Time), 2));
    assert!(by_time.end(End::Time, no_figures).starts_with("# Ended: the limit of 2 minutes was reached"));
}

#[test]
fn the_last_lines_say_why_it_ended_what_is_missing_and_the_figures() {
    let mut recording = Recording::new(LIMITS);
    recording.frame(frame(10_000), &Sampled::default());
    recording.lost(0);
    assert_eq!(recording.rows().lines().count(), 1, "nothing lost, nothing said");
    recording.lost(7);
    recording.frame(frame(10_000), &Sampled::default());
    let rows: Vec<&str> = recording.rows().lines().collect();
    assert_eq!(rows[1], "# 7 frames are missing here: the writer came too late for them");
    assert_eq!(
        recording.end(End::Key, no_figures),
        "# Ended: the key was pressed again\n# 7 frames are missing: the writer came too late for them\n# 2 frames\n#\n# last\n"
    );
    assert!(recording.end(End::Closed, no_figures).starts_with("# Ended: the game was closed\n"));
}

#[test]
fn the_head_is_comments_and_then_the_names() {
    let head = head_text("EngineHook 1.0 (standard, abc)\nA card\n", Limits { frames: 50, us: 60_000_000 });
    let lines: Vec<&str> = head.lines().collect();
    assert_eq!(lines[..3], ["# EngineHook frame log, format 2", "# EngineHook 1.0 (standard, abc)", "# A card"]);
    assert!(head.contains("\n# A recording ends by itself after 1 minutes or 50 frames."));
    assert_eq!(lines.last(), Some(&COLUMNS));
    assert!(lines[..lines.len() - 1].iter().all(|line| line.starts_with('#')), "a reader skips all but the names and the rows");
}

#[test]
fn the_sign_counts_the_time_and_names_the_file() {
    let name = Name::new();
    let said = |sign, age| said(sign, age, &name);
    let saved = |text: &str| Sign::Saved(text.to_owned());
    assert_eq!(said(SIGN_RECORDING, 0), Sign::Recording(0));
    assert_eq!(said(SIGN_RECORDING, 754_999), Sign::Recording(754));
    assert_eq!(said(SIGN_SAVED, 0), saved(""), "no name yet");
    name.set("enginehook-frames-20261228-153012.csv");
    assert_eq!(said(SIGN_SAVED, 0), saved("enginehook-frames-20261228-153012.csv"));
    assert_eq!(said(SIGN_REFUSED, 0), Sign::Refused);
    // A name too long is cut between two characters, and a shorter one after it leaves nothing of it.
    name.set(&"è".repeat(40));
    assert_eq!(said(SIGN_SAVED, 0), saved(&"è".repeat(32)));
    name.set(&format!("{}è", "a".repeat(63)));
    assert_eq!(said(SIGN_SAVED, 0), saved(&"a".repeat(63)));
    name.set("a.csv");
    assert_eq!(said(SIGN_SAVED, 0), saved("a.csv"));
}

/// The one test that records for real: the process's ring, a thread, a file.
#[test]
fn a_key_starts_a_file_and_the_next_ends_it_with_every_frame_between() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("logs").join("enginehook-frames-test.csv");
    let start = || Start { file: file.clone(), head: || "A build\nA card".into(), summary: no_figures };
    // A present before the key is not in the file.
    super::super::late::presented();
    toggle(start);
    for _ in 0..40 {
        super::super::late::presented();
    }
    // The writer makes the file on its own thread.
    let since = Instant::now();
    while !file.exists() && since.elapsed().as_secs() < 20 {
        std::thread::yield_now();
    }
    while sign().is_none() && since.elapsed().as_secs() < 20 {
        std::thread::yield_now();
    }
    assert!(shows() && matches!(sign(), Some(Sign::Recording(seconds)) if seconds < 10), "{:?}", sign());
    toggle(|| unreachable!("the second key ends, it starts nothing"));
    finish();
    let text = std::fs::read_to_string(&file).unwrap();
    let rows: Vec<&str> = text.lines().filter(|line| !line.starts_with('#')).collect();
    assert_eq!(rows[0], COLUMNS);
    // Other tests of this process may present too: theirs are rows as well.
    assert!(rows.len() > 40, "{} rows", rows.len());
    assert!(rows[1..].iter().all(|row| row.split(',').count() == 18 && row.split(',').all(|figure| figure.is_empty() || figure.parse::<f64>().is_ok())), "{text}");
    assert!(text.starts_with("# EngineHook frame log, format 2\n# A build\n# A card\n#\n"), "{text}");
    let end = text.find("# Ended: the key was pressed again\n").expect("the last lines");
    assert!(text[end..].ends_with(&format!("# {} frames\n#\n# last\n", rows.len() - 1)), "{}", &text[end..]);
    assert_eq!(sign(), Some(Sign::Saved("enginehook-frames-test.csv".to_owned())));
    // A file that is there is never written over: the next recording is refused and says so.
    toggle(start);
    finish();
    assert_eq!(sign(), Some(Sign::Refused));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
}

/// What the log costs, as its module says: `cargo test -p enginehook-d3d12
/// --release frame_log -- --ignored --nocapture`. The present thread's part
/// is the first two lines; the third is the writer's own thread.
#[test]
#[ignore = "a measurement, not a check"]
fn bench_the_cost_of_a_frame() {
    const ROUNDS: u32 = 5_000_000;
    let per = |since: Instant, rounds: u32| since.elapsed().as_nanos() as f64 / f64::from(rounds);
    let since = Instant::now();
    let mut up = 0u32;
    for _ in 0..ROUNDS {
        up += u32::from(black_box(shows()));
    }
    println!("off, each present: the check for a sign {:.2} ns ({up} signs)", per(since, ROUNDS));

    show(SIGN_RECORDING);
    let since = Instant::now();
    for _ in 0..ROUNDS {
        black_box(sign());
    }
    println!("on, each look of the counter's worker: what the sign says {:.1} ns ({:?})", per(since, ROUNDS), sign());
    SIGN.store(0, Ordering::Release);
    // The sign reads the clock once; a present reads it anyway (`late::presented`). In a VM it can be slow.
    let since = Instant::now();
    for _ in 0..ROUNDS {
        black_box(Instant::now());
    }
    println!("   of which the clock read {:.1} ns on this PC", per(since, ROUNDS));

    let mut recording = Recording::new(Limits { frames: ROUNDS as usize, us: u64::MAX });
    let sampled = Sampled { vram: 9 << 30, budget: 15 << 30, compiling: 1, disk_waits: 2, disk_wait_ms: 130 };
    let mut bytes = 0;
    let since = Instant::now();
    for n in 0..ROUNDS {
        recording.frame(PresentedFrame { us: 6_000 + n % 9_000, gpu_wait_us: n % 3_000, gpu_behind: n % 2 == 0, in_play: true, ..PresentedFrame::default() }, &sampled);
        if n % 12 == 11 {
            bytes += recording.rows().len();
            recording.rows().clear();
        }
    }
    println!("on, the writer's thread: a row {:.0} ns, {:.1} bytes a frame", per(since, ROUNDS), bytes as f64 / f64::from(ROUNDS));
}
