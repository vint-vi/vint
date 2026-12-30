//! What a loss leaves of the seconds before it; no device.

use super::*;

const MIB: u64 = 1 << 20;

#[test]
fn the_rows_tell_levels_and_for_totals_the_change() {
    let second = |window: u64, out: u64| [window * MIB, out * MIB, 0, 0, 0, 0, 3 * MIB, 0];
    let said = text(&[second(2040, 500), second(2047, 500), second(2048, 530)]);
    assert!(said.starts_with("the last 3 readings, one a second, oldest first, MiB: card window 2040 2047 2048; moved out of the window 0 0 30; shared 0 0 0;"), "{said}");
    assert!(said.contains(" commit left 3 3 3;"), "{said}");
    assert!(text(&[]).contains(" card window;"), "no reading, no figure");
}

#[test]
fn a_clock_stands_still_only_while_it_has_something_to_reach() {
    let clock = Clock::default().read(10, 12, 1_000);
    assert_eq!(clock, Clock { value: 10, since_ms: 1_000 });
    let stuck = clock.read(10, 15, 3_000);
    assert_eq!(stuck.since_ms, 1_000, "handed more, finished nothing");
    assert_eq!(stuck.read(10, 10, 4_000).since_ms, 4_000, "nothing owed");
    assert_eq!(stuck.read(11, 15, 5_000), Clock { value: 11, since_ms: 5_000 });
}

#[test]
fn the_line_says_which_of_the_two_stood_still() {
    assert_eq!(uploads_text([0; 6], 5), "uploads: never read");
    assert_eq!(uploads_text([70, 900, 70, 900, 70, 1_000], 1_040), "uploads 40 ms before: the copy queue finished 70 of 70 batches");
    assert_eq!(
        uploads_text([60, 400, 60, 400, 70, 1_000], 1_010),
        "uploads 10 ms before: the copy queue finished 60 of 70 batches and did not move for 600 ms"
    );
    let loads = uploads_text([70, 1_000, 40, 200, 70, 1_000], 1_010);
    assert!(loads.contains("70 of 70 batches; the content is there up to 40, unchanged for 800 ms"), "{loads}");
}

/// The one test that writes the ring.
#[test]
fn the_ring_keeps_the_newest_readings_in_order() {
    for at in 0..KEPT as u64 + 5 {
        keep(&[at; ROW_COUNT]);
    }
    let first: Vec<u64> = RING.kept().iter().map(|s| s[0]).collect();
    assert_eq!(first, (5..KEPT as u64 + 5).collect::<Vec<_>>());
    // A second without an answer from the kernel: levels read 0, totals stay.
    keep(&[0; ROW_COUNT]);
    let last = RING.last().unwrap();
    assert_eq!((last[0], last[1], last[5]), (0, KEPT as u64 + 4, KEPT as u64 + 4));
}
