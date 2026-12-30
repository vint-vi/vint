//! Tests of `readback_copy`.

use super::readback_copy::*;

// One test: the registry is process-wide.
#[test]
fn a_copy_is_stamped_by_the_submission_of_its_own_recording() {
    let (buffer, other, list) = (0x7000_1000usize, 0x7000_2000usize, 0x7000_3000usize);
    assert_eq!(state(buffer), CopyState::Unregistered);
    register(buffer).unwrap();
    assert_eq!(register(buffer), Err(TWICE));
    assert_eq!(state(buffer), CopyState::Initial);
    // A copy into an unregistered buffer is not tracked.
    recorded(other, list, 1);
    assert_eq!(state(other), CopyState::Unregistered);
    recorded(buffer, list, 1);
    assert_eq!(state(buffer), CopyState::Unsubmitted);
    // Another recording of the same list does not carry it.
    submitted(list, 2, 0, 40);
    assert_eq!(state(buffer), CopyState::Unsubmitted);
    submitted(list, 1, 0, 41);
    assert_eq!(state(buffer), CopyState::Queued { clock: 0, value: 41 });
    // A later copy replaces it; on a compute queue it carries that clock.
    recorded(buffer, list, 3);
    assert_eq!(state(buffer), CopyState::Unsubmitted);
    submitted(list, 3, 2, 7);
    assert_eq!(state(buffer), CopyState::Queued { clock: 2, value: 7 });
    recorded(buffer, list, 4);
    assert!(unregister(buffer));
    assert!(!unregister(buffer));
    assert_eq!(state(buffer), CopyState::Unregistered);
}

#[test]
fn initial_reads_are_counted_until_a_copy_is_recorded() {
    let (buffer, list) = (0x7100_1000usize, 0x7100_3000usize);
    assert_eq!(note_initial_read(buffer), 0);
    register(buffer).unwrap();
    assert_eq!(note_initial_read(buffer), 1);
    assert_eq!(note_initial_read(buffer), 2);
    // A recorded copy resets the count and the buffer stops counting.
    recorded(buffer, list, 1);
    assert_eq!(note_initial_read(buffer), 0);
    assert!(unregister(buffer));
    assert_eq!(note_initial_read(buffer), 0);
}
