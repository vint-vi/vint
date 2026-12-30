//! Levels held for nobody (module `given_up`): one age order with dropped
//! content under one bound, and the life of a shrink from its choice to its
//! exchange, with the slot changing at every point of it.

use enginehook_contract::plan::{Decode, Dimension, InitialLayout, Purpose, TextureFlags, TextureShape};

use super::tests_retained::{book, destroyed, made};
use super::*;
use crate::budget::SHRINK_IN_FLIGHT;

fn up(bytes: u64, leaves: u64) -> GivenUp {
    let plan = enginehook_contract::plan::TexturePlan {
        shape: TextureShape { dimension: Dimension::Texture2D, width: 64, height: 64, depth_or_array: 1, mips: 7, samples: 1 },
        format: 28,
        flags: TextureFlags::default(),
        purpose: Purpose::GpuOnly,
        decode: Decode::None,
        cast: 0,
        layout: InitialLayout::Common,
        clear: None,
    };
    GivenUp { slot: 1, record: 0x10, page: 0x20, raw: 0x30, plan, from: 0, top: 1, want: 1, streams: 3, bytes, leaves }
}

/// The replacement a worker would make.
fn new(book: &ResourceBook<super::tests_retained::Card>) -> Replacement {
    Replacement { key: made(book), raw: 0x40 }
}

fn chosen<B: Backend>(book: &ResourceBook<B>) -> Vec<Shrink> {
    std::iter::from_fn(|| book.next_shrink()).collect()
}

#[test]
fn a_texture_has_one_entry_with_what_it_gave_up_last() {
    let book = book(100);
    let (one, two) = (made(&book), made(&book));
    assert_eq!(book.give_up(one, up(30, 5)), None);
    book.give_up(two, up(20, 5));
    assert_eq!((book.given_up_bytes(), book.given_up_len()), (50, (2, 0)));
    assert_eq!(book.give_up(one, up(40, 5)), Some(Taken::Listed));
    assert_eq!((book.given_up_bytes(), book.given_up_len()), (60, (2, 0)), "lowered again");
    assert_eq!(book.retained_bytes(), 0, "not dropped content");
    assert_eq!(book.take_back(one), Some(Taken::Listed));
    assert_eq!(book.take_back(one), None, "once");
    assert_eq!((book.given_up_bytes(), book.given_up_len()), (20, (1, 0)));
    assert!(destroyed(&book).is_empty(), "both are live, whoever holds their levels");
    book.with(two, |_, _| ()).unwrap();
}

#[test]
fn under_the_bound_nothing_is_chosen() {
    let book = book(100);
    let (one, two) = (made(&book), made(&book));
    book.give_up(one, up(60, 5));
    book.retain(two, Content(2), 40).unwrap();
    assert_eq!(book.bound_retained(100).unwrap(), 0);
    assert!(!book.shrinks_waiting());
    assert_eq!((book.given_up_bytes(), book.retained_bytes()), (60, 40));
}

#[test]
fn the_oldest_goes_first_whichever_kind_it_is() {
    let book = book(1000);
    let keys: Vec<Key> = (0..4).map(|_| made(&book)).collect();
    book.retain(keys[0], Content(0), 25).unwrap();
    book.give_up(keys[1], up(25, 5));
    book.retain(keys[2], Content(2), 25).unwrap();
    book.give_up(keys[3], up(25, 5));
    assert_eq!(book.bound_retained(75).unwrap(), 1);
    assert_eq!((destroyed(&book), book.shrinks_waiting()), (vec![0], false));
    assert_eq!(book.bound_retained(50).unwrap(), 0, "the next one is a texture in use");
    assert_eq!(chosen(&book).iter().map(|s| s.key).collect::<Vec<_>>(), [keys[1]]);
    assert_eq!(book.bound_retained(50).unwrap(), 0, "its bytes are on their way out");
    assert_eq!(book.retained_bytes(), 25);
    // Lowered again, it is the newest: the others go before it.
    book.give_up(keys[1], up(25, 5));
    assert_eq!(book.bound_retained(25).unwrap(), 1);
    assert_eq!(destroyed(&book), [2]);
    assert_eq!(chosen(&book).iter().map(|s| s.key).collect::<Vec<_>>(), [keys[3]]);
}

/// A burst: what waits for room counts as gone, and the dropped content that
/// has to go does not wait behind it.
#[test]
fn replacements_in_flight_are_bounded_and_nothing_else_waits_for_them() {
    let mib = 1u64 << 20;
    let book = book(1 << 40);
    let keys: Vec<Key> = (0..7).map(|_| made(&book)).collect();
    for &key in &keys[..5] {
        book.give_up(key, up(100 * mib, 20 * mib));
    }
    book.retain(keys[5], Content(5), 100 * mib).unwrap();
    book.retain(keys[6], Content(6), 100 * mib).unwrap();
    // 700 MiB held, 100 may stay: the five textures and the older content go.
    assert_eq!(book.bound_retained(100 * mib).unwrap(), 1);
    assert_eq!(book.retained_bytes(), 100 * mib, "the newest stays, however long the others take");
    let first = chosen(&book);
    assert_eq!(first.iter().map(|s| s.key).collect::<Vec<_>>(), keys[..3]);
    assert_eq!(book.given_up_len(), (5, 60 * mib));
    assert!(book.given_up_len().1 <= SHRINK_IN_FLIGHT);
    assert_eq!(book.bound_retained(100 * mib).unwrap(), 0);
    assert!(!book.shrinks_waiting(), "no room yet");
    // One comes to its end: the next has room.
    assert!(book.shrunk(&first[0], Some(Replacement { key: keys[0], raw: 1 })));
    book.bound_retained(100 * mib).unwrap();
    assert!(!book.shrinks_waiting(), "it is on the card until it is exchanged");
    assert!(book.take_made(&first[0]));
    book.bound_retained(100 * mib).unwrap();
    assert_eq!(chosen(&book).iter().map(|s| s.key).collect::<Vec<_>>(), [keys[3]]);
}

