//! The hold of the retirement's direct clock: device-free.

use super::*;

#[test]
fn no_list_holds_nothing() {
    let lists = DirectLists::new();
    lists.issue(7);
    assert_eq!(lists.held(5), 5);
}

/// The live shape: R is released while list A (recorded before, using R) is
/// open; two other submissions run first. The booked value (next submission)
/// completes before A is even submitted.
#[test]
fn a_release_waits_for_a_list_open_before_it_and_submitted_several_values_later() {
    let lists = DirectLists::new();
    lists.issue(10);
    lists.opened(0xA0).unwrap();
    // The release: the direct queue's next value.
    let booked = 10 + 1;
    // Two submissions of other lists complete.
    lists.issue(11);
    lists.issue(12);
    assert!(lists.held(12) < booked, "A is open: the release is held although 11 completed");
    // A is submitted third.
    lists.issue(13);
    lists.submitted(0xA0, 13);
    assert!(lists.held(12) < booked, "A is in the queue, not complete");
    assert_eq!(lists.held(13), 13, "A completed: the clock is the queue's own again");
    assert!(lists.held(13) >= booked);
}

#[test]
fn a_list_opened_after_the_release_does_not_hold_it() {
    let lists = DirectLists::new();
    lists.issue(10);
    let booked = 11;
    lists.issue(11);
    lists.opened(0xB0).unwrap();
    assert!(lists.held(11) >= booked, "opened at 11: releases booked at or below 11 pass");
}

#[test]
fn a_list_reset_again_holds_from_its_new_open_and_a_dropped_list_holds_nothing() {
    let lists = DirectLists::new();
    lists.issue(3);
    lists.opened(0xA0).unwrap();
    lists.issue(9);
    assert_eq!(lists.held(9), 3);
    lists.opened(0xA0).unwrap();
    assert_eq!(lists.held(9), 9, "the earlier recording was discarded");
    lists.opened(0xC0).unwrap();
    lists.issue(12);
    lists.gone(0xA0);
    lists.gone(0xC0);
    assert_eq!(lists.held(12), 12);
    // Both entries are free again.
    for key in 1..=DIRECT_LISTS {
        lists.opened(key).unwrap();
    }
    assert_eq!(lists.opened(usize::MAX), Err(DIRECT_LISTS_FULL));
}

#[test]
fn a_list_open_again_while_its_last_submission_runs_holds_both() {
    let lists = DirectLists::new();
    lists.issue(4);
    lists.opened(0xA0).unwrap();
    lists.issue(5);
    lists.submitted(0xA0, 5);
    lists.opened(0xA0).unwrap();
    assert_eq!(lists.held(4), 4, "submission 5 runs: held at its open value");
    lists.issue(6);
    // 5 completed: only the new open (at 5) holds.
    assert_eq!(lists.held(6), 5);
    lists.submitted(0xA0, 7);
    assert_eq!(lists.held(6), 5);
    assert_eq!(lists.held(7), 7);
}

/// The live fault: one list recorded and submitted every frame is in flight at
/// every look. Only the submissions still running hold, never the first one.
#[test]
fn a_list_submitted_every_frame_holds_only_what_still_runs() {
    let lists = DirectLists::new();
    for frame in 0..1000u64 {
        lists.issue(frame * 10);
        lists.opened(0xA0).unwrap();
        lists.issue(frame * 10 + 5);
        lists.submitted(0xA0, frame * 10 + 5);
        // The card is two frames behind: this one and the last one run.
        let completed = (frame * 10).saturating_sub(10);
        assert_eq!(lists.held(completed), completed.min(frame.saturating_sub(1) * 10), "frame {frame}");
    }
}

/// More submissions running than places: the last ones hold together, from the
/// oldest open value among them.
#[test]
fn submissions_past_the_places_hold_with_the_newest() {
    let lists = DirectLists::new();
    for at in 0..FLIGHTS as u64 + 2 {
        lists.issue(at * 2);
        lists.opened(0xA0).unwrap();
        lists.issue(at * 2 + 1);
        lists.submitted(0xA0, at * 2 + 1);
    }
    let last_place = (FLIGHTS as u64 - 1) * 2;
    let last = (FLIGHTS as u64 + 1) * 2 + 1;
    assert_eq!(lists.held(last_place - 1), last_place - 2 + 1, "the place before the last completed");
    assert_eq!(lists.held(last - 1), last_place, "the joined ones hold until the newest completed");
    assert_eq!(lists.held(last), last);
}

