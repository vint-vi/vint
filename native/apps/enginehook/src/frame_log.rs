//! The frame log of a game: its key, its file and its words. For developers
//! and testers; the launcher does
//! not offer it.
//!
//! The key is the settings' (`frame_log_key`), the recording is the
//! backend's ([`enginehook_d3d12::present::frame_log`]: a reader of the ring
//! every build notes its frames in). Here: the file's place in the logs
//! folder, its head (the benchmark result's own lines for the PC and the
//! settings) and its last lines, whose figures are the benchmark's
//! ([`Figures`]) and no second way to count. No name of a person, PC or
//! folder goes into the file: a tester sends it on.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use enginehook_d3d12::present::frame_log::{self, Start};
use enginehook_d3d12::present::late::PresentedFrame;
use enginehook_settings::hub;
use enginehook_settings::model::Settings;

use crate::benchmark::report::{self, Pc};
use crate::benchmark::Figures;

const NAME: &str = "enginehook-frames-";
const EXTENSION: &str = ".csv";
/// The recordings kept; a new one takes the place of the oldest.
const KEPT: usize = 20;
/// The slowest frames named with their time.
const SLOWEST: usize = 5;

/// The logs folder of this run.
static LOGS: OnceLock<PathBuf> = OnceLock::new();

/// Takes the frame log's key for this game, with its files in `logs`.
pub(crate) fn install(logs: PathBuf) {
    if LOGS.set(logs).is_ok() && !hub::on_frame_log_key(pressed) {
        tracing::warn!("frame log: its key was taken before, this one is not used");
    }
}

/// The key, on the title window's message thread.
fn pressed() {
    frame_log::toggle(start);
}

fn start() -> Start {
    let logs = LOGS.get().cloned().unwrap_or_default();
    forget_oldest(&logs);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    Start { file: logs.join(format!("{NAME}{}{EXTENSION}", crate::play::stamp(now))), head: asked_head, summary }
}

/// Removes the oldest recordings, so that with a new one [`KEPT`] are there.
fn forget_oldest(logs: &Path) {
    let ours = |path: &PathBuf| path.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with(NAME) && name.ends_with(EXTENSION));
    // The names hold the time: sorted, the oldest are first.
    let mut old: Vec<PathBuf> = std::fs::read_dir(logs).into_iter().flatten().flatten().map(|entry| entry.path()).filter(ours).collect();
    old.sort();
    for gone in old.iter().rev().skip(KEPT - 1) {
        let _ = std::fs::remove_file(gone);
    }
}

fn asked_head() -> String {
    head(&hub::running(), &Pc::asked())
}

/// The build, the picture, the PC and the settings that change the speed, as
/// a benchmark result says them.
fn head(settings: &Settings, pc: &Pc) -> String {
    let mut out = format!("EngineHook {}\n", pc.build);
    report::picture(&mut out, settings, pc);
    report::conditions(&mut out, settings, pc);
    out
}

