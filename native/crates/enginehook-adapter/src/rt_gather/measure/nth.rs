//! Why a title's function of whole records is dearer at a walk's begin:
//! its calls by their place among the walk's calls of the same arm, with
//! what each made (instances, build records), and apart for a walk that
//! begins right after another one on the same thread, whose code and
//! shared data are still near.
//! Cold code or shared data: the first calls are dear and the next are
//! not, and only after a pause. Particular entities: a call's time goes
//! with what it made, whatever its place.

use std::cell::{Cell, RefCell};
use std::fmt::Write as _;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::arms::ARMS;

/// A walk begins right after another when so little is between them.
const RIGHT_AFTER: Duration = Duration::from_micros(200);
const BEGINS: [&str; 2] = ["after-a-pause", "right-after-a-walk"];
/// The calls of an arm by place: up to each of these, and the rest.
const UP_TO: [u32; 5] = [1, 2, 4, 8, 16];

/// Calls, their nanoseconds, the instances and the build records made.
type Row = [u64; 4];
type Table = [[Row; UP_TO.len() + 1]; ARMS.len()];
const NONE: Table = [[[0; 4]; UP_TO.len() + 1]; ARMS.len()];

thread_local! {
    static ENDED: Cell<Option<Instant>> = const { Cell::new(None) };
    static CALLS: Cell<[u32; ARMS.len()]> = const { Cell::new([0; ARMS.len()]) };
    static WALK: RefCell<Table> = const { RefCell::new(NONE) };
}
/// Locked once a walk, after its last record.
static WALKS: Mutex<([u64; BEGINS.len()], [Table; BEGINS.len()])> = Mutex::new(([0; BEGINS.len()], [NONE; BEGINS.len()]));

/// One walk of ours on this thread, `walk`.
pub(super) fn walk<R>(walk: impl FnOnce() -> R) -> R {
    let begin = usize::from(ENDED.get().is_some_and(|ended| ended.elapsed() < RIGHT_AFTER));
    CALLS.set([0; ARMS.len()]);
    let answer = walk();
    let table = WALK.replace(NONE);
    {
        let mut all = WALKS.lock().unwrap_or_else(PoisonError::into_inner);
        all.0[begin] += 1;
        for (sum, add) in all.1[begin].iter_mut().flatten().flatten().zip(table.iter().flatten().flatten()) {
            *sum += add;
        }
    }
    ended();
    answer
}

/// A walk is over on this thread, ours or the title's.
pub(super) fn ended() {
    ENDED.set(Some(Instant::now()));
}

/// The next call of `arm`: its nanoseconds and what it made.
pub(super) fn call(arm: usize, nanos: u64, made: [u64; 2]) {
    let mut calls = CALLS.get();
    calls[arm] += 1;
    CALLS.set(calls);
    WALK.with_borrow_mut(|table| {
        let row = &mut table[arm][UP_TO.partition_point(|up_to| *up_to < calls[arm])];
        for (sum, add) in row.iter_mut().zip([1, nanos, made[0], made[1]]) {
            *sum += add;
        }
    });
}

pub(super) fn lines(out: &mut String) {
    let (walks, tables) = {
        let all = WALKS.lock().unwrap_or_else(PoisonError::into_inner);
        (all.0, all.1)
    };
    for ((begin, walks), table) in BEGINS.iter().zip(walks).zip(&tables) {
        for (arm, rows) in ARMS.iter().zip(table) {
            for (place, [calls, nanos, instances, records]) in rows.iter().enumerate().filter(|(_, row)| row[0] > 0) {
                let from = if place == 0 { 1 } else { UP_TO[place - 1] + 1 };
                let (n, us) = (*calls as f64, *nanos as f64 * 1e-3);
                let _ = writeln!(
                    out,
                    "nth-call-to-read\t{begin}-{arm}-from-call-{from}\twalks {walks}, calls {calls}: {:.3} us each, {:.2} instances and {:.2} build records each, {:.3} us an instance",
                    us / n,
                    *instances as f64 / n,
                    *records as f64 / n,
                    if *instances > 0 { us / *instances as f64 } else { 0.0 },
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_call_is_kept_by_its_place_in_the_walk_and_by_what_was_before_the_walk() {
        walk(|| {
            call(0, 9_000, [3, 1]);
            call(1, 1_000, [0, 0]);
            call(0, 4_000, [2, 0]);
            call(0, 2_000, [1, 0]);
            call(0, 4_000, [2, 0]);
        });
        // Right after: a place of its own, and the count of calls is new.
        ENDED.set(Some(Instant::now() + Duration::from_secs(60)));
        walk(|| call(0, 2_000, [2, 0]));
        let mut out = String::new();
        lines(&mut out);
        for line in [
            "nth-call-to-read\tafter-a-pause-composites-from-call-1\twalks 1, calls 1: 9.000 us each, 3.00 instances and 1.00 build records each, 3.000 us an instance\n",
            "nth-call-to-read\tafter-a-pause-composites-from-call-2\twalks 1, calls 1: 4.000 us each, 2.00 ",
            "nth-call-to-read\tafter-a-pause-composites-from-call-3\twalks 1, calls 2: 3.000 us each, 1.50 instances and 0.00 build records each, 2.000 us an instance\n",
            "nth-call-to-read\tafter-a-pause-kinds 0 and 15h-from-call-1\twalks 1, calls 1: 1.000 us each, 0.00 instances and 0.00 build records each, 0.000 us an instance\n",
            "nth-call-to-read\tright-after-a-walk-composites-from-call-1\twalks 1, calls 1: 2.000 us each, 2.00 ",
        ] {
            assert!(out.contains(line), "{line} in {out}");
        }
    }
}
