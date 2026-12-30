//! The turns of a run that compares inside one flight (`Mode::Turns`): who
//! walks the scenes of a frame, and what is kept for the comparisons.
//!
//! All the walks of one frame (one value of the title's frame stamp)
//! have the same turn. Of sixteen frames two are the title's own walk
//! and two are ours, in two pairs of one frame after the other (the
//! title first in one, ours first in the other); the other twelve are
//! ours in two forms in turn, without the composites' lines asked for
//! ahead of their turns and with them (the product's), the turn
//! moved on by one every sixteen frames so that neither keeps a place
//! after the title's frame. A pair is the same scene on
//! the two frames of a pair, and its two times are kept together.
//!
//! Beside the walks' own times the frames' are kept, by the same
//! turns: from the frame's first walk's begin to its last walk's end,
//! and to the next frame's first walk's begin. A walk that is faster
//! only because its helper took a processor from another job of the
//! frame shows a shorter walk and no shorter frame.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Instant;

use super::calls::{size_name, size_of, SIZES};
use super::super::helpers::Help;

/// One frame's turn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Turn {
    /// The title's own walk; else ours with this help.
    pub title: bool,
    pub help: Help,
    /// One of a pair's two frames.
    pub pair: bool,
}

/// The kinds of turn, as the file names them.
const KINDS: [&str; 4] = ["title", "composites-not-asked", "whole", "whole-in-pairs"];

impl Turn {
    fn kind(self) -> usize {
        match (self.title, self.pair) {
            (true, _) => 0,
            (false, false) => 1 + usize::from(self.help == Help::Whole),
            (false, true) => 3,
        }
    }
}

/// The turn of frame number `frame`, the frames of ours outside the
/// pairs so far being `others`.
pub(super) fn turn(frame: u32, others: u32) -> Turn {
    match frame % 16 {
        4 | 13 => Turn { title: true, help: Help::Nothing, pair: true },
        5 | 12 => Turn { title: false, help: Help::Whole, pair: true },
        _ => Turn { title: false, help: [Help::Unasked, Help::Whole][(others + others / 12) as usize % 2], pair: false },
    }
}

/// A sum of times: count, nanoseconds and their squares.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub(super) struct Sum {
    pub n: f64,
    pub sum: f64,
    pub squares: f64,
}

impl Sum {
    pub fn add(&mut self, nanos: u64) {
        let x = nanos as f64;
        (self.n, self.sum, self.squares) = (self.n + 1.0, self.sum + x, self.squares + x * x);
    }

    /// The two together.
    pub fn with(self, other: Self) -> Self {
        Self { n: self.n + other.n, sum: self.sum + other.sum, squares: self.squares + other.squares }
    }

    pub fn mean(self) -> f64 {
        if self.n > 0.0 { self.sum / self.n } else { 0.0 }
    }

    /// The variance of the mean.
    fn of_mean(self) -> f64 {
        if self.n < 2.0 {
            return 0.0;
        }
        (self.squares - self.sum * self.sum / self.n).max(0.0) / (self.n - 1.0) / self.n
    }

    /// This mean less `other`'s, and the half width of the difference's
    /// interval at 95 % (1.96 standard errors, the two sets apart).
    pub fn less(self, other: Self) -> (f64, f64) {
        (self.mean() - other.mean(), 1.96 * (self.of_mean() + other.of_mean()).sqrt())
    }
}

struct Frame {
    stamp: u32,
    turn: Turn,
    begun: Instant,
    ended: Instant,
}

/// A pair: the scene's records (the larger of the two walks'), the
/// title's nanoseconds and ours.
type Pair = (u32, u64, u64);

struct Book {
    frame: Option<Frame>,
    frames: u32,
    others: u32,
    /// By kind of turn: the frames' walks from first begin to last end,
    /// and the frames from first walk to the next frame's first walk.
    spans: [Sum; KINDS.len()],
    periods: [Sum; KINDS.len()],
    /// For each scene, the first walk of a pair under way: the title's
    /// or not, its nanoseconds and the scene's records.
    scenes: Vec<(u64, Option<(bool, u64, u32)>)>,
    pairs: Vec<Pair>,
}

/// Scenes followed, and pairs kept, at most; a frame longer than this
/// is a pause of the title, not a frame, and is left out.
const SCENES: usize = 64;
const PAIRS: usize = 1 << 16;
const LONGEST_FRAME: u128 = 250_000_000;

