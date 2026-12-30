//! The entry accounting: a load fits only with its batch's close reserved,
//! the close then always fits, the queue is asked only when the bound is
//! short, and the worker waits a signal only when one is in the queue.

use super::*;

/// A fake queue of `capacity` slots: `empty` is what `Query` answers.
struct Queue {
    empty: u32,
    queries: u32,
}

impl Queue {
    fn new(capacity: u32) -> Self {
        // An empty queue answers `capacity - 1` (DSTORAGE_QUEUE_INFO).
        Self { empty: capacity - 1, queries: 0 }
    }

    fn take(&mut self, room: &mut Room, need: Need) -> bool {
        let fits = room.take(need, || {
            self.queries += 1;
            self.empty
        });
        if fits {
            self.empty -= need.takes();
        }
        fits
    }
}

#[test]
fn a_full_batch_of_loads_and_its_close_fit_with_one_query() {
    let mut q = Queue::new(128);
    let mut room = Room::default();
    for _ in 0..BATCH_LOADS {
        assert!(q.take(&mut room, Need::Request));
    }
    assert!(q.take(&mut room, Need::Close), "the close was reserved by every load");
    assert_eq!(q.queries, 1, "the bound covers the whole batch");
    assert_eq!(q.empty, 127 - BATCH_LOADS - CLOSE);
}

#[test]
fn a_load_that_would_take_its_close_s_reserve_does_not_fit() {
    let mut q = Queue::new(128);
    q.empty = LOAD - 1;
    let mut room = Room::default();
    assert!(!q.take(&mut room, Need::Request), "two free slots are the close's, not a request's");
    assert!(q.take(&mut room, Need::Close), "the close still fits");
    assert_eq!(q.empty, 0);
}

#[test]
fn freed_slots_are_seen_only_when_the_bound_runs_short() {
    let mut q = Queue::new(128);
    q.empty = LOAD;
    let mut room = Room::default();
    assert!(q.take(&mut room, Need::Request));
    // DirectStorage completed entries meanwhile.
    q.empty += 50;
    assert!(q.take(&mut room, Need::Close), "the reserve, no query");
    assert_eq!(q.queries, 1);
    assert!(q.take(&mut room, Need::Request), "the bound is short: ask again, see the freed slots");
    assert_eq!(q.queries, 2);
}

#[test]
fn loads_per_entry_approach_one_with_batching() {
    // A queue of 1024 held about 340 loads at three entries each; batched,
    // a load costs 1 + 2 / BATCH_LOADS entries.
    let per_batch = BATCH_LOADS + CLOSE;
    let loads = (1023 / per_batch) * BATCH_LOADS;
    assert!(loads >= 3 * 340 - 100, "{loads}");
}

#[test]
fn a_batch_closes_at_its_load_count() {
    let mut open = Open { value: 7, loads: BATCH_LOADS - 1 };
    assert!(!open.full());
    open.loads += 1;
    assert!(open.full());
}

#[test]
fn the_worker_waits_the_next_signal_only_when_one_is_queued() {
    assert_eq!(wait_target(5, 3), Some(4), "any completed batch frees slots");
    assert_eq!(wait_target(5, 5), None, "every signal passed: a short timed wait");
    assert_eq!(wait_target(0, 0), None);
}
