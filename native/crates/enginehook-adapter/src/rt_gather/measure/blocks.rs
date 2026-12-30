//! The times of our walks block by block, in a run by turns: how long the walk's
//! thread waited for a block's look or made it, and how long the block's
//! commit took, by the walk's help and by who had looked at the block:
//! the walk's own thread, whose cache the look has just filled, or a
//! helper on another processor; and the commit by the block's place in
//! the walk. Apart, the looks the commit made again.
//! Three readings of the clock a block of 64 records and two a look made
//! again; the sums are added once a walk. Walks of one block are left out.

use std::cell::Cell;
use std::fmt::Write as _;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::super::helpers::Help;
use super::super::ours::Watch;
use super::arms::{self, Arms};
use super::turns::Sum;

/// Looks the commit made again, and their nanoseconds.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub(super) struct Made {
    pub looks: u64,
    pub nanos: u64,
}

impl Made {
    /// With `looks` more, begun at `from` and over now.
    pub fn and(self, looks: u64, from: Instant) -> Self {
        Self { looks: self.looks + looks, nanos: self.nanos + from.elapsed().as_nanos() as u64 }
    }
}

/// The blocks of one kind.
#[derive(Clone, Copy, Default, Debug, PartialEq)]
struct Kind {
    records: u64,
    /// Nanoseconds until a block's look was there.
    look: u64,
    /// By block, the commit's nanoseconds without the looks made again.
    commit: Sum,
    again: Made,
}

/// One walk's blocks: looked at by its own thread, by a helper.
#[derive(Default)]
pub(super) struct Times {
    kinds: Cell<[Kind; 2]>,
    begun: Cell<Option<Instant>>,
    /// Until the block's look was there, and since when it is.
    look: Cell<Duration>,
    looked: Cell<Option<Instant>>,
    remade: Cell<Made>,
    /// Blocks committed so far, and their commit by place.
    blocks: Cell<usize>,
    places: Cell<Places>,
    /// What of it the title's functions of whole records were, by place.
    arms: Cell<arms::Places>,
}

/// The commit by who looked at the block and by its place in the walk:
/// the first four apart, then up to each of these.
pub(super) const UP_TO: [usize; 6] = [0, 1, 2, 3, 7, 15];
type Places = [[Sum; UP_TO.len() + 1]; 2];

/// The first block of a place.
pub(super) fn first_of(place: usize) -> usize {
    if place == 0 { 0 } else { UP_TO[place - 1] + 1 }
}

/// What the walks of ours were handed, as the file names it.
const HELPS: [(Help, &str); 3] = [(Help::Nothing, "no-helper"), (Help::Unasked, "composites-not-asked"), (Help::Whole, "whole")];
const BY: [&str; 2] = ["by-the-walks-thread", "by-a-helper"];

struct Walks {
    walks: [u64; HELPS.len()],
    blocks: [[Kind; 2]; HELPS.len()],
    places: [Places; HELPS.len()],
    arms: [arms::Places; HELPS.len()],
}

const NO_SUM: Sum = Sum { n: 0.0, sum: 0.0, squares: 0.0 };
const NONE: Kind = Kind { records: 0, look: 0, commit: NO_SUM, again: Made { looks: 0, nanos: 0 } };
/// Locked once a walk, after its last block.
static WALKS: Mutex<Walks> = Mutex::new(Walks {
    walks: [0; HELPS.len()],
    blocks: [[NONE; 2]; HELPS.len()],
    places: [[[NO_SUM; UP_TO.len() + 1]; 2]; HELPS.len()],
    arms: [[arms::NONE; UP_TO.len() + 1]; HELPS.len()],
});

impl Times {
    /// A block committed; `here`: the walk's own thread had looked at it.
    fn block(&self, here: bool, records: u64, look: Duration, commit: Duration, again: Made, given: &Arms) {
        let mut kinds = self.kinds.get();
        let kind = &mut kinds[usize::from(!here)];
        kind.records += records;
        kind.look += look.as_nanos() as u64;
        kind.commit.add((commit.as_nanos() as u64).saturating_sub(again.nanos));
        kind.again = Made { looks: kind.again.looks + again.looks, nanos: kind.again.nanos + again.nanos };
        self.kinds.set(kinds);
        let block = self.blocks.replace(self.blocks.get() + 1);
        let place = UP_TO.partition_point(|up_to| *up_to < block);
        let mut arms = self.arms.get();
        arms::add(&mut arms[place], given);
        self.arms.set(arms);
        let mut places = self.places.get();
        places[usize::from(!here)][place].add((commit.as_nanos() as u64).saturating_sub(again.nanos));
        self.places.set(places);
    }

    /// The walk is over; it was handed `help`.
    pub fn done(self, help: Help) {
        let Some(help) = HELPS.iter().position(|(is, _)| *is == help) else { return };
        let mut all = WALKS.lock().unwrap_or_else(PoisonError::into_inner);
        all.walks[help] += 1;
        for (sum, add) in all.places[help].iter_mut().flatten().zip(self.places.get().iter().flatten()) {
            *sum = sum.with(*add);
        }
        for (sum, add) in all.arms[help].iter_mut().zip(&self.arms.get()) {
            arms::add(sum, add);
        }
        for (sum, kind) in all.blocks[help].iter_mut().zip(self.kinds.get()) {
            sum.records += kind.records;
            sum.look += kind.look;
            sum.commit = sum.commit.with(kind.commit);
            sum.again = Made { looks: sum.again.looks + kind.again.looks, nanos: sum.again.nanos + kind.again.nanos };
        }
    }
}

