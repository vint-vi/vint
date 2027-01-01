//! The order alone, without a device.

use super::*;

const BASE: u8 = 1 << Form::Base as u8;
const MASKED: u8 = 1 << Form::Masked as u8;

#[test]
fn what_was_used_last_is_first_each_record_once_and_no_more_than_the_bound() {
    // Title pipelines 1 to 3 are the records 11 to 13; the recipes 21 and 22 are
    // the variants 31 and 13 (the same pipeline as a title one).
    let base = |key: u128| (1..=3).contains(&key).then_some(key + 10);
    let variant = |key: u128| match key {
        21 => Some(31),
        22 => Some(13),
        _ => None,
    };
    let newest = [(2, BASE), (21, MASKED), (9, BASE), (3, BASE), (22, MASKED), (1, BASE), (23, MASKED)];
    assert_eq!(order_of(&newest, base, variant, 10), Order { first: vec![12, 31, 13, 11], unlisted: 2, beyond: 0 });
    assert_eq!(order_of(&newest, base, variant, 2), Order { first: vec![12, 31], unlisted: 2, beyond: 2 }, "the older ones wait for their create");
    assert_eq!(order_of(&[], base, variant, 10), Order::default(), "a first session");
}

#[test]
fn the_bound_is_150_mib_at_the_measured_cost() {
    assert_eq!(MOST, 4_517);
    assert!(MOST * EACH_KIB <= 150 * 1024);
}

#[test]
fn the_game_goes_first_in_play_and_the_kept_ones_are_not_held_up_by_the_load() {
    let mut yielded = Vec::new();
    for n in 0..16u8 {
        let bit = |at: u8| n >> at & 1 == 1;
        if yields(bit(0), bit(1), bit(2), bit(3)) {
            yielded.push(n);
        }
    }
    // bit 0 kept, 1 play, 2 the title compiles, 3 a late frame.
    // Not kept: whenever the title compiles, and in play after a late frame.
    // Kept: the same, in play only.
    assert_eq!(yielded, [0b0100, 0b0110, 0b0111, 0b1010, 0b1011, 0b1100, 0b1110, 0b1111]);
}

#[test]
fn one_record_of_the_second_part_at_a_time_and_one_that_gave_way_waits_at_the_end() {
    let mut waiting = Waiting { rest: [1, 2, 3].into(), ..Waiting::default() };
    assert_eq!(waiting.next(1), Some(1));
    assert_eq!(waiting.next(1), None, "one is posted");
    waiting.rest_ended(None);
    assert_eq!(waiting.next(1), Some(2));
    // It gives way: to the end, and nothing is posted until the frames are read.
    waiting.rest_ended(Some(2));
    assert_eq!((waiting.next(1), waiting.next(1), waiting.idle()), (None, None, false), "no loop over an empty queue");
    waiting.kept_gave_way(40, Class::Soon { compiles: false });
    assert_eq!(waiting.back(), [(40, Class::Soon { compiles: false })]);
    assert!(waiting.idle() && waiting.back().is_empty());
    assert_eq!([waiting.next(1), waiting.next(1)], [Some(3), None]);
    waiting.rest_ended(None);
    assert_eq!(waiting.next(1), Some(2));
    waiting.rest_ended(None);
    assert_eq!((waiting.next(1), waiting.gave_way), (None, 2));
}

#[test]
fn while_the_menu_waits_many_are_posted_and_then_one_again() {
    let mut waiting = Waiting { rest: (1..=6).collect(), ..Waiting::default() };
    assert_eq!([(); 4].map(|()| waiting.next(3)), [Some(1), Some(2), Some(3), None]);
    waiting.rest_ended(None);
    assert_eq!(waiting.next(1), None, "two still run");
    waiting.rest_ended(None);
    waiting.rest_ended(None);
    assert_eq!([waiting.next(1), waiting.next(1)], [Some(4), None]);
}
