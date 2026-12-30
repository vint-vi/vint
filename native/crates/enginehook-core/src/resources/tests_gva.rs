//! The GPU address index: lookup by GPU virtual address, kept at create and
//! collect, and its cost on the book's create and retire.

use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::time::Instant;

use enginehook_contract::plan::{BufferFlags, BufferPlan};

use super::*;

/// Buffers at `0x1_0000 * id` (or at the next forced address), each GPU
/// range as long as the plan; every clock already passed.
#[derive(Default)]
struct Fake {
    created: AtomicU64,
    /// When non-zero, the next create publishes this GPU address.
    next_va: AtomicU64,
}

impl Backend for Fake {
    type Host = u64;

    fn create_view(&self, _: &u64, _: &Plan, _: u64) -> Result<(u64, Published), Refusal> {
        Err(Refusal::new("fake-view"))
    }

    fn create(&self, plan: &Plan) -> Result<(u64, Published), Refusal> {
        let Plan::Buffer(b) = plan else { return Err(Refusal::new("fake-kind")) };
        let id = self.created.fetch_add(1, SeqCst) + 1;
        let forced = self.next_va.swap(0, SeqCst);
        let gpu_va = if forced != 0 { forced } else { 0x1_0000 * id };
        Ok((b.size, Published { resource: 0x5000 + id as usize, gpu_va, mapped: 0 }))
    }
    fn upload(&self, _: &u64, _: &Plan, _: &[u8], _: Dst) -> Result<u64, Refusal> {
        Ok(1)
    }
    fn load(&self, _: &u64, _: &Plan, _: &Load) -> Result<Proof, Refusal> {
        Ok(Proof::copy(1))
    }
    fn completed(&self) -> Proof {
        Proof::copy(u64::MAX)
    }
    fn queue_issued(&self) -> QueueUse {
        QueueUse::NONE
    }
    fn queue_completed(&self) -> QueueUse {
        QueueUse::NONE
    }
    fn queue_retired(&self) -> QueueUse {
        QueueUse::NONE
    }
    fn measure(&self, size: &u64, _: &Plan) -> Measure {
        Measure { bytes: *size, mapped_len: 0, gpu_len: *size }
    }
    fn destroy(&self, _: Vec<u64>) {}
}

fn gpu(size: u64) -> Plan {
    Plan::Buffer(BufferPlan { size, stride: 0, flags: BufferFlags::default(), purpose: Purpose::GpuOnly })
}

/// Per-op cost of create and of retire (release + collect) on a book that
/// already holds the slab size seen while driving (~160k entries). Run with
/// `cargo test --release -p enginehook-core book_op_cost -- --ignored --nocapture`.
#[test]
#[ignore = "micro-benchmark"]
fn book_op_cost() {
    const LIVE: usize = 160_000;
    const OPS: usize = 200_000;
    let book = ResourceBook::new(Fake::default());
    let mut keys: std::collections::VecDeque<Key> =
        (0..LIVE).map(|_| book.create(gpu(0x1000)).unwrap().0).collect();
    let mut create_ns = 0u128;
    let mut retire_ns = 0u128;
    for _ in 0..OPS {
        let t = Instant::now();
        let (key, _) = book.create(gpu(0x1000)).unwrap();
        create_ns += t.elapsed().as_nanos();
        keys.push_back(key);
        let old = keys.pop_front().unwrap();
        let t = Instant::now();
        book.release(old, 0).unwrap();
        assert_eq!(book.collect(), 1);
        retire_ns += t.elapsed().as_nanos();
    }
    // Read paths on the same live book: a key lookup and a GPU address lookup.
    let probe: Vec<Key> = keys.iter().step_by(LIVE / 1024).copied().collect();
    let t = Instant::now();
    let mut sum = 0u64;
    for i in 0..OPS {
        let k = probe[i % probe.len()];
        sum += book.with(k, |h, _| *h).unwrap();
    }
    let with_ns = t.elapsed().as_nanos();
    let t = Instant::now();
    for i in 0..OPS {
        let k = probe[i % probe.len()];
        sum += u64::from(book.ready(k).unwrap());
    }
    let ready_ns = t.elapsed().as_nanos();
    let mut va = Vec::with_capacity(probe.len());
    book.try_for_each(|v| {
        if va.len() < probe.len() && !matches!(v.state, State::Retiring { .. }) {
            va.push(v.published.gpu_va + 8);
        }
    })
    .unwrap();
    let t = Instant::now();
    for i in 0..OPS {
        book.gpu_hits(va[i % va.len()], |offset, _| sum += offset);
    }
    let gva_ns = t.elapsed().as_nanos();
    std::hint::black_box(sum);
    println!(
        "book_op_cost: live={LIVE} ops={OPS} create={} retire={} with={} ready={} gpu_hits={} ns/op",
        create_ns / OPS as u128,
        retire_ns / OPS as u128,
        with_ns / OPS as u128,
        ready_ns / OPS as u128,
        gva_ns / OPS as u128
    );
}

