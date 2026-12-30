//! A completed empty list is a real outcome. A skipped walk is not.

use super::*;
use super::super::marks::State;

fn finish(kind: Kind, records: &[Record], report: Report) -> State {
    let dir = tempfile::tempdir().unwrap();
    let mark = Mark::of(dir.path(), "card", 7, "build", "left_out = 0\n");
    finish_walk(&mark, &kind, roots_only(records), &report).unwrap();
    mark.state_with(enginehook_cache::inspect_sealed).unwrap()
}

#[test]
fn only_a_whole_walk_can_certify_zero_pipelines() {
    let empty = || Report::default();
    assert_eq!(finish(Kind::Whole, &[], empty()), State::FinishedEmpty);
    let root = Record::Root(list::Root { key: 9, node_mask: 0, blob: vec![1] });
    assert_eq!(finish(Kind::Whole, &[root], empty()), State::FinishedEmpty);
    assert_eq!(finish(Kind::Limited, &[], empty()), State::None);
    assert_eq!(finish(Kind::Rest(HashSet::from([1])), &[], empty()), State::None);
    assert_eq!(finish(Kind::Whole, &[], Report { lost: true, ..empty() }), State::None);
}

#[test]
fn filtered_derived_and_failed_recipes_never_get_an_empty_mark() {
    let pipeline = Record::Compute(Compute { name: 1, root: 9, cs: [3; 32], node_mask: 0, flags: Default::default() });
    assert_eq!(finish(Kind::Whole, &[pipeline], Report::default()), State::Finished);
    for report in [
        Report { listed: 1, unasked: 1, ..Report::default() },
        Report { derived: 1, ..Report::default() },
        Report { unmade: vec![42], ..Report::default() },
    ] {
        assert_eq!(finish(Kind::Whole, &[], report), State::Finished);
    }
}
