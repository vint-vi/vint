//! The proof walk: a batch counts only once its own status is a success; a
//! failure names its loads; a pending status ends the walk.

use enginehook_contract::plan::{Dst, StoredCodec};

use super::*;

fn record(value: u64, n: u32, ledger: &Ledger) -> Record {
    Record {
        value,
        slot: ledger.slot(value),
        file: 3,
        offset: 0x1000 * value + u64::from(n),
        stored_len: 100,
        raw_len: 400,
        codec: StoredCodec::GDeflate,
        dst: Dst::Texture { first: n, count: 1, top: 0 },
        resource: 0xABC0,
        enqueued: 0,
        at_ms: 0,
    }
}

#[test]
fn memory_recipe_ids_are_never_counted_as_disk_reads() {
    let file = record(1, 0, &Ledger::new(4));
    assert_eq!(file.file_bytes(), 100);
    for codec in [StoredCodec::Texture, StoredCodec::TextureBc] {
        assert_eq!(Record { stored_len: 8, codec, ..file }.file_bytes(), 0);
    }
}

/// Batches `1..=values`, `loads` loads each.
fn filled(slots: u32, values: u64, loads: u32) -> Ledger {
    let mut ledger = Ledger::new(slots);
    for v in 1..=values {
        ledger.open();
        for n in 0..loads {
            let r = record(v, n, &ledger);
            ledger.push(r);
        }
    }
    ledger
}

#[test]
fn successes_up_to_the_fence_retire_in_order() {
    let mut ledger = filled(4, 3, 1);
    assert_eq!(ledger.retire(2, |_| 0), (Some(2), None), "only what the fence passed");
    assert_eq!(ledger.oldest(), Some(3));
    assert_eq!(ledger.retire(2, |_| 0), (None, None), "nothing new");
    assert_eq!(ledger.retire(9, |_| 0), (Some(3), None));
    assert_eq!(ledger.oldest(), None);
}

#[test]
fn a_batch_of_loads_retires_whole_on_its_one_status() {
    let mut ledger = filled(4, 2, 3);
    let reads = std::cell::Cell::new(0);
    let read = |_slot: u32| {
        reads.set(reads.get() + 1);
        0
    };
    assert_eq!(ledger.retire(1, read), (Some(1), None));
    assert_eq!(reads.get(), 1, "one status read for the three loads");
    assert_eq!(ledger.oldest(), Some(2), "the three loads of batch 1 left together");
    assert!(!ledger.full());
    assert_eq!(ledger.retire(2, |_| 0), (Some(2), None));
    assert_eq!(ledger.oldest(), None);
}

#[test]
fn a_failed_status_names_its_batch_and_proves_nothing_past_it() {
    let mut ledger = filled(4, 3, 2);
    let first = record(2, 0, &ledger);
    let last = record(2, 1, &ledger);
    // The status of batch 2 failed with E_FAIL; the fence passed all three.
    let hr = |slot: u32| if slot == first.slot { 0x8000_4005u32 as i32 } else { 0 };
    let failed = Failed { first, last, loads: 2, hresult: 0x8000_4005u32 as i32 };
    assert_eq!(ledger.retire(3, hr), (Some(1), Some(failed)));
    // Batch 1 was retired before the failure; the failing one stays.
    assert_eq!(ledger.oldest(), Some(2));
    let named: Vec<u64> = ledger.batch(2).map(|r| r.offset).collect();
    assert_eq!(named, [first.offset, last.offset], "what a second try hands over");
    // Its second try succeeded: it and the ones behind it count.
    assert_eq!(ledger.retire(3, |_| 0), (Some(3), None));
}

#[test]
fn a_pending_status_ends_the_walk() {
    let mut ledger = filled(4, 2, 1);
    let hr = |slot: u32| if slot == 1 { E_PENDING } else { 0 };
    assert_eq!(ledger.retire(2, hr), (Some(1), None));
    assert_eq!(ledger.oldest(), Some(2));
}

#[test]
fn entries_wrap_and_the_ledger_is_full_at_capacity_in_batches() {
    let mut ledger = filled(2, 2, 5);
    assert!(ledger.full(), "two batches hold both status entries, whatever their loads");
    assert_eq!((ledger.slot(1), ledger.slot(2), ledger.slot(3)), (0, 1, 0));
    assert_eq!(ledger.retire(1, |_| 0), (Some(1), None));
    assert!(!ledger.full(), "batch 3 reuses the entry of the proven batch 1");
}

/// Two callers wait for the same oldest batch; the first takes the freed
/// slot. The second finds the ledger full again and must wait again, not stop.
#[test]
fn a_ledger_refilled_by_another_caller_is_not_stuck() {
    let mut ledger = filled(2, 2, 1);
    assert!(ledger.stuck_at(1), "batch 1 is waited for and unproven");
    assert_eq!(ledger.retire(1, |_| 0), (Some(1), None));
    assert!(!ledger.stuck_at(1), "a slot is free");
    ledger.open();
    let r = record(3, 0, &ledger);
    ledger.push(r);
    assert!(ledger.full());
    assert!(!ledger.stuck_at(1), "full of later batches");
}

/// The report's memory of what was unpacked last: the newest loads, in order.
#[test]
fn the_last_loads_proven_are_kept() {
    let mut ledger = filled(8, 5, 3);
    assert_eq!(ledger.finished().len(), 0);
    assert_eq!(ledger.retire(4, |_| 0), (Some(4), None));
    let kept: Vec<(u64, u64)> = ledger.finished().iter().map(|(r, _)| (r.value, r.offset & 0xFFF)).collect();
    assert_eq!(kept.len(), FINISHED);
    assert_eq!((kept[0], kept[FINISHED - 1]), ((2, 1), (4, 2)), "twelve were proven, the newest eight stay");
    let (open, batches) = ledger.open_loads();
    assert_eq!((open.len(), batches, open[0].value), (3, 1, 5));
}
