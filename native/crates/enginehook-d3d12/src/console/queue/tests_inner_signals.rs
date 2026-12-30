use super::*;

/// Hands `KEPT` end-of-submission signals after `value`, and gives the kinds
/// that left the memory.
fn drain(track: &mut Track, mut value: u64) -> Vec<Kind> {
    let mut out = Vec::new();
    for _ in 0..KEPT {
        value = (value / ROOM + 1) * ROOM;
        out.extend(track.signalled(value));
    }
    out
}

#[test]
fn a_signal_followed_by_lists_nobody_waits_for_joins_unwaited() {
    let mut track = Track::new();
    assert_eq!(track.signalled(ROOM + 1), None);
    track.ran();
    assert_eq!(drain(&mut track, ROOM + 1), [Kind::JoinUnwaited]);
}

#[test]
fn a_wait_for_the_value_or_one_it_is_first_to_meet_makes_it_waited() {
    for asked in [ROOM + 2, ROOM + 3] {
        let mut track = Track::new();
        track.signalled(ROOM + 1);
        track.ran();
        track.signalled(ROOM + 3);
        track.ran();
        track.waited(asked);
        assert_eq!(drain(&mut track, ROOM + 3), [Kind::JoinUnwaited, Kind::JoinWaited], "asked={asked}");
    }
}

#[test]
fn a_wait_for_a_later_signal_leaves_the_earlier_one_unwaited() {
    let mut track = Track::new();
    track.signalled(ROOM + 1);
    track.ran();
    track.signalled(2 * ROOM);
    track.waited(2 * ROOM);
    assert_eq!(drain(&mut track, 2 * ROOM), [Kind::JoinUnwaited]);
}

#[test]
fn a_signal_followed_by_another_call_is_alone() {
    let mut track = Track::new();
    track.signalled(ROOM + 1);
    track.broke();
    track.ran();
    track.signalled(ROOM + 2);
    assert_eq!(drain(&mut track, ROOM + 2), [Kind::Alone, Kind::Alone]);
}

#[test]
fn the_end_of_a_submission_is_not_counted() {
    let mut track = Track::new();
    track.signalled(ROOM);
    track.ran();
    assert_eq!(drain(&mut track, ROOM), []);
}

#[test]
fn a_wait_whose_first_signal_may_have_left_the_memory_marks_nothing() {
    let mut track = Track::new();
    track.signalled(ROOM + 5);
    track.ran();
    track.waited(ROOM + 2);
    assert_eq!(drain(&mut track, ROOM + 5), [Kind::JoinUnwaited]);
}