fn hits(book: &ResourceBook<Fake>, address: u64) -> Vec<(u64, Key, State)> {
    let mut out = Vec::new();
    book.gpu_hits(address, |offset, view| out.push((offset, view.key, view.state)));
    out
}

#[test]
fn an_address_names_the_entry_whose_gpu_range_holds_it() {
    let book = ResourceBook::new(Fake::default());
    let (a, pa) = book.create(gpu(0x1000)).unwrap();
    let (b, pb) = book.create(gpu(0x800)).unwrap();
    assert_eq!(hits(&book, pa.gpu_va), vec![(0, a, State::Allocated { pending: Proof::NONE })]);
    assert_eq!(hits(&book, pa.gpu_va + 0xfff)[0].1, a);
    assert_eq!(hits(&book, pb.gpu_va + 0x7ff)[0].0, 0x7ff);
    assert_eq!(hits(&book, pb.gpu_va)[0].1, b);
    // Past the end, before the first base, and address 0: nothing.
    assert!(hits(&book, pb.gpu_va + 0x800).is_empty());
    assert!(hits(&book, pa.gpu_va - 1).is_empty());
    assert!(hits(&book, 0).is_empty());
}

#[test]
fn a_retiring_entry_stays_indexed_until_collect_frees_its_slot() {
    let book = ResourceBook::new(Fake::default());
    let (a, pa) = book.create(gpu(0x100)).unwrap();
    book.release(a, 0).unwrap();
    let seen = hits(&book, pa.gpu_va + 0x10);
    assert_eq!(seen.len(), 1);
    assert!(matches!(seen[0].2, State::Retiring { .. }), "the walk saw retiring entries too");
    assert_eq!(book.collect(), 1);
    assert!(hits(&book, pa.gpu_va + 0x10).is_empty());
    // The freed slot is reused at a new address: only the new range answers.
    let (c, pc) = book.create(gpu(0x100)).unwrap();
    assert_eq!(c.index, a.index);
    assert!(hits(&book, pa.gpu_va).is_empty());
    assert_eq!(hits(&book, pc.gpu_va)[0].1, c);
}

#[test]
fn overlapping_ranges_are_all_found_and_removed_exactly() {
    let book = ResourceBook::new(Fake::default());
    let (outer, po) = book.create(gpu(0x10_0000)).unwrap();
    book.backend().next_va.store(po.gpu_va + 0x1000, SeqCst);
    let (inner, _) = book.create(gpu(0x100)).unwrap();
    book.backend().next_va.store(po.gpu_va, SeqCst);
    let (same, _) = book.create(gpu(0x10)).unwrap();
    assert_eq!(book.gpu_overlapping(), 2);
    let mut keys: Vec<Key> = hits(&book, po.gpu_va + 0x1008).iter().map(|h| h.1).collect();
    keys.sort_by_key(|k| k.index);
    assert_eq!(keys, vec![outer, inner]);
    assert_eq!(hits(&book, po.gpu_va).len(), 2);
    // Collecting the disjoint one leaves the overlapping ones answering.
    book.release(outer, 0).unwrap();
    book.collect();
    assert_eq!(hits(&book, po.gpu_va + 0x1008).iter().map(|h| h.1).collect::<Vec<_>>(), vec![inner]);
    assert_eq!(hits(&book, po.gpu_va)[0].1, same);
    book.release(inner, 0).unwrap();
    book.release(same, 0).unwrap();
    book.collect();
    assert_eq!(book.gpu_overlapping(), 0);
    assert!(hits(&book, po.gpu_va + 0x1008).is_empty());
}

#[test]
fn an_object_with_no_gpu_range_is_not_indexed() {
    let book = ResourceBook::new(Fake::default());
    // A GPU range of length 0 at a real address answers nothing.
    let (_, p) = book.create(gpu(0)).unwrap();
    assert!(hits(&book, p.gpu_va).is_empty());
    let mut index = super::gva::Index::default();
    assert_eq!(index.insert(0x1000, 0, 1), super::gva::Place::None);
    assert_eq!(index.insert(0, 0x10, 1), super::gva::Place::None);
}
