//! The forced load (`probe_all`, `probe_all_install`): the batch planner,
//! the gameplay gate and the rows' decode. Compiled only with
//! `chunk-probe-all`.

use enginehook_seam::sitetable::SiteTable;

use super::probe_all::{Batch, Cursor, Gameplay, Slots, next_batch};
use super::probe_all_install::{ROWS, decode};

/// A module: `count` slots, occupied where `occupied` says.
struct Fake {
    count: u32,
    occupied: Vec<u32>,
}

impl Slots for Fake {
    fn count(&self) -> u32 {
        self.count
    }
    fn occupied(&self, slot: u32) -> bool {
        self.occupied.contains(&slot)
    }
}

fn fake(count: u32, occupied: &[u32]) -> Fake {
    Fake { count, occupied: occupied.to_vec() }
}

fn drain(modules: &[Fake], max: usize, scan: u32) -> Vec<Batch> {
    let mut cursor = Cursor::default();
    let mut out = Vec::new();
    while let Some(batch) = next_batch(&mut cursor, modules, max, scan) {
        out.push(batch);
        assert!(out.len() < 1000, "the planner ends");
    }
    out
}

#[test]
fn every_occupied_slot_is_planned_once_in_order() {
    let modules = [fake(10, &[1, 2, 3, 7, 9]), fake(4, &[0, 3])];
    let batches = drain(&modules, 2, 1 << 16);
    let planned: Vec<(usize, u32)> =
        batches.iter().flat_map(|b| b.slots.iter().map(move |s| (b.module, *s))).collect();
    assert_eq!(planned, [(0, 1), (0, 2), (0, 3), (0, 7), (0, 9), (1, 0), (1, 3)]);
    assert!(batches.iter().all(|b| b.slots.len() <= 2), "the batch bound holds");
}

#[test]
fn a_batch_never_spans_two_modules_and_the_last_one_says_so() {
    let modules = [fake(3, &[0, 1, 2]), fake(2, &[0, 1])];
    let batches = drain(&modules, 16, 1 << 16);
    assert_eq!(
        batches,
        [
            Batch { module: 0, slots: vec![0, 1, 2], last: true },
            Batch { module: 1, slots: vec![0, 1], last: true },
        ]
    );
}

#[test]
fn an_empty_module_still_ends_with_its_last_batch() {
    let modules = [fake(5, &[]), fake(0, &[]), fake(2, &[1])];
    let batches = drain(&modules, 4, 1 << 16);
    assert_eq!(
        batches,
        [
            Batch { module: 0, slots: vec![], last: true },
            Batch { module: 1, slots: vec![], last: true },
            Batch { module: 2, slots: vec![1], last: true },
        ]
    );
}

#[test]
fn the_scan_budget_splits_a_sparse_module() {
    let modules = [fake(10, &[9])];
    let batches = drain(&modules, 4, 4);
    assert_eq!(batches.len(), 3, "slots 0..4, 4..8, 8..10");
    assert!(batches[..2].iter().all(|b| b.slots.is_empty() && !b.last));
    assert_eq!(batches[2], Batch { module: 0, slots: vec![9], last: true });
}

#[test]
fn no_modules_plan_nothing() {
    assert!(drain(&[], 4, 4).is_empty());
}

#[test]
fn gameplay_begins_only_after_a_load_context_ends() {
    let mut gameplay = Gameplay::new();
    for (context, active) in [(1, false), (0, false), (2, false), (0, false), (3, false), (0, true), (4, false), (0, true)] {
        gameplay.set(context, 3, 5);
        assert_eq!(gameplay.active(), active, "context {context}");
    }
}

#[test]
fn the_compiled_rows_decode_to_the_engine_pair_and_29_stores() {
    let table = SiteTable::parse(ROWS).expect("rows parse");
    let plan = decode(&table).expect("rows decode");
    assert_eq!((plan.category, plan.flags, plan.mask), (0x16, 1, 1), "the engine's own request pair and mask");
    assert_eq!(plan.update, 0x9d9030);
    assert_eq!(plan.request, 0x44a6e0);
    assert_eq!(plan.make_handle, 0x4d9edb0);
    assert_eq!((plan.clear_flags, plan.remove), (0x4f66640, 0x4f665e0));
    assert_eq!((plan.requested, plan.loaded), (0x4e51f40, 0x4da2360));
    assert_eq!((plan.registry_count, plan.registry_array), (0xabcd208, 0xabcd200));
    assert_eq!(plan.gameplay_after, (3, 5));
    assert_eq!(plan.place_return, 0x2593e91, "after the case-12 call of the place");
    let mut stores: Vec<u8> = plan.stores.iter().map(|(_, s)| *s).collect();
    stores.dedup();
    assert_eq!(stores.len(), 29, "every store but SpatialNav (10) and NavMeshes (11)");
    assert!(!stores.contains(&10) && !stores.contains(&11));
}

#[test]
fn a_row_of_another_shape_is_refused_by_name() {
    let bad = ROWS.replacen("form = \"request-call\"", "form = \"request-cal\"", 1);
    let table = SiteTable::parse(&bad).expect("rows parse");
    assert_eq!(decode(&table).unwrap_err().name(), "chunk-probe-all-site-row");
    let missing = ROWS.replacen("form = \"remove-call\"", "form = \"store-module\"\nstore = 1", 1);
    let table = SiteTable::parse(&missing).expect("rows parse");
    assert_eq!(decode(&table).unwrap_err().name(), "chunk-probe-all-missing-row");
}

#[test]
fn reader_tallies_count_repeats_and_the_time_window() {
    use super::probe_readers::Readers;
    let mut readers = Readers::new();
    assert!(readers.record(0x10, 5, 3, true), "first access is new");
    assert!(!readers.record(0x10, 5, 900, false));
    assert!(!readers.record(0x10, 5, 1, true));
    assert!(readers.record(0x20, 4, 50, false));
    readers.saturate(0x20);
    let snap = readers.snapshot();
    let (rip, r) = snap[0];
    assert_eq!((rip, r.store, r.count, r.in_place, r.first_ms, r.last_ms, r.saturated), (0x10, 5, 3, 2, 1, 900, false));
    assert!(snap[1].1.saturated);
}
