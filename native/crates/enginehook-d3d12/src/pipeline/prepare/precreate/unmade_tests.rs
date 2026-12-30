//! What the end of a walk leaves for the next launch, without a device.

use super::*;

fn ended(unmade: &[u128]) -> Ended<'_> {
    Ended { lost: false, unmade }
}

fn ids(ids: &[u128]) -> HashSet<u128> {
    ids.iter().copied().collect()
}

/// Ends a walk of `kind`; whether it was written down as finished.
fn finish(beside: &Path, kind: &Kind, how: &Ended<'_>) -> bool {
    let mut finished = false;
    end(beside, kind, how, || {
        finished = true;
        Ok(())
    })
    .unwrap();
    finished
}

#[test]
fn a_walk_that_lost_its_device_is_not_finished() {
    let dir = tempfile::tempdir().unwrap();
    let beside = dir.path().join("card.x");
    let lost = Ended { lost: true, unmade: &[1, 2] };
    assert!(!finish(&beside, &Kind::Whole, &lost));
    assert_eq!(due(&beside), None, "the next launch walks the whole list, not these");
    // One over the rest: what was due stays due.
    assert!(finish(&beside, &Kind::Whole, &ended(&[1, 2])));
    assert!(!finish(&beside, &Kind::Rest(ids(&[1, 2])), &Ended { lost: true, unmade: &[] }));
    assert_eq!(due(&beside), Some(ids(&[1, 2])));
}

#[test]
fn the_next_launch_asks_for_just_what_was_left_out_while_that_helps() {
    let dir = tempfile::tempdir().unwrap();
    let beside = dir.path().join("card.x");
    assert!(finish(&beside, &Kind::Whole, &ended(&[1, 2, 3])), "the rest of the list is prepared");
    assert_eq!(due(&beside), Some(ids(&[1, 2, 3])));
    assert!(!finish(&beside, &Kind::Rest(ids(&[1, 2, 3])), &ended(&[2])), "the whole walk's note stands");
    assert_eq!(due(&beside), Some(ids(&[2])));
    finish(&beside, &Kind::Rest(ids(&[2])), &ended(&[2]));
    assert_eq!(due(&beside), None, "it made none: not at every launch");
    // A whole walk that leaves the same one does not ask again, another one does.
    finish(&beside, &Kind::Whole, &ended(&[2]));
    assert_eq!(due(&beside), None);
    finish(&beside, &Kind::Whole, &ended(&[2, 9]));
    assert_eq!(due(&beside), Some(ids(&[2, 9])));
    finish(&beside, &Kind::Rest(ids(&[2, 9])), &ended(&[]));
    assert!(due(&beside).is_none() && !beside.with_extension(UNMADE).exists());
}

#[test]
fn a_limited_walk_writes_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let beside = dir.path().join("card.x");
    assert!(!finish(&beside, &Kind::Limited, &ended(&[1])));
    assert_eq!(due(&beside), None);
}