impl Watch for Times {
    fn begin(&self) {
        self.begun.set(Some(Instant::now()));
    }
    fn looked(&self) {
        let now = Instant::now();
        self.look.set(self.begun.get().map_or(Duration::ZERO, |begun| now - begun));
        self.looked.set(Some(now));
    }
    fn again<R>(&self, look: impl FnOnce() -> R) -> R {
        let from = Instant::now();
        let seen = look();
        self.remade.set(self.remade.get().and(1, from));
        seen
    }
    fn committed(&self, here: bool, records: u64) {
        let commit = self.looked.get().map_or(Duration::ZERO, |looked| looked.elapsed());
        self.block(here, records, self.look.get(), commit, self.remade.take(), &arms::take());
    }
}

pub(super) fn lines(out: &mut String) {
    let (walks, blocks, places, given) = {
        let all = WALKS.lock().unwrap_or_else(PoisonError::into_inner);
        (all.walks, all.blocks, all.places, all.arms)
    };
    let per = |x: f64, by: u64| if by > 0 { x / by as f64 } else { 0.0 };
    for ((kinds, (_, help)), n) in blocks.iter().zip(HELPS).zip(walks) {
        for ((by, kind), alone) in BY.iter().zip(kinds).zip(&blocks[1]) {
            let (less, half) = kind.commit.less(alone.commit);
            let _ = writeln!(
                out,
                "block-to-read\t{help}-looked-at-{by}\twalks {n}, a walk: {:.1} blocks, {:.0} records, until the look was there {:.4} ms, commit {:.4} ms, looks made again {:.1} in {:.4} ms; a block's commit {:.3} us, less the same without the composites' lines {less_us:+.3} +-{half_us:.3} us; {:.1} ns a record",
                per(kind.commit.n, n),
                per(kind.records as f64, n),
                per(kind.look as f64, n) * 1e-6,
                per(kind.commit.sum, n) * 1e-6,
                per(kind.again.looks as f64, n),
                per(kind.again.nanos as f64, n) * 1e-6,
                kind.commit.mean() * 1e-3,
                per(kind.commit.sum, kind.records),
                less_us = less * 1e-3,
                half_us = half * 1e-3,
            );
        }
    }
    for (by_who, (_, help)) in places.iter().zip(HELPS) {
        for (by, sums) in BY.iter().zip(by_who) {
            for (place, sum) in sums.iter().enumerate() {
                let _ = writeln!(out, "block-place-to-read\t{help}-looked-at-{by}-from-block-{}\tblocks {}, a block's commit {:.3} us", first_of(place), sum.n, sum.mean() * 1e-3);
            }
        }
    }
    for ((by_who, given), (_, help)) in places.iter().zip(&given).zip(HELPS) {
        let blocks = std::array::from_fn(|place| {
            let sum = by_who[0][place].with(by_who[1][place]);
            (sum.n, sum.sum)
        });
        arms::lines(out, help, &blocks, given);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blocks_times_go_to_who_looked_at_it_and_the_looks_made_again_are_apart() {
        let us = Duration::from_micros;
        let walk = Times::default();
        walk.block(true, 64, us(40), us(30), Made::default(), &arms::NONE);
        walk.block(true, 60, us(60), us(50), Made { looks: 2, nanos: 10_000 }, &arms::NONE);
        walk.done(Help::Unasked);
        let helped = Times::default();
        helped.block(false, 64, us(1), us(45), Made { looks: 1, nanos: 5_000 }, &[Made { looks: 2, nanos: 20_000 }, arms::NONE[0], arms::NONE[0], arms::NONE[0]]);
        helped.done(Help::Whole);
        let mut out = String::new();
        lines(&mut out);
        for line in [
            "block-to-read\tcomposites-not-asked-looked-at-by-the-walks-thread\twalks 1, a walk: 2.0 blocks, 124 records, until the look was there 0.1000 ms, commit 0.0700 ms, looks made again 2.0 in 0.0100 ms; a block's commit 35.000 us, less the same without the composites' lines +0.000 +-",
            "block-to-read\tcomposites-not-asked-looked-at-by-a-helper\twalks 1, a walk: 0.0 blocks, 0 records, ",
            "block-to-read\twhole-looked-at-by-a-helper\twalks 1, a walk: 1.0 blocks, 64 records, until the look was there 0.0010 ms, commit 0.0400 ms, looks made again 1.0 in 0.0050 ms; a block's commit 40.000 us, less the same without the composites' lines +40.000 +-",
            "block-place-to-read\tcomposites-not-asked-looked-at-by-the-walks-thread-from-block-1\tblocks 1, a block's commit 40.000 us\n",
            "block-place-to-read\twhole-looked-at-by-a-helper-from-block-0\tblocks 1, a block's commit 40.000 us\n",
            "block-arms-to-read\twhole-from-block-0\tblocks 1, a block: commit 40.000 us, of it composites 2.000 in 20.000 us (10.000 each), ",
        ] {
            assert!(out.contains(line), "{line} in {out}");
        }
    }
}