#[test]
fn a_replacement_larger_than_the_room_goes_alone() {
    let book = book(1 << 40);
    let (small, large) = (made(&book), made(&book));
    book.give_up(small, up(10, 10));
    book.give_up(large, up(SHRINK_IN_FLIGHT * 3, SHRINK_IN_FLIGHT + 1));
    book.bound_retained(0).unwrap();
    let one = chosen(&book);
    assert_eq!(one.len(), 1);
    assert!(!book.shrunk(&one[0], None));
    book.bound_retained(0).unwrap();
    assert_eq!(chosen(&book)[0].key, large);
}

#[test]
fn a_shrink_ends_with_the_exchange() {
    let book = book(1 << 40);
    let old = made(&book);
    book.give_up(old, up(30, 5));
    book.bound_retained(0).unwrap();
    let shrink = book.next_shrink().unwrap();
    assert_eq!((shrink.key, shrink.up), (old, up(30, 5)));
    assert_eq!(book.made_len(), 0);
    let new = new(&book);
    assert!(book.shrunk(&shrink, Some(new)));
    assert_eq!(book.made_len(), 1);
    assert_eq!(book.made_shrinks(32), [(shrink, new)]);
    assert_eq!(book.made_shrinks(32).len(), 1, "looking takes nothing");
    assert_eq!(book.given_up_bytes(), 30, "still held");
    assert!(book.take_made(&shrink));
    assert!(!book.take_made(&shrink), "once");
    assert_eq!((book.made_len(), book.given_up_bytes(), book.given_up_len()), (0, 0, (0, 0)));
}

#[test]
fn exchanges_are_handed_out_oldest_first_and_bounded() {
    let book = book(1 << 40);
    let keys: Vec<Key> = (0..5).map(|_| made(&book)).collect();
    for &key in &keys {
        book.give_up(key, up(30, 5));
    }
    book.bound_retained(0).unwrap();
    // The workers end in another order than they began.
    for shrink in chosen(&book).iter().rev() {
        assert!(book.shrunk(shrink, Some(Replacement { key: shrink.key, raw: 1 })));
    }
    let next: Vec<Key> = book.made_shrinks(3).iter().map(|(s, _)| s.key).collect();
    assert_eq!(next, keys[..3]);
}

/// The slot changes at every point of a shrink: the entry is gone at once, the
/// replacement has exactly one owner, and the room comes back.
#[test]
fn a_change_of_the_slot_ends_the_shrink_wherever_it_is() {
    let book = book(1 << 40);
    let begin = || {
        let old = made(&book);
        book.give_up(old, up(30, 5));
        book.bound_retained(0).unwrap();
        old
    };
    // Chosen, no worker yet.
    let old = begin();
    assert_eq!(book.take_back(old), Some(Taken::Started));
    assert_eq!((book.next_shrink(), book.given_up_len()), (None, (0, 0)));
    // The worker copies: it is told at its end, and gives back what it made.
    let old = begin();
    let shrink = book.next_shrink().unwrap();
    assert_eq!(book.take_back(old), Some(Taken::Started));
    assert_eq!(book.given_up_len(), (0, 5), "the replacement is still being made");
    assert!(!book.shrunk(&shrink, Some(new(&book))));
    assert_eq!((book.made_len(), book.given_up_len()), (0, (0, 0)));
    // Made: whoever changes the slot gives it back.
    let old = begin();
    let shrink = book.next_shrink().unwrap();
    let made_one = new(&book);
    book.shrunk(&shrink, Some(made_one));
    assert_eq!(book.take_back(old), Some(Taken::Made(made_one)));
    assert!(!book.take_made(&shrink));
    assert_eq!((book.made_len(), book.given_up_len()), (0, (0, 0)));
}

/// Raised and lowered again while the worker copies: the new entry is another
/// one, and the old shrink cannot end it.
#[test]
fn a_shrink_of_an_earlier_lowering_does_not_touch_the_new_entry() {
    let book = book(1 << 40);
    let old = made(&book);
    book.give_up(old, up(30, 5));
    book.bound_retained(0).unwrap();
    let stale = book.next_shrink().unwrap();
    assert_eq!(book.give_up(old, up(40, 3)), Some(Taken::Started));
    assert!(!book.shrunk(&stale, Some(new(&book))), "made for the levels of then");
    assert!(!book.take_made(&stale));
    assert_eq!((book.given_up_bytes(), book.given_up_len()), (40, (1, 0)));
    book.bound_retained(0).unwrap();
    let now = book.next_shrink().unwrap();
    assert_eq!((now.key, now.up), (old, up(40, 3)));
    assert_ne!(now, stale);
}

#[test]
fn a_texture_gone_before_its_worker_came_leaves_no_entry() {
    let book = book(1 << 40);
    let old = made(&book);
    book.give_up(old, up(30, 5));
    book.bound_retained(0).unwrap();
    let shrink = book.next_shrink().unwrap();
    assert!(!book.shrunk(&shrink, None));
    assert_eq!((book.given_up_bytes(), book.given_up_len()), (0, (0, 0)));
}
