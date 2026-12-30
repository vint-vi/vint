//! What the helper gives a walk and what it costs. Each sum is added to
//! once a walk or once a wake, never at a record or a call.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;

use enginehook_rt_gather::handover::Waited;
use enginehook_rt_gather::title::unanswered;

use super::super::helpers::Without;

const NAMES: [&str; 7] = ["walks", "blocks", "blocks-the-helper-looked-at", "answers-dropped", "close-nanoseconds", "close-turns", "close-sleeps"];
static SUMS: [AtomicU64; NAMES.len()] = [const { AtomicU64::new(0) }; NAMES.len()];
static LATE: [AtomicU64; unanswered::NAMES.len()] = [const { AtomicU64::new(0) }; unanswered::NAMES.len()];
/// The longest close, in nanoseconds.
static LONGEST: AtomicU64 = AtomicU64::new(0);
/// The helper's time inside walks, from its first claim of a walk to its
/// last block's end; its wakes, and those that found no block left.
static INSIDE: AtomicU64 = AtomicU64::new(0);
static WAKES: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
const WITHOUT: [(Without, &str); 3] =
    [(Without::NoDeskFree, "no-desk-free"), (Without::MoreBlocksThanTheBoard, "more-blocks-than-the-board"), (Without::OneBlock, "one-block")];
static WALKS_WITHOUT: [AtomicU64; WITHOUT.len()] = [const { AtomicU64::new(0) }; WITHOUT.len()];

/// The helper was inside one walk for so long.
pub(in super::super) fn inside(time: Duration) {
    INSIDE.fetch_add(time.as_nanos() as u64, Relaxed);
}

/// The helper was woken; `looked`: it found a block.
pub(in super::super) fn woke(looked: bool) {
    WAKES[0].fetch_add(1, Relaxed);
    WAKES[1].fetch_add(u64::from(!looked), Relaxed);
}

/// A walk that was to have the helper runs without.
pub(in super::super) fn without(why: Without) {
    if let Some(at) = WITHOUT.iter().position(|(is, _)| *is == why) {
        WALKS_WITHOUT[at].fetch_add(1, Relaxed);
    }
}

/// A walk of `blocks` with the helper is over: the walk's thread made
/// `own` looks, `dropped` of them of blocks the helper held.
pub(in super::super) fn closed(blocks: u64, own: u64, dropped: u64, close: Duration, waited: Waited, late: [u32; 4]) {
    let close = close.as_nanos() as u64;
    // A block the walk's thread looked at twice counts once.
    let by_helper = blocks - (own - dropped).min(blocks);
    for (sum, add) in SUMS.iter().zip([1, blocks, by_helper, dropped, close, waited.turns, waited.sleeps.into()]) {
        sum.fetch_add(add, Relaxed);
    }
    for (sum, add) in LATE.iter().zip(late) {
        sum.fetch_add(add.into(), Relaxed);
    }
    LONGEST.fetch_max(close, Relaxed);
}

pub(super) fn lines(out: &mut String) {
    let _ = writeln!(out, "helper-wakes\t-\t{}", WAKES[0].load(Relaxed));
    let _ = writeln!(out, "helper-wakes-that-found-no-block\t-\t{}", WAKES[1].load(Relaxed));
    for ((_, why), sum) in WITHOUT.iter().zip(&WALKS_WITHOUT) {
        let _ = writeln!(out, "walks-without-their-helper\t{why}\t{}", sum.load(Relaxed));
    }
    for (what, sum) in NAMES.iter().zip(&SUMS) {
        let _ = writeln!(out, "helped-walk\t{what}\t{}", sum.load(Relaxed));
    }
    let _ = writeln!(out, "helped-walk\tlongest-close-nanoseconds\t{}", LONGEST.load(Relaxed));
    let _ = writeln!(out, "helped-walk\thelper-nanoseconds-inside\t{}", INSIDE.load(Relaxed));
    for (what, sum) in unanswered::NAMES.iter().zip(&LATE) {
        let _ = writeln!(out, "helped-walk-records-left-for\t{what}\t{}", sum.load(Relaxed));
    }
    let [walks, blocks, by_helper, dropped, close, _, sleeps] = std::array::from_fn(|k| SUMS[k].load(Relaxed) as f64);
    let per = |x: f64| if walks > 0.0 { x / walks } else { 0.0 };
    let _ = writeln!(
        out,
        "helper-to-read\t-\twalks {walks}, a walk: {:.1} blocks, {:.1} looked at by the helper, {:.3} answers dropped, the close {:.2} us (longest {:.1} us, {sleeps} slept), the helper was inside {:.4} ms",
        per(blocks),
        per(by_helper),
        per(dropped),
        per(close) * 1e-3,
        LONGEST.load(Relaxed) as f64 * 1e-3,
        per(INSIDE.load(Relaxed) as f64) * 1e-6
    );
}
