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