/// The last lines: the benchmark's figures over the frames in play, and the
/// slowest of them with the time of their row.
fn summary(frames: &[PresentedFrame], out: &mut String) {
    let play: Vec<PresentedFrame> = frames.iter().copied().filter(|frame| frame.in_play).collect();
    let seconds = frames.iter().map(|frame| u64::from(frame.us)).sum::<u64>() as f64 / 1e6;
    let _ = writeln!(out, "Recorded          {} frames in {seconds:.1} s", frames.len());
    if play.len() != frames.len() {
        let _ = writeln!(
            out,
            "Left out below    {} frames not in play (in_play 0: a loading screen, the start, a minimised window)",
            frames.len() - play.len()
        );
    }
    let Some(figures) = Figures::of(&play) else {
        out.push_str("No frame in play: no figures\n");
        return;
    };
    report::headline(out, &figures);
    report::held(out, &figures);
    // The time of a frame is that of its row: all the frames before count.
    let mut at = 0u64;
    let mut slowest: Vec<(u32, u64)> = Vec::with_capacity(play.len());
    for frame in frames {
        at += u64::from(frame.us);
        if frame.in_play {
            slowest.push((frame.us, at));
        }
    }
    slowest.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    let named: Vec<String> = slowest.iter().take(SLOWEST).map(|&(us, at)| format!("{:.1} ms at {:.3} s", f64::from(us) / 1e3, at as f64 / 1e6)).collect();
    let _ = writeln!(out, "Slowest frames    {}", named.join(", "));
    let _ = writeln!(out, "\n{}", report::LOWS_SAID);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frames(times: &[(usize, u32)]) -> Vec<PresentedFrame> {
        let frame = |us| PresentedFrame { us, in_play: true, ..PresentedFrame::default() };
        times.iter().flat_map(|&(count, us)| vec![frame(us); count]).collect()
    }

    fn said(frames: &[PresentedFrame]) -> String {
        let mut out = String::new();
        summary(frames, &mut out);
        out
    }

    #[test]
    fn the_last_lines_are_the_benchmarks_figures_and_the_slowest_frames_with_their_time() {
        // 1000 frames: 990 of 10 ms, nine of 20, one of 40 (the benchmark's own test of its lows).
        let mut all = frames(&[(500, 10_000), (9, 20_000), (1, 40_000), (490, 10_000)]);
        (all[0].gpu_behind, all[1].compiling) = (true, true);
        let figures = Figures::of(&all).unwrap();
        let mut same = String::new();
        report::headline(&mut same, &figures);
        report::held(&mut same, &figures);
        let text = said(&all);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "Recorded          1000 frames in 10.1 s");
        assert_eq!(lines[1], "Average 98.8 fps   1 % low 45.5 fps   0.1 % low 25.0 fps   Worst frame 40.0 ms");
        assert!(text.contains(&same), "the benchmark's lines, to the letter");
        assert_eq!(lines[6], "Slowest frames    40.0 ms at 5.220 s, 20.0 ms at 5.020 s, 20.0 ms at 5.040 s, 20.0 ms at 5.060 s, 20.0 ms at 5.080 s");
        assert_eq!(lines[7..], ["", report::LOWS_SAID]);
    }

    #[test]
    fn frames_not_in_play_are_counted_and_left_out_of_the_figures() {
        let mut all = frames(&[(100, 10_000), (3, 33_333), (100, 10_000)]);
        for loading in &mut all[100..103] {
            loading.in_play = false;
        }
        let text = said(&all);
        assert!(text.starts_with("Recorded          203 frames in 2.1 s\nLeft out below    3 frames not in play"), "{text}");
        assert!(text.contains("\nAverage 100.0 fps   1 % low 100.0 fps   0.1 % low too few frames   Worst frame 10.0 ms\n"), "{text}");
        // Equal frames: the earliest first.
        assert!(text.contains("\nSlowest frames    10.0 ms at 0.010 s, 10.0 ms at 0.020 s,"), "{text}");
        all.iter_mut().for_each(|frame| frame.in_play = false);
        assert!(said(&all).ends_with("Left out below    203 frames not in play (in_play 0: a loading screen, the start, a minimised window)\nNo frame in play: no figures\n"));
        assert_eq!(said(&[]), "Recorded          0 frames in 0.0 s\nNo frame in play: no figures\n");
    }

    #[test]
    fn the_head_names_the_build_the_picture_and_the_pc_and_nobody() {
        let pc = Pc { card: "A card".into(), driver: "1.2.3.4".into(), windows: "10.0.1".into(), build: "1.0 (standard, abc)".into(), limits: None };
        let text = head(&Settings::default(), &pc);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "EngineHook 1.0 (standard, abc)");
        assert!(lines[1].starts_with("Resolution ") && lines[1].ends_with(", native: no upscaling"), "{text}");
        assert_eq!(lines[2], "Limited by frame cap 60 fps");
        assert_eq!(lines[3..6], ["Graphics card     A card", "Driver            1.2.3.4", "Windows           10.0.1"]);
        assert!(lines[6].starts_with("Quality  ") && lines[7].starts_with("Console profile  "), "{text}");
    }

    #[test]
    fn a_new_recording_takes_the_place_of_the_oldest_and_other_files_stay() {
        let dir = tempfile::tempdir().unwrap();
        let name = |n: usize| format!("{NAME}20261228-1200{n:02}{EXTENSION}");
        for n in 0..KEPT + 2 {
            std::fs::write(dir.path().join(name(n)), "").unwrap();
        }
        std::fs::write(dir.path().join("enginehook-play-20261228-120000-1.log"), "").unwrap();
        forget_oldest(dir.path());
        let mut left: Vec<String> = std::fs::read_dir(dir.path()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        assert_eq!(left.len(), KEPT, "nineteen recordings and the game's log");
        assert_eq!((left[0].as_str(), left[KEPT - 1].as_str()), (name(3).as_str(), "enginehook-play-20261228-120000-1.log"));
        forget_oldest(&dir.path().join("not there"));
    }
}
