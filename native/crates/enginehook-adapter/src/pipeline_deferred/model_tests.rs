//! Every order of the steps on one entry: the recorder that missed it in the
//! title's cache, a second recorder that draws with it, the portrait, and the
//! threads that run jobs.

use std::collections::HashSet;

use super::rows::{Begin, End, NEVER, State, Want, begin, end, posted, want};
use super::{SYNC, TWICE, UNPOSTED};

/// Where a thread that runs creates stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Run {
    /// Nothing to do, or done.
    Idle,
    /// About to begin, or waiting for another's create.
    Coming,
    /// In the title's create.
    In { may_wait: bool },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct World {
    row: Option<State>,
    /// The entry's pipeline.
    made: bool,
    /// The recorder that missed has not posted, or not begun, its create.
    missed: bool,
    /// Its create is a job (else its own, synchronous one).
    job: bool,
    /// Jobs posted and not taken.
    jobs: u8,
    /// A draw was left out and none drew since.
    left: bool,
    /// The create was put off once: the title would have the pipeline.
    was_off: bool,
    /// The portrait has not come yet.
    portrait: bool,
    /// The missing recorder, two job threads, the portrait's thread, and the
    /// second recorder.
    runs: [Run; 5],
}

fn runs_one(run: Run) -> bool {
    matches!(run, Run::In { .. })
}

/// Every state one step leads to.
fn next(w: World, history: bool) -> Vec<World> {
    let mut all = Vec::new();
    let mut to = |f: &dyn Fn(&mut World)| {
        let mut n = w;
        f(&mut n);
        all.push(n);
    };
    if w.missed {
        to(&|n| {
            n.missed = false;
            if n.job {
                posted(&mut n.row).unwrap();
                n.jobs += 1;
            } else {
                n.runs[0] = Run::Coming;
            }
        });
    }
    // A draw of either recorder, when it does not stand in an earlier one.
    for at in [0, 4] {
        if w.made || w.runs[at] != Run::Idle || (at == 0 && w.missed) {
            continue;
        }
        to(&|n| match want(&mut n.row, 1).unwrap() {
            Want::Coming => {
                assert!(!w.was_off, "a put-off pipeline left a draw out: {w:?}");
                n.left = true;
            }
            Want::Make => n.runs[at] = Run::Coming,
            Want::Done => panic!("done without a pipeline: {w:?}"),
        });
    }
    if w.made && w.left {
        to(&|n| n.left = false);
    }
    if w.portrait && !w.made {
        to(&|n| {
            n.portrait = false;
            want(&mut n.row, 1).unwrap();
            n.runs[3] = Run::Coming;
        });
    }
    for at in 0..5 {
        match w.runs[at] {
            Run::Idle if (at == 1 || at == 2) && w.jobs > 0 => to(&|n| {
                n.jobs -= 1;
                n.runs[at] = Run::Coming;
            }),
            Run::Idle => {}
            Run::Coming => match begin(&mut { w.row }) {
                Begin::Join => assert!(w.runs.into_iter().any(runs_one), "a wait nobody ends: {w:?}"),
                Begin::Over => to(&|n| {
                    assert!(n.made);
                    n.runs[at] = Run::Idle;
                }),
                Begin::Run { may_wait } => to(&|n| {
                    assert!(!n.made && !n.runs.into_iter().any(runs_one), "a second create: {w:?}");
                    begin(&mut n.row);
                    n.runs[at] = Run::In { may_wait };
                }),
            },
            Run::In { may_wait } => to(&|n| {
                let not_yet = may_wait && history;
                n.made = !not_yet;
                n.runs[at] = match end(&mut n.row, not_yet).unwrap() {
                    End::Over => {
                        n.was_off = not_yet;
                        Run::Idle
                    }
                    End::Again => Run::In { may_wait: false },
                };
            }),
        }
    }
    all
}

#[test]
fn every_order_ends_with_one_create_and_no_draw_forgotten() {
    for (history, job) in [(false, false), (false, true), (true, false), (true, true)] {
        let start = World { row: None, made: false, missed: true, job, jobs: 0, left: false, was_off: false, portrait: true, runs: [Run::Idle; 5] };
        let (mut seen, mut open) = (HashSet::from([start]), vec![start]);
        let mut deferred = false;
        while let Some(world) = open.pop() {
            assert_eq!(world.made, world.row == Some(State::Done), "{world:?}");
            deferred |= world.row == Some(State::Deferred);
            let idle = world.jobs == 0 && !world.missed && world.runs == [Run::Idle; 5];
            // Nothing runs or waits any more: only a pipeline nobody drew with
            // may still be missing.
            assert!(!idle || world.made || (!world.left && world.row == Some(State::Deferred)), "a draw forgotten: {world:?}");
            for step in next(world, history) {
                if seen.insert(step) {
                    open.push(step);
                }
            }
        }
        assert_eq!(deferred, history && job, "only a job may be put off");
        assert!(seen.len() > 20, "{}", seen.len());
    }
}

#[test]
fn what_cannot_be_stops_by_name() {
    for state in [State::Posted { wanted: false }, State::Deferred] {
        assert_eq!(posted(&mut Some(state)), Err(TWICE));
    }
    assert_eq!(end(&mut Some(State::Making { may_wait: false, wanted: true, owed: false }), true), Err(SYNC));
    assert_eq!(end(&mut None, false), Err(SYNC));
    let mut row = None;
    assert_eq!(want(&mut row, 10), Ok(Want::Coming));
    assert_eq!(want(&mut row, 10 + NEVER), Ok(Want::Coming), "the first ask counts");
    assert_eq!(want(&mut row, 11 + NEVER), Err(UNPOSTED));
}
