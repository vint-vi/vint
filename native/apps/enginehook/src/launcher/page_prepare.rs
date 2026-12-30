//! The preparation before play: the steps, what is in work, how far it is,
//! Stop and Skip. The launcher's window and the small window of a direct
//! start ([`super::progress_window`]) both show this page.

use super::canvas::{Fit, Font, Rect};
use super::palette as p;
use super::scene::{BODY, Button, Id, STRONG, Scene, TITLE};
use crate::progress::{STEPS, Snapshot};

/// The least height the page needs.
pub(super) const HEIGHT: i32 = 412;

const TITLE_TEXT: &str = "Preparing the game";
const LOADING: &str = "Loading the game";
const INTRO: &str = "The game's files and shaders are made ready for this PC. Only what needs it is done again. It makes the game load faster and stutter less.";
/// Before the first step the start waits for the driver, which reads its
/// shader cache: 28 to 50 s were seen with a cache of 11 GB.
const CHECKING: &str = "Loading: the graphics driver is starting. This can take up to a minute.";
const KEEPS: &str = "You can stop at any time: what is done is kept, and the next start continues from there.";
const SKIPPING: &str = "Skip starts the game now. The rest is compiled while you play: late objects and a lower frame rate.";
const STOPPING: &str = "Stopping: the item in hand is finished first. What is done is kept.";
const SKIPPED: &str = "Skipping the rest of this step.";

/// What the page shows.
pub(super) struct Preparing<'a> {
    /// `None`: no step has begun.
    pub at: Option<&'a Snapshot>,
    pub stopping: bool,
    pub skipped: bool,
}

/// `n` with a space between thousands.
fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(' ');
        }
        out.push(c);
    }
    out
}

