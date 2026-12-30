//! The per-resource order of records on different lanes (no device).

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use super::*;

/// One lane of the model: its segments as `(ticket, records)`, a record
/// being `(resource, record order number)`.
#[derive(Default)]
struct ModelLane {
    segments: Vec<(u64, Vec<(usize, u64)>)>,
}

impl ModelLane {
    /// One record of `key` at `value`, numbered `seq` by the caller inside
    /// the section (the record order of the resource).
    fn record(&mut self, order: &Order, key: usize, value: u64, seq: impl FnOnce() -> u64) -> Verdict {
        let mut section = order.enter([key, 0]);
        if self.segments.is_empty() {
            self.segments.push((order.ticket(), Vec::new()));
        }
        let verdict = section.check(value, self.segments.last().unwrap().0, Engine::Copy);
        if verdict == Verdict::Split {
            self.segments.push((order.ticket(), Vec::new()));
            let fresh = section.check(value, self.segments.last().unwrap().0, Engine::Copy);
            assert_eq!(fresh, Verdict::Admit, "a fresh segment is ordered after every other");
        }
        let ticket = self.segments.last().unwrap().0;
        let n = seq();
        self.segments.last_mut().unwrap().1.push((key, n));
        section.mark(value, ticket, Engine::Copy);
        verdict
    }
}

/// The merged execution: every lane's segments sorted by ticket.
fn merged(lanes: &[ModelLane]) -> Vec<(usize, u64)> {
    let mut all: Vec<&(u64, Vec<(usize, u64)>)> = lanes.iter().flat_map(|l| l.segments.iter()).collect();
    all.sort_by_key(|s| s.0);
    all.into_iter().flat_map(|s| s.1.iter().copied()).collect()
}

/// Every resource's records execute in record order.
fn assert_record_order(executed: &[(usize, u64)], keys: usize) {
    for key in 1..=keys {
        let seqs: Vec<u64> = executed.iter().filter(|r| r.0 == key * 64).map(|r| r.1).collect();
        assert!(seqs.windows(2).all(|w| w[0] < w[1]), "resource {key} out of record order: {seqs:?}");
    }
}

#[test]
fn a_record_after_a_later_segment_on_its_resource_splits() {
    let order = Order::default();
    let mut lanes = [ModelLane::default(), ModelLane::default()];
    let mut seq = 0;
    let mut next = || {
        seq += 1;
        seq
    };
    // Lane 0 opens first (smaller ticket) on another resource.
    assert_eq!(lanes[0].record(&order, 64, 1, &mut next), Verdict::Admit);
    // Lane 1 records R, then lane 0 records R: lane 0 must follow lane 1.
    assert_eq!(lanes[1].record(&order, 128, 1, &mut next), Verdict::Admit);
    assert_eq!(lanes[0].record(&order, 128, 1, &mut next), Verdict::Split);
    assert_eq!(lanes[0].segments.len(), 2);
    // Lane 1 records R again after lane 0's split: lane 1's segment is now
    // ordered before the last writer, so lane 1 splits too.
    assert_eq!(lanes[1].record(&order, 128, 1, &mut next), Verdict::Split);
    assert_record_order(&merged(&lanes), 2);
}

#[test]
fn a_resource_recorded_at_an_older_value_orders_nothing() {
    let order = Order::default();
    let mut section = order.enter([64, 0]);
    section.mark(1, 2, Engine::Copy);
    // Same value, the resource's last segment is ordered later: split.
    assert_eq!(section.check(1, 1, Engine::Copy), Verdict::Split);
    // A later value: the old entry is submitted, nothing orders the record.
    assert_eq!(section.check(2, 0, Engine::Copy), Verdict::Admit);
}

#[test]
fn a_value_below_the_resource_mark_is_late() {
    let order = Order::default();
    let mut section = order.enter([64, 0]);
    section.mark(3, order.ticket(), Engine::Copy);
    assert_eq!(section.check(2, u64::MAX, Engine::Copy), Verdict::Late);
}

