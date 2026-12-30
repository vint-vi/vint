use super::*;

const A: Id = Id::Pso(1);
const B: Id = Id::Pso(2);
const C: Id = Id::Pso(3);

#[test]
fn what_was_begun_and_not_ended_is_left_for_the_parent_and_the_next_walk() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("card.walked");
    let me = std::process::id();
    assert!(unfinished(&marker, me).is_empty(), "no walk yet");
    let walk = Attempts::begin(&marker).unwrap();
    assert!(!walk.suspects(A));
    // Each thread writes of what it began itself.
    std::thread::scope(|scope| {
        for id in [A, B, C] {
            let walk = &walk;
            scope.spawn(move || {
                walk.begun(id);
                if id != A {
                    walk.asked(&DriverKey(30));
                }
                if id == B {
                    walk.ended();
                }
            });
        }
    });
    let mut open = unfinished(&marker, me);
    open.sort_unstable_by_key(|open| open.recipe);
    assert_eq!(open, [Open { recipe: 1, key: None }, Open { recipe: 3, key: Some(DriverKey(30)) }]);
    assert!(unfinished(&marker, me + 1).is_empty(), "another process's walk");
    // The process dies here; the next walk asks for these first.
    drop(walk);
    let next = Attempts::begin(&marker).unwrap();
    assert!(next.suspects(A) && !next.suspects(B) && next.suspects(C) && !next.suspects(Id::Root(1)));
    assert!(unfinished(&marker, me).is_empty(), "begun afresh");
    next.done();
    assert!(!path_of(&marker).exists());
}

#[test]
fn a_cut_record_and_a_foreign_file_say_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let marker = dir.path().join("card.walked");
    let walk = Attempts::begin(&marker).unwrap();
    walk.begun(A);
    walk.begun(B);
    drop(walk);
    let bytes = std::fs::read(path_of(&marker)).unwrap();
    assert_eq!(read(&bytes[..bytes.len() - 1]).unwrap().1, [Open { recipe: 1, key: None }]);
    assert!(read(b"something else entirely").is_none() && read(&[]).is_none());
}
