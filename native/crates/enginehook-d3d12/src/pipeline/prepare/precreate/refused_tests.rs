use super::*;

#[test]
fn a_refused_pipeline_is_asked_again_only_by_another_driver_or_build() {
    let dir = tempfile::tempdir().unwrap();
    let (marker, other) = (dir.path().join("adapter-a.walked"), dir.path().join("adapter-b.walked"));
    let first = Refused::open(&marker, 1);
    assert!(!first.knows(Id::Pso(5)));
    first.add(&[]);
    assert!(!marker.with_extension(marks::REFUSED).exists(), "nothing refused, no file");
    first.add(&[5, 6]);
    let next = Refused::open(&marker, 1);
    assert!(next.knows(Id::Pso(5)) && next.knows(Id::Pso(6)) && !next.knows(Id::Pso(7)));
    assert!(!next.knows(Id::Root(5)), "a root signature is no pipeline");
    next.add(&[7]);
    let next = Refused::open(&marker, 1);
    assert!([5, 6, 7].iter().all(|id| next.knows(Id::Pso(*id))), "added to what was known");
    assert!(!Refused::open(&marker, 2).knows(Id::Pso(5)), "another driver");
    assert!(!Refused::open(&other, 1).knows(Id::Pso(5)), "another build's shaders");
}
