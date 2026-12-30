//! The history over logs of a few sessions, without a device.

use super::*;

/// One session that asked for `asked` (pipeline, record) and drew with `drew`.
fn session(root: &Path, asked: &[(u128, u128)], drew: &[u128], ends: bool) {
    let (writer, _) = Writer::open(root, None).unwrap();
    asked.iter().for_each(|(key, record)| writer.listed(*key, *record));
    drew.iter().for_each(|key| writer.used(*key, Form::Base as u8));
    if ends {
        writer.mark(ENDED);
    }
}

fn earlier(root: &Path, prepared: &[u128]) -> Earlier {
    Earlier::of(&Writer::open(root, None).unwrap().1, |record| prepared.contains(&record))
}

/// What may be answered "not yet" of the pipelines 1 to 4.
fn late(history: &Earlier) -> Vec<u128> {
    (1..=4).filter(|key| history.any() && history.prepared(*key) && !history.drawn(*key)).collect()
}

#[test]
fn only_what_was_asked_for_prepared_and_never_drawn_may_come_late() {
    let dir = tempfile::tempdir().unwrap();
    assert!(!earlier(dir.path(), &[10]).any(), "the first start");
    session(dir.path(), &[(1, 10), (2, 20), (3, 30)], &[2], false);
    assert_eq!(late(&earlier(dir.path(), &[10, 20, 30, 40])), [0u128; 0], "no session has ended");
    session(dir.path(), &[], &[], true);
    assert_eq!(late(&earlier(dir.path(), &[10, 20, 40])), [1], "2 was drawn, 3 not prepared, 4 never asked for");
    assert_eq!(late(&earlier(dir.path(), &[])), [0u128; 0], "the walk did not finish on this driver");
    session(dir.path(), &[(4, 40)], &[1], false);
    assert_eq!(late(&earlier(dir.path(), &[10, 20, 30, 40])), [3, 4]);
}

#[test]
fn a_variant_that_was_drawn_with_is_no_pipeline_of_the_title() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, _) = Writer::open(dir.path(), None).unwrap();
    writer.listed(1, 10);
    writer.used(1, Form::Masked as u8);
    writer.mark(ENDED);
    drop(writer);
    assert!(!earlier(dir.path(), &[10]).any());
}

#[test]
fn a_session_without_a_draw_is_no_history() {
    let dir = tempfile::tempdir().unwrap();
    session(dir.path(), &[(1, 10)], &[], true);
    assert_eq!(late(&earlier(dir.path(), &[10])), [0u128; 0]);
}

/// A first session closed in the menu: it asked for everything and drew the menu.
#[test]
fn a_session_that_never_played_is_no_history() {
    let dir = tempfile::tempdir().unwrap();
    let asked = [(1, 10), (2, 20), (3, 30)];
    session(dir.path(), &asked, &[1], makes_history(Some(false), false));
    assert_eq!(late(&earlier(dir.path(), &[10, 20, 30])), [0u128; 0], "the next session makes all at once");
    session(dir.path(), &asked, &[1, 2], makes_history(Some(false), true));
    assert_eq!(late(&earlier(dir.path(), &[10, 20, 30])), [3], "from the first one that played");
}

#[test]
fn a_history_is_written_once_and_only_by_a_process_that_plays() {
    assert!(!makes_history(None, true), "the preparation");
    assert!(!makes_history(Some(true), true), "there is one");
}