fn elapsed(s: u64) -> String {
    format!("{:02}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
}

/// The units and the groups done, in words.
fn counts(at: &Snapshot) -> [String; 2] {
    let groups = (at.index + usize::from(at.total > 0 && at.done >= at.total)).min(at.count);
    let units = if at.total == 0 { "Getting ready".to_owned() } else { format!("{}: {} / {}", at.stage.unit, grouped(at.done), grouped(at.total)) };
    [units, format!("{}: {groups} / {}", at.stage.groups, at.count)]
}

/// The bar's part of `width`, by the units done of this group.
fn bar(at: &Snapshot, width: i32) -> i32 {
    if at.total == 0 { 0 } else { (u128::from(at.done.min(at.total)) * width as u128 / u128::from(at.total)) as i32 }
}

/// The piece that runs along the track while there is nothing to count: a
/// quarter of it, in from the left and out to the right.
fn segment(track: Rect, phase: u32) -> Rect {
    let len = track.w / 4;
    let from = (u64::from(phase) * 8 % (track.w + len) as u64) as i32 - len;
    // Never shorter than its own round ends, never out of the track.
    let w = ((from + len).min(track.w) - from.max(0)).max(track.h);
    Rect { x: track.x + from.clamp(0, track.w - w), w, ..track }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Done,
    Now,
    ToCome,
}

fn step(i: usize, now: usize) -> Step {
    match i.cmp(&now) {
        std::cmp::Ordering::Less => Step::Done,
        std::cmp::Ordering::Equal => Step::Now,
        std::cmp::Ordering::Greater => Step::ToCome,
    }
}

/// The page inside `area`, its buttons at the area's lower edge.
pub(super) fn build(view: &Preparing<'_>, s: &mut Scene, area: Rect) {
    s.text(Rect::new(area.x, area.y, area.w - 180, 26), if view.at.is_some() { TITLE_TEXT } else { LOADING }, TITLE, Fit::Left, p::TEXT);
    // VINT, 2026-12-30. Two wrapped lines can take 74 physical pixels at 192 DPI.
    s.text(Rect::new(area.x, area.y + 32, area.w, 38), INTRO, BODY, Fit::Wrap, p::DIM);
    if let Some(at) = view.at {
        let time = Rect::new(area.right() - 180, area.y, 180, 26);
        s.text(time, format!("Elapsed: {}", elapsed(at.seconds)), BODY, Fit::Right, p::DIM);
        steps(at, s, Rect::new(area.x, area.y + 78, area.w, 130));
        work(at, s, Rect::new(area.x, area.y + 220, area.w, 126));
    } else {
        let card = Rect::new(area.x, area.y + 78, area.w, 48);
        s.card(card);
        s.waiting(Rect::new(card.x + 16, card.y + 12, card.w - 32, 24), CHECKING, p::DIM);
    }
    buttons(view, s, area);
}

fn steps(at: &Snapshot, s: &mut Scene, card: Rect) {
    s.card(card);
    for (i, stage) in STEPS.iter().enumerate() {
        let row = Rect::new(card.x + 16, card.y + 9 + i as i32 * 28, card.w - 32, 28);
        let mark = Rect::new(row.x, row.y + 5, 18, 18);
        let (ink, word, font) = match step(i, at.step) {
            Step::Done => (p::GOOD, "Done", BODY),
            Step::Now => (p::ACCENT, "In work", STRONG),
            Step::ToCome => (p::OFF, "To come", BODY),
        };
        // The step in work keeps moving though its counts may stand still.
        let spins = s.phase.filter(|_| step(i, at.step) == Step::Now);
        if let Some(phase) = spins {
            s.spinner(mark, phase);
        } else {
            s.frame(mark, 9, 1, if ink == p::OFF { p::LINE } else { ink });
        }
        match step(i, at.step) {
            Step::Done => s.text(mark, "\u{2713}", Font { size: 12, bold: true }, Fit::Centre, ink),
            Step::Now if spins.is_none() => s.fill(mark.inset(5), 4, ink),
            Step::Now => {}
            Step::ToCome => {}
        }
        s.text(Rect::new(row.x + 30, row.y, row.w - 130, row.h), stage.name, font, Fit::Left, if ink == p::OFF { p::OFF } else { p::TEXT });
        s.text(Rect::new(row.right() - 100, row.y, 100, row.h), word, font, Fit::Right, ink);
    }
}

fn work(at: &Snapshot, s: &mut Scene, card: Rect) {
    s.card(card);
    let (x, w) = (card.x + 16, card.w - 32);
    s.text(Rect::new(x, card.y + 10, w, 24), at.stage.name, STRONG, Fit::Left, p::TEXT);
    s.text(Rect::new(x, card.y + 38, 80, 20), format!("{}:", at.stage.group), BODY, Fit::Left, p::DIM);
    s.text(Rect::new(x + 80, card.y + 38, w - 80, 20), at.name.as_str(), BODY, Fit::Path, p::TEXT);
    let track = Rect::new(x, card.y + 68, w, 10);
    s.fill(track, 5, p::RAISED);
    let done = bar(at, track.w);
    if let (0, Some(phase)) = (at.total, s.phase) {
        s.fill(segment(track, phase), 5, p::ACCENT);
        s.moving.push(track);
    } else if done > 0 {
        // Never shorter than its own round ends.
        s.fill(Rect { w: done.max(track.h), ..track }, 5, p::ACCENT);
    }
    let [units, groups] = counts(at);
    s.text(Rect::new(x, card.y + 90, w - 160, 20), units, BODY, Fit::Left, p::TEXT);
    s.text(Rect::new(card.right() - 176, card.y + 90, 160, 20), groups, BODY, Fit::Right, p::DIM);
}

fn buttons(view: &Preparing<'_>, s: &mut Scene, area: Rect) {
    let mut place = Rect::new(area.right() - 110, area.bottom() - 40, 110, 36);
    s.button(Id::Stop, place, "Stop", Button::Plain, !view.stopping, true);
    let skips = view.at.is_some_and(|at| at.stage.skip);
    if skips {
        place.x -= 118;
        s.button(Id::Skip, place, "Skip", Button::Plain, !view.stopping && !view.skipped, true);
    }
    let text = match (view.stopping, skips) {
        (true, _) => STOPPING,
        (false, true) if view.skipped => SKIPPED,
        (false, true) => SKIPPING,
        (false, false) => KEEPS,
    };
    s.text(Rect::new(area.x, area.bottom() - 40, place.x - area.x - 16, 38), text, BODY, Fit::Wrap, p::DIM);
}

#[cfg(test)]
#[path = "page_prepare_tests.rs"]
mod tests;
