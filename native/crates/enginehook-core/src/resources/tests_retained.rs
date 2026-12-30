//! Retained content (module `retained`): release order under a bound, one
//! entry per content, and an entry that leaves goes by the ordinary
//! retirement.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};

use enginehook_contract::plan::{BufferFlags, BufferPlan};

use super::*;

/// The queue clocks are the test's; a host is its number.
#[derive(Default)]
pub(super) struct Card {
    created: AtomicU64,
    pub(super) issued: Mutex<QueueUse>,
    pub(super) retired: Mutex<QueueUse>,
    destroyed: Mutex<Vec<u64>>,
}

impl Backend for Card {
    type Host = u64;

    fn create_view(&self, _: &u64, _: &Plan, _: u64) -> Result<(u64, Published), Refusal> {
        Err(Refusal::new("fake-view"))
    }
    fn create(&self, _: &Plan) -> Result<(u64, Published), Refusal> {
        let id = self.created.fetch_add(1, SeqCst);
        Ok((id, Published { resource: 0x1000 + id as usize, gpu_va: 0, mapped: 0 }))
    }
    fn upload(&self, _: &u64, _: &Plan, _: &[u8], _: Dst) -> Result<u64, Refusal> {
        Err(Refusal::new("fake-upload"))
    }
    fn load(&self, _: &u64, _: &Plan, _: &Load) -> Result<Proof, Refusal> {
        Err(Refusal::new("fake-load"))
    }
    fn completed(&self) -> Proof {
        Proof::copy(0)
    }
    fn queue_issued(&self) -> QueueUse {
        *self.issued.lock().unwrap()
    }
    fn queue_completed(&self) -> QueueUse {
        *self.retired.lock().unwrap()
    }
    fn queue_retired(&self) -> QueueUse {
        *self.retired.lock().unwrap()
    }
    fn measure(&self, _: &u64, _: &Plan) -> Measure {
        Measure::default()
    }
    fn destroy(&self, hosts: Vec<u64>) {
        self.destroyed.lock().unwrap().extend(hosts);
    }
}

pub(super) fn book(bound: u64) -> ResourceBook<Card> {
    let book = ResourceBook::new(Card::default());
    book.bound_retained(bound).unwrap();
    book
}

pub(super) fn made(book: &ResourceBook<Card>) -> Key {
    let plan = BufferPlan { size: 256, stride: 0, flags: BufferFlags::default(), purpose: Purpose::GpuOnly };
    book.create(Plan::Buffer(plan)).unwrap().0
}

pub(super) fn destroyed(book: &ResourceBook<Card>) -> Vec<u64> {
    book.collect();
    std::mem::take(&mut *book.backend().destroyed.lock().unwrap())
}

#[test]
fn dropped_content_answers_the_next_ask_with_the_same_entry() {
    let book = book(100);
    let key = made(&book);
    assert!(book.retain(key, Content(1), 60).unwrap());
    assert_eq!((book.retained_bytes(), book.retained_len()), (60, 1));
    assert!(destroyed(&book).is_empty(), "it is live");
    assert_eq!(book.reuse(Content(2), |_, _| true).unwrap(), None, "another content");
    assert_eq!(book.reuse(Content(1), |&host, _| host == 0).unwrap(), Some(key));
    assert_eq!((book.retained_bytes(), book.retained_len()), (0, 0));
    assert_eq!(book.reuse(Content(1), |_, _| true).unwrap(), None, "handed out once");
    book.with(key, |_, _| ()).expect("the asker's, and live");
}

#[test]
fn nothing_stays_without_a_bound_or_past_it() {
    let none = ResourceBook::new(Card::default());
    let key = made(&none);
    assert!(!none.retain(key, Content(1), 1).unwrap(), "no bound was set");
    assert_eq!(destroyed(&none), [0]);
    let book = book(100);
    let key = made(&book);
    assert!(!book.retain(key, Content(1), 101).unwrap());
    assert_eq!((destroyed(&book), book.retained_bytes()), (vec![0], 0));
}

#[test]
fn the_oldest_leaves_first_and_only_past_the_bound() {
    let book = book(100);
    let keys: Vec<Key> = (0..4).map(|_| made(&book)).collect();
    for (at, &key) in keys.iter().enumerate() {
        book.retain(key, Content(at as u128), 25).unwrap();
    }
    assert_eq!(book.bound_retained(100).unwrap(), 0, "full, not past");
    // The first comes back and is dropped again: it is the newest now.
    assert_eq!(book.reuse(Content(0), |_, _| true).unwrap(), Some(keys[0]));
    book.retain(keys[0], Content(0), 25).unwrap();
    assert_eq!(book.bound_retained(60).unwrap(), 2);
    assert_eq!(destroyed(&book), [1, 2]);
    assert_eq!(book.retained_bytes(), 50);
    assert_eq!(book.bound_retained(0).unwrap(), 2);
    assert_eq!(destroyed(&book), [3, 0]);
    assert!(book.is_empty());
}

#[test]
fn of_two_entries_of_one_content_the_larger_stays() {
    let book = book(100);
    let (small, large, late) = (made(&book), made(&book), made(&book));
    assert!(book.retain(small, Content(1), 20).unwrap());
    assert!(book.retain(large, Content(1), 80).unwrap(), "the larger takes its place");
    assert_eq!((destroyed(&book), book.retained_bytes()), (vec![0], 80));
    assert!(!book.retain(late, Content(1), 20).unwrap(), "the smaller goes");
    assert_eq!((destroyed(&book), book.retained_bytes(), book.retained_len()), (vec![2], 80, 1));
    assert_eq!(book.reuse(Content(1), |_, _| true).unwrap(), Some(large));
}

#[test]
fn an_entry_too_short_for_the_ask_is_released() {
    let book = book(100);
    let key = made(&book);
    book.retain(key, Content(1), 20).unwrap();
    assert_eq!(book.reuse(Content(1), |_, _| false).unwrap(), None);
    assert_eq!((destroyed(&book), book.retained_bytes()), (vec![0], 0));
}

/// Lists recorded while the entry was retained may read it: it waits for
/// what the queues had been given when it left, not when it was dropped.
#[test]
fn an_entry_pushed_out_waits_for_the_queues_of_that_moment() {
    let book = book(100);
    let key = made(&book);
    let at = |value| QueueUse([value; QUEUE_CLOCKS]);
    *book.backend().issued.lock().unwrap() = at(5);
    book.retain(key, Content(1), 20).unwrap();
    *book.backend().issued.lock().unwrap() = at(9);
    book.bound_retained(0).unwrap();
    *book.backend().retired.lock().unwrap() = at(8);
    assert!(destroyed(&book).is_empty());
    *book.backend().retired.lock().unwrap() = at(9);
    assert_eq!(destroyed(&book), [0]);
}

#[test]
fn a_key_that_is_not_live_is_refused_and_changes_nothing() {
    let book = book(100);
    let (gone, kept) = (made(&book), made(&book));
    book.retain(kept, Content(1), 20).unwrap();
    book.release(gone, QueueUse::NONE).unwrap();
    assert_eq!(destroyed(&book), [0]);
    assert_eq!(book.retain(gone, Content(1), 90).unwrap_err().name(), STALE_KEY.name());
    assert_eq!(book.reuse(Content(1), |_, _| true).unwrap(), Some(kept));
}