const NO_SUM: Sum = Sum { n: 0.0, sum: 0.0, squares: 0.0 };
/// Locked twice a walk, outside the walk's time.
static BOOK: Mutex<Book> =
    Mutex::new(Book { frame: None, frames: 0, others: 0, spans: [NO_SUM; KINDS.len()], periods: [NO_SUM; KINDS.len()], scenes: Vec::new(), pairs: Vec::new() });
static FRAMES_LEFT_OUT: AtomicU64 = AtomicU64::new(0);
static PAIRS_PAST: AtomicU64 = AtomicU64::new(0);
static SCENES_PAST: AtomicU64 = AtomicU64::new(0);

fn book() -> std::sync::MutexGuard<'static, Book> {
    BOOK.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A walk begins in the frame whose stamp is `stamp`: its turn.
pub(super) fn begin(stamp: u32) -> Turn {
    let now = Instant::now();
    let mut book = book();
    if let Some(frame) = &book.frame {
        if frame.stamp == stamp {
            return frame.turn;
        }
        let (kind, span, period) = (frame.turn.kind(), frame.ended.duration_since(frame.begun).as_nanos(), now.duration_since(frame.begun).as_nanos());
        if period <= LONGEST_FRAME {
            book.spans[kind].add(span as u64);
            book.periods[kind].add(period as u64);
        } else {
            FRAMES_LEFT_OUT.fetch_add(1, Ordering::Relaxed);
        }
    }
    let turn = turn(book.frames, book.others);
    book.frames = book.frames.wrapping_add(1);
    book.others = book.others.wrapping_add(u32::from(!turn.pair));
    book.frame = Some(Frame { stamp, turn, begun: now, ended: now });
    turn
}

/// By kind of turn and size of scene: the walks' count, records,
/// nanoseconds and squared nanoseconds. Added to once a walk.
const SUMS: [&str; 4] = ["walks", "records", "nanoseconds", "squared-nanoseconds"];
static WALKS: [[[AtomicU64; SUMS.len()]; SIZES.len() + 1]; KINDS.len()] = [const { [const { [const { AtomicU64::new(0) }; SUMS.len()] }; SIZES.len() + 1] }; KINDS.len()];

/// A walk of the scene at `scene` is over.
pub(super) fn end(scene: u64, turn: Turn, nanos: u64, records: u32) {
    for (sum, add) in WALKS[turn.kind()][size_of(records)].iter().zip([1, u64::from(records), nanos, nanos.saturating_mul(nanos)]) {
        sum.fetch_add(add, Ordering::Relaxed);
    }
    let now = Instant::now();
    let mut book = book();
    if let Some(frame) = &mut book.frame {
        frame.ended = now;
    }
    if !turn.pair {
        return;
    }
    let at = match book.scenes.iter().position(|(at, _)| *at == scene) {
        Some(at) => at,
        None if book.scenes.len() < SCENES => {
            book.scenes.push((scene, None));
            book.scenes.len() - 1
        }
        None => {
            SCENES_PAST.fetch_add(1, Ordering::Relaxed);
            return;
        }
    };
    match book.scenes[at].1.take() {
        Some((first, before, then)) if first != turn.title => {
            let pair = if turn.title { (records.max(then), nanos, before) } else { (records.max(then), before, nanos) };
            if book.pairs.len() < PAIRS {
                book.pairs.push(pair);
            } else {
                PAIRS_PAST.fetch_add(1, Ordering::Relaxed);
            }
        }
        _ => book.scenes[at].1 = Some((turn.title, nanos, records)),
    }
}

/// Of a set of pairs: their count, the medians of the title's time and
/// of ours, the mean of ours less the title's and the half width of
/// its interval at 95 % (1.96 standard errors of the paired
/// difference). Nanoseconds.
pub(super) fn summary(pairs: &[Pair]) -> (usize, u64, u64, i64, u64) {
    let n = pairs.len();
    if n == 0 {
        return (0, 0, 0, 0, 0);
    }
    let median = |mut all: Vec<u64>| {
        all.sort_unstable();
        (all[(n - 1) / 2] + all[n / 2]) / 2
    };
    let differences: Vec<f64> = pairs.iter().map(|(_, title, ours)| *ours as f64 - *title as f64).collect();
    let mean = differences.iter().sum::<f64>() / n as f64;
    let spread = if n > 1 { (differences.iter().map(|d| (d - mean) * (d - mean)).sum::<f64>() / (n - 1) as f64).sqrt() } else { 0.0 };
    let half = 1.96 * spread / (n as f64).sqrt();
    (n, median(pairs.iter().map(|p| p.1).collect()), median(pairs.iter().map(|p| p.2).collect()), mean.round() as i64, half.round() as u64)
}

