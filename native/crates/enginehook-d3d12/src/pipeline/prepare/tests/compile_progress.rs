// VINT, 2026-12-30. Map the native renderer to VINT's on-screen display.
use super::super::compiling::{Compile, Shape, Stages};
use super::*;

#[test]
fn the_guards_move_the_counts() {
    let done = snapshot().done;
    let name = crate::pipeline::make::driver_key::KeyHasher::new(b"the notice").finish();
    let shape = Shape { kind: "test", bytes: [1, 2, 0], stages: Stages::Keys([None; 3]), form: None };
    let create = Compile::title(&name, shape);
    // One the driver answers from its cache never shows; one it compiles does.
    std::thread::sleep(LONG * 2);
    assert!(active() && snapshot().in_flight >= 1);
    drop(create);
    assert!(snapshot().done > done);
}

#[test]
fn a_walk_compile_is_counted_beside_the_walk() {
    compile_started(Origin::Walk);
    // The walk's own compiles show beside its queue, not as title work.
    assert!(snapshot().walk_in_flight >= 1);
    compile_finished(Origin::Walk, LONG);
}

#[test]
fn progress_counts_jobs_once_across_the_walk_and_live_requests() {
    let jobs = Requests::new();
    assert_eq!(jobs.progress(0, 0, 0), Progress::default());
    jobs.started(Origin::Walk);
    assert_eq!(jobs.progress(2, 5, 1), Progress { done: 2, total: 5, known: 1 });
    jobs.started(Origin::Title);
    jobs.started(Origin::Variant);
    jobs.started(Origin::Ahead);
    jobs.ended(Origin::Walk);
    jobs.ended(Origin::Title);
    assert_eq!(jobs.progress(3, 5, 2), Progress { done: 4, total: 8, known: 2 });
    jobs.ended(Origin::Ahead);
    jobs.ended(Origin::Variant);
    assert_eq!(jobs.progress(5, 5, 2), Progress { done: 8, total: 8, known: 2 });
    // More work after the first list settles, both derived and on demand.
    jobs.started(Origin::Title);
    assert_eq!(jobs.progress(5, 8, 2), Progress { done: 8, total: 12, known: 2 });
}

#[test]
fn progress_stays_bounded_on_racing_samples() {
    let jobs = Requests::new();
    jobs.ended(Origin::Title);
    assert_eq!(jobs.progress(12, 11, 1000), Progress { done: 13, total: 13, known: 1000 });
    assert_eq!(jobs.progress(u64::MAX, u64::MAX, 0).total, u64::MAX);
}
