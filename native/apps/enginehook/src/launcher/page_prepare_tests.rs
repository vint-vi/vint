use super::super::canvas::{Canvas, px};
use super::super::scene::{Hot, Shape};
use super::*;
use crate::progress::{CHECK, COMPACT, PIPELINES, TEXTURES};

fn at(done: u64, total: u64) -> Snapshot {
    Snapshot { stage: TEXTURES, step: 1, name: "x64a.rpf".into(), index: 1, count: 7, done, total, seconds: 3_725 }
}

fn texts(view: &Preparing<'_>, area: Rect) -> Vec<String> {
    let mut s = Scene::new(Hot::default());
    build(view, &mut s, area);
    s.shapes.into_iter().filter_map(|x| if let Shape::Text { text, .. } = x { Some(text) } else { None }).collect()
}

const AREA: Rect = Rect::new(0, 0, 600, HEIGHT);

#[test]
fn the_counts_name_the_units_and_the_finished_groups() {
    assert_eq!(counts(&at(1_234, 1_155_714)), ["Items: 1 234 / 1 155 714", "Sources: 1 / 7"]);
    assert_eq!(counts(&at(5, 5))[1], "Sources: 2 / 7", "the last unit ends its group");
    assert_eq!(counts(&at(0, 0)), ["Getting ready", "Sources: 1 / 7"]);
    assert_eq!(counts(&Snapshot { index: 7, ..at(5, 5) })[1], "Sources: 7 / 7");
}

#[test]
fn the_bar_follows_the_units_and_never_leaves_its_track() {
    assert_eq!([bar(&at(0, 0), 500), bar(&at(1, 2), 500), bar(&at(9, 2), 500)], [0, 250, 500]);
    assert_eq!(bar(&at(u64::MAX - 1, u64::MAX), 500), 499);
}

#[test]
fn the_page_says_which_steps_are_done_and_which_are_to_come() {
    let now = at(1, 2);
    let shown = texts(&Preparing { at: Some(&now), stopping: false, skipped: false }, AREA);
    for wanted in ["Done", "In work", "To come", "Source:", "x64a.rpf", "Elapsed: 01:02:05", KEEPS] {
        assert!(shown.iter().any(|t| t == wanted), "{wanted}: {shown:?}");
    }
    assert_eq!(shown.iter().filter(|t| *t == "To come").count(), 2);
    // A compaction shows under the step it follows.
    let compact = Snapshot { stage: COMPACT, ..now };
    let shown = texts(&Preparing { at: Some(&compact), stopping: false, skipped: false }, AREA);
    assert!(shown.iter().any(|t| t == "Reclaiming disk space") && shown.iter().filter(|t| *t == "Done").count() == 1);
}

#[test]
fn a_store_that_is_only_checked_is_said_to_be_checked() {
    let check = Snapshot { stage: CHECK, step: 0, ..at(0, 0) };
    let shown = texts(&Preparing { at: Some(&check), stopping: false, skipped: false }, AREA);
    assert!(shown.iter().any(|t| t == "Checking the archive pieces") && shown.iter().any(|t| t == "x64a.rpf"), "{shown:?}");
    assert!(!shown.iter().any(|t| t == "Done" || t.to_lowercase().contains("convert")), "{shown:?}");
}

#[test]
fn before_the_first_step_nothing_is_claimed() {
    let shown = texts(&Preparing { at: None, stopping: false, skipped: false }, AREA);
    assert!(shown.iter().any(|t| t == CHECKING) && shown.iter().any(|t| t == LOADING));
    assert!(!shown.iter().any(|t| t.contains("Elapsed") || t == "Skip" || t == TITLE_TEXT));
}

fn animated(at: Option<&Snapshot>, phase: Option<u32>) -> Scene {
    let mut s = Scene::new(Hot::default());
    s.phase = phase;
    build(&Preparing { at, stopping: false, skipped: false }, &mut s, AREA);
    s
}

/// What a scene draws, to compare two of them.
fn drawn(s: &Scene) -> Vec<String> {
    s.shapes
        .iter()
        .map(|x| match x {
            Shape::Fill { area, colour, .. } => format!("fill {area:?} {colour:x}"),
            Shape::Frame { area, colour, .. } => format!("frame {area:?} {colour:x}"),
            Shape::Text { area, text, .. } => format!("text {area:?} {text}"),
            Shape::Arc { area, head, .. } => format!("arc {area:?} {head}"),
            _ => "other".into(),
        })
        .collect()
}

#[test]
fn every_wait_moves_with_the_phase_and_stands_without_one() {
    let (ready, counting) = (at(0, 0), at(1, 2));
    // Before the first step, getting ready, counting: the spinner, then the
    // spinner and the bar, then the spinner alone.
    for (at, moving) in [(None, 1), (Some(&ready), 2), (Some(&counting), 1)] {
        let still = animated(at, None);
        assert!(still.moving.is_empty());
        let (first, next) = (animated(at, Some(0)), animated(at, Some(1)));
        assert_eq!(first.moving.len(), moving);
        assert_ne!(drawn(&first), drawn(&next));
        assert_eq!(drawn(&next), drawn(&animated(at, Some(1))), "the same phase, the same picture");
        // Only the places named as moving differ between two frames.
        for (a, b) in first.shapes.iter().zip(&next.shapes) {
            let (Shape::Fill { area, colour, .. }, Shape::Fill { area: other, colour: then, .. }) = (a, b) else { continue };
            if (area, colour) != (other, then) {
                let inside = |r: &Rect| first.moving.iter().any(|m| r.x >= m.x && r.right() <= m.right() && r.y >= m.y && r.bottom() <= m.bottom());
                assert!(inside(area) && inside(other), "{area:?} {other:?}");
            }
        }
    }
}

#[test]
fn the_running_piece_stays_in_its_track_and_comes_round() {
    let track = Rect::new(16, 0, 560, 10);
    let pieces: Vec<Rect> = (0..400).map(|phase| segment(track, phase)).collect();
    assert!(pieces.iter().all(|p| p.x >= track.x && p.right() <= track.right() && p.w >= track.h));
    assert!(pieces.iter().any(|p| p.x == track.x) && pieces.iter().any(|p| p.right() == track.right()));
    assert_eq!(segment(track, u32::MAX).h, 10);
}

/// The page in the narrow window of a direct start, at its least height.
#[test]
fn no_text_is_cut_in_the_small_window() {
    let pipelines = Snapshot { stage: PIPELINES, step: 3, ..at(155_713, 155_714) };
    for dpi in [96, 120, 144, 192] {
        let mut canvas = Canvas::new((8, 8), dpi).unwrap();
        for (at, stopping, skipped) in [(None, false, false), (Some(&pipelines), false, false), (Some(&pipelines), false, true), (Some(&pipelines), true, false)] {
            let mut s = Scene::new(Hot::default());
            build(&Preparing { at, stopping, skipped }, &mut s, AREA);
            for shape in &s.shapes {
                let Shape::Text { area, text, font, fit, .. } = shape else { continue };
                let (w, h) = canvas.measure(text, *font, matches!(fit, Fit::Wrap).then_some(area.w));
                assert!(w <= px(area.w, dpi) && h <= px(area.h, dpi) + 1, "{dpi}: {text}");
                assert!(area.bottom() <= HEIGHT && area.right() <= 600, "{text}");
            }
        }
    }
}