fn walks(kind: usize, size: usize) -> Sum {
    let [n, _, sum, squares] = std::array::from_fn(|k| WALKS[kind][size][k].load(Ordering::Relaxed) as f64);
    Sum { n, sum, squares }
}

/// A line to read: a mean in milliseconds, its count, and what it is
/// less than the title's and than ours without the composites' lines, each with the
/// half width of its interval at 95 %.
fn read(out: &mut String, name: &str, key: &str, all: &[Sum; KINDS.len()], kind: usize) {
    const MS: f64 = 1e-6;
    let it = all[kind];
    let ((title, title_half), (alone, alone_half)) = (it.less(all[0]), it.less(all[1]));
    let _ = writeln!(
        out,
        "{name}\t{key}\tmean {:.4} ms, count {}, less the title's {:+.4} +-{:.4} ms, less ours without the composites' lines {:+.4} +-{:.4} ms",
        it.mean() * MS,
        it.n,
        title * MS,
        title_half * MS,
        alone * MS,
        alone_half * MS
    );
}

pub(super) fn lines(out: &mut String) {
    for (kind, name) in KINDS.iter().enumerate() {
        for size in 0..=SIZES.len() {
            for (sum, what) in WALKS[kind][size].iter().zip(SUMS) {
                let _ = writeln!(out, "walk-by-turn-{what}\t{name}-{}\t{}", size_name(size), sum.load(Ordering::Relaxed));
            }
        }
    }
    // To read, by size of scene: the walk's time by turn.
    for size in 0..=SIZES.len() {
        let all: [Sum; KINDS.len()] = std::array::from_fn(|kind| walks(kind, size));
        for (kind, name) in KINDS.iter().enumerate() {
            read(out, "walk-to-read", &format!("{}-{name}", size_name(size)), &all, kind);
        }
    }
    let book = book();
    for (kind, name) in KINDS.iter().enumerate() {
        read(out, "frame-walks-first-begin-to-last-end-to-read", name, &book.spans, kind);
        read(out, "frame-first-walk-to-the-next-frames-to-read", name, &book.periods, kind);
    }
    let _ = writeln!(out, "frames-longer-than-250-ms-left-out\t-\t{}", FRAMES_LEFT_OUT.load(Ordering::Relaxed));
    let mut sets: Vec<(String, Vec<Pair>)> = (0..=SIZES.len()).map(|size| (size_name(size), book.pairs.iter().filter(|p| size_of(p.0) == size).copied().collect())).collect();
    sets.push(("all-sizes".into(), book.pairs.clone()));
    for (name, pairs) in &sets {
        let (n, title, ours, mean, half) = summary(pairs);
        let _ = writeln!(out, "title-against-ours-pairs\t{name}\t{n}");
        let _ = writeln!(out, "title-against-ours-title-median-nanoseconds\t{name}\t{title}");
        let _ = writeln!(out, "title-against-ours-ours-median-nanoseconds\t{name}\t{ours}");
        let _ = writeln!(out, "title-against-ours-mean-of-ours-less-title-nanoseconds\t{name}\t{mean}");
        let _ = writeln!(out, "title-against-ours-half-interval-95-nanoseconds\t{name}\t{half}");
        let _ = writeln!(
            out,
            "title-against-ours-to-read\t{name}\tpairs {n}, median the title's {:.4} ms, ours with the helper {:.4} ms, ours less the title's {:+.4} +-{:.4} ms",
            title as f64 * 1e-6,
            ours as f64 * 1e-6,
            mean as f64 * 1e-6,
            half as f64 * 1e-6
        );
    }
    let _ = writeln!(out, "title-against-ours-pairs-not-kept\t-\t{}", PAIRS_PAST.load(Ordering::Relaxed));
    let _ = writeln!(out, "pair-walks-of-scenes-past-the-table\t-\t{}", SCENES_PAST.load(Ordering::Relaxed));
}