#[test]
fn a_recording_submitted_again_without_a_reset_holds_from_its_open() {
    let lists = DirectLists::new();
    lists.issue(3);
    lists.opened(0xA0).unwrap();
    lists.submitted(0xA0, 4);
    lists.submitted(0xA0, 9);
    assert_eq!(lists.held(8), 3);
    assert_eq!(lists.held(9), 9);
}

#[test]
fn an_untracked_key_is_left_alone() {
    let lists = DirectLists::new();
    lists.submitted(0xD0, 3);
    lists.submitted(0, 3);
    lists.gone(0xD0);
    assert_eq!(lists.held(1), 1);
}

/// The hold over many lists, entries freed and taken again in any order,
/// against the rule written out per list: the answer never depends on where
/// a list's entry lies.
#[test]
fn the_hold_is_the_rule_per_list_whatever_entries_the_lists_take() {
    #[derive(Clone)]
    struct Model {
        tracked: bool,
        open: u64,
        /// Value and open value of each submission not seen completed.
        flights: Vec<(u64, u64)>,
    }
    const KEYS: usize = 300;
    let key = |index: usize| 0x0000_0210_4000_0000 + index * 0x7c0;
    let lists = DirectLists::new();
    let mut model = vec![Model { tracked: false, open: NONE, flights: Vec::new() }; KEYS];
    let (mut issued, mut completed) = (0u64, 0u64);
    let mut seed = 0x2545_F491_4F6C_DD1Du64;
    let mut random = |bound: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % bound
    };
    for _ in 0..200_000 {
        let index = random(KEYS as u64) as usize;
        let entry = &mut model[index];
        match random(8) {
            0..=2 => {
                lists.opened(key(index)).unwrap();
                entry.tracked = true;
                entry.open = issued;
            }
            3..=4 => {
                issued += 1;
                lists.issue(issued);
                lists.submitted(key(index), issued);
                if entry.tracked {
                    if entry.flights.len() < FLIGHTS && (entry.open != NONE || entry.flights.is_empty()) {
                        entry.flights.push((issued, entry.open));
                    } else {
                        let newest = entry.flights.last_mut().unwrap();
                        *newest = (issued, newest.1.min(entry.open));
                    }
                    entry.open = NONE;
                }
            }
            5 => {
                lists.gone(key(index));
                if entry.tracked {
                    entry.open = NONE;
                    entry.tracked = !entry.flights.is_empty();
                }
            }
            6 => completed += random(issued - completed + 1),
            _ => {
                let mut held = completed;
                for entry in model.iter_mut().filter(|entry| entry.tracked) {
                    held = held.min(entry.open);
                    entry.flights.retain(|(value, _)| *value > completed);
                    held = entry.flights.iter().fold(held, |held, (_, open)| held.min(*open));
                }
                assert_eq!(lists.held(completed), held, "issued {issued}, completed {completed}");
            }
        }
    }
}

/// Every direct list the title creates (pool and per-context lists, the
/// keys spread like list box addresses) fits at once; only a distinct key
/// past the whole table is the named refusal.
#[test]
fn every_title_direct_list_fits_and_one_past_the_table_is_named() {
    // The direct pool lists the title creates: 512 pool + 4 x 6 contexts.
    const TITLE_DIRECT_LISTS: usize = 512 + 4 * 6;
    let lists = DirectLists::new();
    let key = |index: usize| 0x0000_0210_4000_0000 + index * 0x7c0;
    for index in 0..TITLE_DIRECT_LISTS {
        lists.opened(key(index)).unwrap();
    }
    for index in TITLE_DIRECT_LISTS..DIRECT_LISTS {
        lists.opened(key(index)).unwrap();
    }
    assert_eq!(lists.opened(key(DIRECT_LISTS)), Err(DIRECT_LISTS_FULL));
}