#[test]
fn two_keys_in_one_shard_take_it_once() {
    let order = Order::default();
    // 64 and 64 + 4096 hash to one shard: one lock, both keys marked.
    let (a, b) = (64usize, 64 + 4096);
    assert_eq!(shard_of(a), shard_of(b));
    let mut section = order.enter([a, b]);
    section.mark(1, 5, Engine::Copy);
    assert_eq!(section.check(1, 4, Engine::Copy), Verdict::Split);
    assert_eq!(section.check(1, 5, Engine::Copy), Verdict::Admit);
    drop(section);
    // A duplicate key takes the shard once (a second lock would deadlock).
    let mut again = order.enter([b, b]);
    assert_eq!(again.check(1, 6, Engine::Copy), Verdict::Admit);
}

#[test]
fn every_interleaving_keeps_each_resource_in_record_order() {
    // A deterministic walk over many interleavings of 4 lanes on 5 resources.
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    let mut rand = move |n: u64| {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state % n
    };
    for _ in 0..200 {
        let order = Order::default();
        let mut lanes: Vec<ModelLane> = (0..4).map(|_| ModelLane::default()).collect();
        let mut seq = 0u64;
        for _ in 0..60 {
            let lane = rand(4) as usize;
            let key = (rand(5) as usize + 1) * 64;
            lanes[lane].record(&order, key, 1, || {
                seq += 1;
                seq
            });
        }
        assert_record_order(&merged(&lanes), 5);
    }
}

