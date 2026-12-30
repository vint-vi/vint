//! The freed record: a destroyed entry still names its addresses.

use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

use enginehook_contract::plan::{BufferFlags, BufferPlan};

use super::*;

/// Mapped buffers at distinct addresses; every clock already passed.
#[derive(Default)]
struct Fake {
    created: AtomicUsize,
}

impl Backend for Fake {
    type Host = u64;

    fn create_view(&self, _: &u64, _: &Plan, _: u64) -> Result<(u64, Published), Refusal> {
        Err(Refusal::new("fake-view"))
    }

    fn create(&self, plan: &Plan) -> Result<(u64, Published), Refusal> {
        let Plan::Buffer(b) = plan else { return Err(Refusal::new("fake-kind")) };
        let id = self.created.fetch_add(1, SeqCst) + 1;
        Ok((b.size, Published { resource: 0x5000 + id, gpu_va: 0x1_0000_0000 * id as u64, mapped: 0x10_0000 * id }))
    }
    fn upload(&self, _: &u64, _: &Plan, _: &[u8], _: Dst) -> Result<u64, Refusal> {
        Ok(1)
    }
    fn load(&self, _: &u64, _: &Plan, _: &Load) -> Result<Proof, Refusal> {
        Ok(Proof::copy(1))
    }
    fn completed(&self) -> Proof {
        Proof::copy(9)
    }
    fn queue_issued(&self) -> QueueUse {
        QueueUse::direct(3)
    }
    fn queue_completed(&self) -> QueueUse {
        QueueUse::direct(4)
    }
    fn queue_retired(&self) -> QueueUse {
        self.queue_completed()
    }
    fn measure(&self, size: &u64, _: &Plan) -> Measure {
        Measure { bytes: *size, mapped_len: *size, gpu_len: *size }
    }
    fn destroy(&self, _: Vec<u64>) {}
}

fn mapped(size: u64) -> Plan {
    Plan::Buffer(BufferPlan { size, stride: 0, flags: BufferFlags::default(), purpose: Purpose::Upload { persistent_map: true } })
}

#[test]
fn a_destroyed_entry_still_names_its_mapping_range_and_object() {
    let book = ResourceBook::new(Fake::default());
    let (a, pa) = book.create(mapped(0x100)).unwrap();
    let (_live, _) = book.create(mapped(0x100)).unwrap();
    book.release(a, 0).unwrap();
    let before = enginehook_contract::progress::now_ms();
    assert_eq!(book.freed().total(), 0, "release alone destroys nothing");
    assert_eq!(book.collect(), 1);
    assert_eq!(book.freed().total(), 1);

    let mut seen = Vec::new();
    let busy = book.freed().read(|f| seen.push(*f));
    assert_eq!(busy, 0);
    let [f] = seen[..] else { panic!("one record, got {seen:?}") };
    assert_eq!((f.number, f.key, f.published), (1, a, pa));
    assert_eq!((f.gpu_len, f.mapped_len), (0x100, 0x100));
    assert_eq!((f.released_direct, f.destroyed_copy, f.destroyed_direct), (3, 9, 4));
    assert_eq!((f.bytes, f.released_compute), (0x100, [0; 4]));
    assert!((before..=enginehook_contract::progress::now_ms()).contains(&f.at_ms));
    assert_eq!(f.hit(pa.mapped as u64 + 0x40), Some(Hit::Mapped { offset: 0x40 }));
    assert_eq!(f.hit(pa.gpu_va + 0xff), Some(Hit::Gpu { offset: 0xff }));
    assert_eq!(f.hit(pa.resource as u64), Some(Hit::Object));
    assert_eq!(f.hit(pa.gpu_va + 0x100), None, "one past the range");
}

#[test]
fn the_record_keeps_the_newest_destroys_first() {
    let book = ResourceBook::new(Fake::default());
    let extra = 5;
    for _ in 0..RECENT_FREES + extra {
        let (k, _) = book.create(mapped(0x10)).unwrap();
        book.release(k, 0).unwrap();
        book.collect();
    }
    let mut numbers = Vec::new();
    book.freed().read(|f| numbers.push(f.number));
    assert_eq!(numbers.len(), RECENT_FREES);
    assert_eq!(numbers[0], (RECENT_FREES + extra) as u64);
    assert_eq!(*numbers.last().unwrap(), extra as u64 + 1);
}

/// The freed record keeps who asked for the entry: the number of its create,
/// the call site and the tag.
#[test]
fn a_freed_entry_keeps_its_creator() {
    let book = ResourceBook::new(Fake::default());
    book.create(mapped(0x10)).unwrap();
    let line = line!() + 1;
    let (key, _) = book.create_tagged(mapped(0x20), "funnel").unwrap();
    book.release(key, 0).unwrap();
    assert_eq!(book.collect(), 1);
    let mut freed = None;
    book.freed().read(|f| freed = Some((f.created, f.origin.to_string())));
    assert_eq!(freed, Some((2, format!("enginehook-core/src/resources/tests_freed.rs:{line} [funnel]"))));
}
