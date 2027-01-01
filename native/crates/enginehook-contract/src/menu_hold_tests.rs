//! The wait as a table, without a clock, a renderer or a pad.

use super::*;

const MENU: Look = Look { now: 0, menu: true, skip: false, compiling: false, done: 3, total: 10 };

fn held() -> Hold {
    let mut hold = Hold::default();
    hold.look(Look { menu: false, ..MENU });
    assert!(!hold.holds(), "the pictures before the menu are the player's");
    hold.look(MENU);
    assert!(hold.holds());
    hold
}

fn ended(hold: Hold) -> Option<Ended> {
    if let Hold::Over(why) = hold { Some(why) } else { None }
}

#[test]
fn a_prepared_start_never_waits_and_later_work_does_not_bring_it_back() {
    let mut hold = Hold::default();
    hold.look(Look { done: 10, ..MENU });
    assert_eq!(ended(hold), Some(Ended::Prepared));
    hold.look(Look { total: 99, compiling: true, ..MENU });
    assert!(!hold.holds());
}

#[test]
fn it_ends_when_everything_is_settled_and_stays_through_a_gap_between_compiles() {
    let mut hold = held();
    hold.look(Look { now: 100, done: 10, ..MENU });
    hold.look(Look { now: 400, done: 10, compiling: true, ..MENU });
    hold.look(Look { now: 700, done: 10, ..MENU });
    hold.look(Look { now: 700 + QUIET_MS - 1, done: 10, ..MENU });
    assert!(hold.holds());
    hold.look(Look { now: 700 + QUIET_MS, done: 10, ..MENU });
    assert_eq!(ended(hold), Some(Ended::Prepared));
}

#[test]
fn a_held_skip_ends_it_and_a_tap_does_not() {
    let mut hold = held();
    for (now, skip) in [(10, true), (900, true), (910, false), (920, true), (920 + SKIP_MS - 1, true)] {
        hold.look(Look { now, skip, ..MENU });
        assert!(hold.holds(), "{now}");
    }
    hold.look(Look { now: 920 + SKIP_MS, skip: true, ..MENU });
    assert_eq!(ended(hold), Some(Ended::Skipped));
}

#[test]
fn a_preparation_that_stands_still_lets_go_and_a_slow_one_does_not() {
    let mut hold = held();
    hold.look(Look { now: STALL_MS - 1, done: 4, ..MENU });
    hold.look(Look { now: 2 * STALL_MS - 2, done: 4, ..MENU });
    assert!(hold.holds());
    hold.look(Look { now: 2 * STALL_MS - 1, done: 4, ..MENU });
    assert_eq!(ended(hold), Some(Ended::Stalled));
    // One compile that never ends is no progress either.
    let mut hold = held();
    hold.look(Look { now: 1, compiling: true, ..MENU });
    hold.look(Look { now: 1 + STALL_MS, compiling: true, ..MENU });
    assert_eq!(ended(hold), Some(Ended::Stalled));
}

#[test]
fn it_ends_with_the_menu() {
    let mut hold = held();
    hold.look(Look { now: 5, menu: false, ..MENU });
    assert_eq!(ended(hold), Some(Ended::LeftTheMenu));
}

/// The one test that uses the process's own state.
#[test]
fn without_a_renderer_or_a_player_nothing_is_held() {
    queue(5);
    assert!(!poll(0, true, false), "nobody reports");
    watch(|| Work { shown: true, compiling: false });
    assert!(poll(1, true, false) && super::held());
    settled();
    assert_eq!(progress(), (1, 5));
    turn_off();
    assert!(!poll(2, true, false) && !super::held());
}
