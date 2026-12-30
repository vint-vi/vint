//! The time of our walks inside the title's functions that do a whole
//! record, by the arm and by the place of the record's block in the walk:
//! what a block that is dear for its place holds.
//! Two readings of the clock around each such call, some sixty a walk; the
//! sums are this thread's until the walk's end.

use std::cell::Cell;
use std::fmt::Write as _;
use std::time::Instant;

use enginehook_rt_gather::entry::Unported;

use super::blocks::{first_of, Made, UP_TO};
use super::nth;

/// The arms told apart, as the file names them.
pub(super) const ARMS: [&str; 4] = ["composites", "kinds 0 and 15h", "simple models", "other kinds"];

/// The calls of each arm and their nanoseconds.
pub(super) type Arms = [Made; ARMS.len()];
/// The same by the block's place.
pub(super) type Places = [Arms; UP_TO.len() + 1];

pub(super) const NONE: Arms = [Made { looks: 0, nanos: 0 }; ARMS.len()];

thread_local! {
    static SINCE: Cell<Arms> = const { Cell::new(NONE) };
}

fn of(arm: Unported) -> usize {
    match arm {
        Unported::Composite => 0,
        Unported::Kind0Or21 => 1,
        Unported::SimpleModel => 2,
        Unported::Kind25 | Unported::Kind8 | Unported::Kind2 | Unported::Kind23 => 3,
    }
}

/// Runs the title's function of `arm`, timed; `left`: the instances and
/// the build records there are.
pub(in super::super) fn given<R>(arm: Unported, left: impl Fn() -> [u64; 2], call: impl FnOnce() -> R) -> R {
    let before = left();
    let from = Instant::now();
    let answer = call();
    let mut arms = SINCE.get();
    let arm = of(arm);
    let sum = arms[arm].and(1, from);
    let nanos = sum.nanos - arms[arm].nanos;
    arms[arm] = sum;
    SINCE.set(arms);
    let after = left();
    nth::call(arm, nanos, [after[0].wrapping_sub(before[0]) & 0xFFFF_FFFF, after[1].wrapping_sub(before[1]) & 0xFFFF]);
    answer
}

/// The calls since the last time this was asked, on this thread.
pub(super) fn take() -> Arms {
    SINCE.replace(NONE)
}

pub(super) fn add(sums: &mut Arms, more: &Arms) {
    for (sum, more) in sums.iter_mut().zip(more) {
        *sum = Made { looks: sum.looks + more.looks, nanos: sum.nanos + more.nanos };
    }
}

/// The lines of the walks with `help`: `blocks` by place, their commit's
/// nanoseconds, and what of it the arms were.
pub(super) fn lines(out: &mut String, help: &str, blocks: &[(f64, f64); UP_TO.len() + 1], places: &Places) {
    for (place, ((n, commit), arms)) in blocks.iter().zip(places).enumerate().filter(|(_, ((n, _), _))| *n > 0.0) {
        let _ = write!(out, "block-arms-to-read\t{help}-from-block-{}\tblocks {n}, a block: commit {:.3} us, of it", first_of(place), commit / n * 1e-3);
        for (name, arm) in ARMS.iter().zip(arms) {
            let each = if arm.looks > 0 { arm.nanos as f64 / arm.looks as f64 } else { 0.0 };
            let _ = write!(out, " {name} {:.3} in {:.3} us ({:.3} each),", arm.looks as f64 / n, arm.nanos as f64 / n * 1e-3, each * 1e-3);
        }
        let rest = commit - arms.iter().map(|arm| arm.nanos as f64).sum::<f64>();
        let _ = writeln!(out, " the rest {:.3} us", rest / n * 1e-3);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_blocks_commit_is_told_apart_by_the_titles_functions_in_it() {
        assert_eq!((given(Unported::Composite, || [0; 2], || 7), given(Unported::Kind2, || [0; 2], || 8)), (7, 8));
        let seen = take();
        assert_eq!(seen.map(|arm| arm.looks), [1, 0, 0, 1]);
        assert_eq!(take(), NONE, "taken once");
        let mut places: Places = [NONE; UP_TO.len() + 1];
        add(&mut places[0], &[Made { looks: 3, nanos: 30_000 }, Made { looks: 1, nanos: 4_000 }, NONE[0], NONE[0]]);
        add(&mut places[0], &[Made { looks: 1, nanos: 10_000 }, NONE[0], NONE[0], NONE[0]]);
        let mut blocks = [(0.0, 0.0); UP_TO.len() + 1];
        blocks[0] = (2.0, 60_000.0);
        let mut out = String::new();
        lines(&mut out, "whole", &blocks, &places);
        assert_eq!(out, "block-arms-to-read\twhole-from-block-0\tblocks 2, a block: commit 30.000 us, of it composites 2.000 in 20.000 us (10.000 each), kinds 0 and 15h 0.500 in 2.000 us (4.000 each), simple models 0.000 in 0.000 us (0.000 each), other kinds 0.000 in 0.000 us (0.000 each), the rest 8.000 us\n");
    }
}