#[test]
fn threaded_records_keep_each_resource_in_record_order() {
    let order = Arc::new(Order::default());
    // The record order of each resource: numbered inside its section.
    let seq = Arc::new(AtomicU64::new(0));
    let lanes: Arc<Vec<Mutex<ModelLane>>> = Arc::new((0..6).map(|_| Mutex::new(ModelLane::default())).collect());
    let threads: Vec<_> = (0..6)
        .map(|t| {
            let (order, seq, lanes) = (Arc::clone(&order), Arc::clone(&seq), Arc::clone(&lanes));
            std::thread::spawn(move || {
                let mut lane = lanes[t].lock().unwrap();
                for i in 0..2_000usize {
                    let key = ((i * 7 + t * 3) % 9 + 1) * 64;
                    lane.record(&order, key, 1, || seq.fetch_add(1, Ordering::SeqCst));
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    let lanes: Vec<ModelLane> = Arc::try_unwrap(lanes).ok().unwrap().into_iter().map(|m| m.into_inner().unwrap()).collect();
    let executed = merged(&lanes);
    assert_eq!(executed.len(), 6 * 2_000, "no record lost");
    assert_record_order(&executed, 9);
}

#[test]
fn a_direct_record_after_a_copy_record_of_one_resource_is_refused() {
    let order = Order::default();
    let mut section = order.enter([64, 0]);
    section.mark(1, 3, Engine::Copy);
    assert_eq!(section.check(1, 9, Engine::Direct), Verdict::DirectAfterCopy, "direct lists run first: no order");
    assert_eq!(section.check(2, 1, Engine::Direct), Verdict::Admit, "a later value: the direct queue waits the copy queue");
    drop(section);
    let mut other = order.enter([128, 0]);
    assert_eq!(other.check(2, 1, Engine::Direct), Verdict::Admit, "another resource is unordered with it");
}

#[test]
fn a_copy_record_after_a_direct_record_is_admitted_whatever_the_tickets() {
    let order = Order::default();
    let mut section = order.enter([64, 0]);
    // The RT/DS discard on the direct queue, then its first copy.
    section.mark(1, 9, Engine::Direct);
    assert_eq!(section.check(1, 2, Engine::Copy), Verdict::Admit, "every direct list runs before every copy list");
    section.mark(1, 2, Engine::Copy);
    assert_eq!(section.check(1, 1, Engine::Copy), Verdict::Split, "copy segments keep their ticket order");
    assert_eq!(section.check(1, 1, Engine::Direct), Verdict::DirectAfterCopy);
}

#[test]
fn two_reads_of_one_resource_on_both_engines_need_no_order() {
    // A GPU chunk read by a constant-buffer copy (copy queue), then by a
    // texture detile (direct queue) at the same value (live stall 12-21).
    let order = Order::default();
    let mut copy = order.enter_reading([64, 128], [true, false], [Region::WHOLE; 2]);
    assert_eq!(copy.check(1, 3, Engine::Copy), Verdict::Admit);
    copy.mark(1, 3, Engine::Copy);
    drop(copy);
    let mut detile = order.enter_reading([64, 192], [true, false], [Region::WHOLE; 2]);
    assert_eq!(detile.check(1, 9, Engine::Direct), Verdict::Admit, "read after read");
    detile.mark(1, 9, Engine::Direct);
    drop(detile);
    // The copy's mark survives the direct read: a direct write still waits.
    let mut write = order.enter([64, 0]);
    assert_eq!(write.check(1, 10, Engine::Direct), Verdict::DirectAfterCopy, "a direct write would run before the copy's read");
    // And the copy segments keep their order across the direct mark.
    assert_eq!(write.check(1, 2, Engine::Copy), Verdict::Split);
}

#[test]
fn a_direct_read_after_a_copy_write_is_refused() {
    let order = Order::default();
    let mut write = order.enter([64, 0]);
    write.mark(1, 3, Engine::Copy);
    drop(write);
    let mut read = order.enter_reading([64, 0], [true, false], [Region::WHOLE; 2]);
    assert_eq!(read.check(1, 9, Engine::Direct), Verdict::DirectAfterCopy, "it would read before the copy wrote");
    // A copy read after the write is in ticket order like any copy record.
    assert_eq!(read.check(1, 2, Engine::Copy), Verdict::Split);
    assert_eq!(read.check(1, 4, Engine::Copy), Verdict::Admit);
}

#[test]
fn a_key_named_as_read_and_write_is_a_write() {
    let order = Order::default();
    let mut both = order.enter_reading([64, 64], [true, false], [Region::WHOLE; 2]);
    both.mark(1, 3, Engine::Copy);
    drop(both);
    let mut read = order.enter_reading([64, 0], [true, false], [Region::WHOLE; 2]);
    assert_eq!(read.check(1, 9, Engine::Direct), Verdict::DirectAfterCopy);
}

#[test]
fn direct_segments_keep_their_ticket_order() {
    let order = Order::default();
    let mut section = order.enter([64, 0]);
    section.mark(1, 5, Engine::Direct);
    assert_eq!(section.check(1, 4, Engine::Direct), Verdict::Split);
    assert_eq!(section.check(1, 6, Engine::Direct), Verdict::Admit);
}

#[test]
fn engine_indices_cover_both_streams() {
    assert_eq!(Engine::ALL.map(Engine::index), [0, 1]);
}

/// Records `key` on `engine` at `value`; answers what it runs after.
fn after(order: &Order, key: usize, value: u64, engine: Engine, reads: bool) -> u64 {
    order.enter_reading([key, 0], [reads, false], [Region::WHOLE; 2]).after(value, engine)
}

#[test]
fn a_record_runs_after_the_newest_one_of_the_other_route_it_shares_bytes_with() {
    use Engine::{Copy, Direct};
    let order = Order::default();
    assert_eq!(after(&order, 64, 2, Direct, false), 0);
    assert_eq!(after(&order, 64, 3, Copy, true), 2, "it reads what the direct route wrote");
    assert_eq!(after(&order, 64, 4, Direct, true), 0, "two reads");
    assert_eq!(after(&order, 64, 5, Direct, false), 3, "a write after a read");
    assert_eq!(after(&order, 128, 5, Copy, false), 0, "another resource");
    order.completed([0, 5]);
    assert_eq!(after(&order, 64, 6, Copy, false), 0, "the direct route completed it");
}

#[test]
fn a_held_record_orders_the_other_route_by_the_value_it_was_sent_at() {
    let order = Order::default();
    let whole = [Region::WHOLE; 2];
    // Given 5 when it was recorded, sent at 9; it follows a copy at 4.
    assert_eq!(after(&order, 64, 4, Engine::Copy, false), 0);
    order.enter([64, 0]).mark(5, 1, Engine::Direct);
    order.sent([64, 0], [false; 2], whole, Engine::Direct, 9);
    assert_eq!(order.take_behind(9), [0, 4]);
    assert_eq!(order.take_behind(9), [0, 0], "a value is submitted once");
    assert_eq!(after(&order, 64, 10, Engine::Copy, false), 9);
}
