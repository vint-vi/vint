//! Failure-report views: summary, address lookup, recent creates.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::time::{Duration, Instant};

use enginehook_contract::plan::{BufferFlags, BufferPlan};

use super::*;

/// Hands out a fresh mapping and object pointer per create; refuses a plan
/// of size 0 by name.
#[derive(Default)]
struct Fake {
    created: AtomicUsize,
    /// The copy clock's completed value.
    done: AtomicU64,
    /// When set: `completed` would block (a stop on a thread holding the
    /// uploader's locks) and panics; the report must read `completed_seen`.
    blocking: std::sync::atomic::AtomicBool,
}

impl Backend for Fake {
    type Host = u64;

    fn create_view(&self, _: &u64, _: &Plan, _: u64) -> Result<(u64, Published), Refusal> {
        Err(Refusal::new("fake-view"))
    }

    fn create(&self, plan: &Plan) -> Result<(u64, Published), Refusal> {
        let Plan::Buffer(b) = plan else { return Err(Refusal::new("fake-kind")) };
        if b.size == 0 {
            return Err(Refusal::new("fake-empty"));
        }
        let id = self.created.fetch_add(1, SeqCst) + 1;
        let mapped = if b.purpose.mapped() { 0x10_0000 * id } else { 0 };
        let published = Published { resource: 0x5000 + id, gpu_va: 0x1_0000_0000 * id as u64, mapped };
        Ok((b.size, published))
    }
    fn upload(&self, _: &u64, _: &Plan, _: &[u8], _: Dst) -> Result<u64, Refusal> {
        Ok(1)
    }
    fn load(&self, _: &u64, _: &Plan, _: &Load) -> Result<Proof, Refusal> {
        Ok(Proof::copy(1))
    }
    fn completed(&self) -> Proof {
        assert!(!self.blocking.load(SeqCst), "a failure report submitted or waited on the copy clock");
        Proof::copy(self.done.load(SeqCst))
    }
    fn completed_seen(&self) -> Proof {
        Proof::copy(self.done.load(SeqCst))
    }
    fn queue_issued(&self) -> QueueUse {
        QueueUse::direct(7)
    }
    fn queue_completed(&self) -> QueueUse {
        QueueUse::NONE
    }
    fn queue_retired(&self) -> QueueUse {
        self.queue_completed()
    }
    fn measure(&self, size: &u64, plan: &Plan) -> Measure {
        measure(plan, size)
    }
    fn destroy(&self, _: Vec<u64>) {}
}

fn buffer(size: u64, purpose: Purpose) -> Plan {
    Plan::Buffer(BufferPlan { size, stride: 0, flags: BufferFlags::default(), purpose })
}

fn measure(_: &Plan, size: &u64) -> Measure {
    Measure { bytes: *size, mapped_len: *size, gpu_len: *size }
}

#[test]
fn summary_counts_states_and_purposes_with_bytes() {
    let book = ResourceBook::new(Fake::default());
    let (a, _) = book.create(buffer(0x100, Purpose::GpuOnly)).unwrap();
    let (_, _) = book.create(buffer(0x200, Purpose::Upload { persistent_map: true })).unwrap();
    let (c, _) = book.create(buffer(0x400, Purpose::Readback)).unwrap();
    book.upload(a, &[0; 4], Dst::Buffer { offset: 0 }).unwrap();
    book.release(c, 0).unwrap();
    let s = book.try_summary(measure).unwrap();
    assert_eq!(s.allocated, Tally { count: 2, bytes: 0x300 });
    assert_eq!(s.ready, Tally::default());
    assert_eq!(s.retiring, Tally { count: 1, bytes: 0x400 });
    let index = |p| PURPOSES.iter().position(|q| *q == p).unwrap();
    assert_eq!(s.by_purpose[index(Purpose::GpuOnly)], Tally { count: 1, bytes: 0x100 });
    assert_eq!(s.by_purpose[index(Purpose::Upload { persistent_map: true })], Tally { count: 1, bytes: 0x200 });
    assert_eq!(s.by_purpose[index(Purpose::Readback)], Tally { count: 1, bytes: 0x400 });
}

#[test]
fn lookup_names_the_mapping_gpu_range_and_object_an_address_hits() {
    let book = ResourceBook::new(Fake::default());
    let (_, first) = book.create(buffer(0x1000, Purpose::Upload { persistent_map: false })).unwrap();
    let (key, second) = book.create(buffer(0x1000, Purpose::GpuOnly)).unwrap();
    let addresses = [
        first.mapped as u64 + 0x20,
        first.mapped as u64 + 0x1000, // one past the end: nothing
        second.resource as u64,
        second.gpu_va + 0x10,
        0x20,
    ];
    let mut hits = Vec::new();
    book.try_lookup(&addresses, measure, |i, hit, view| hits.push((i, hit, view.key))).unwrap();
    hits.sort_by_key(|h| h.0);
    assert_eq!(hits.len(), 3);
    assert_eq!(hits[0].0, 0);
    assert_eq!(hits[0].1, Hit::Mapped { offset: 0x20 });
    assert_eq!(hits[1], (2, Hit::Object, key));
    assert_eq!(hits[2], (3, Hit::Gpu { offset: 0x10 }, key));
}

#[test]
fn a_held_lock_is_busy_not_a_deadlock() {
    let book = ResourceBook::new(Fake::default());
    let (key, _) = book.create(buffer(0x10, Purpose::GpuOnly)).unwrap();
    let _held = book.write(key);
    assert_eq!(book.try_summary(measure), Err(Busy));
    assert!(book.try_lookup(&[0x20], measure, |_, _, _| {}).is_err());
}

#[test]
fn recent_creates_keep_the_newest_and_their_outcome() {
    let book = ResourceBook::new(Fake::default());
    let total = RECENT_CREATES as u64 + 6;
    for i in 0..total {
        // Every tenth create is refused by the backend.
        let size = if i % 10 == 0 { 0 } else { 0x100 + i };
        let _ = book.create(buffer(size, Purpose::GpuOnly));
    }
    let mut seen = Vec::new();
    let busy = book.recent().read(|r| seen.push(r));
    assert_eq!(busy, 0);
    assert_eq!(book.recent().total(), total);
    assert_eq!(seen.len(), RECENT_CREATES);
    // Newest first; the oldest six were overwritten.
    assert_eq!(seen[0].number, total);
    assert_eq!(seen.last().unwrap().number, 7);
    for r in &seen {
        let i = r.number - 1;
        if i % 10 == 0 {
            assert_eq!(r.outcome, Outcome::Refused(Some(Refusal::new("fake-empty"))));
        } else {
            assert!(matches!(r.outcome, Outcome::Booked(_)));
            assert_eq!(r.plan, PlanSummary::of(&buffer(0x100 + i, Purpose::GpuOnly)));
        }
        assert!(r.origin.to_string().starts_with("enginehook-core/src/resources/tests_inspect.rs:"), "{}", r.origin);
    }
    assert_eq!(seen[0].plan.to_string(), format!("buffer {:#x} bytes stride=0 gpu-only", 0x100 + total - 1));
}

/// A create is identified without a stack walk: its number, its call site
/// and the tag it stated, in the live view and the create record alike.
#[test]
fn a_create_is_named_by_its_number_site_and_tag() {
    let book = ResourceBook::new(Fake::default());
    book.create(buffer(0x10, Purpose::GpuOnly)).unwrap();
    let line = line!() + 1;
    let (key, _) = book.create_tagged(buffer(0x20, Purpose::GpuOnly), "funnel").unwrap();
    let want = format!("enginehook-core/src/resources/tests_inspect.rs:{line} [funnel]");
    let mut live = None;
    book.try_for_each(|v| {
        if v.key == key {
            live = Some((v.created, v.origin.to_string()));
        }
    })
    .unwrap();
    assert_eq!(live, Some((2, want.clone())));
    let mut recent = Vec::new();
    book.recent().read(|r| recent.push((r.number, r.origin.to_string())));
    assert_eq!(recent[0], (2, want));
}

/// A completed upload nobody polled is ready in the report, and the book is
/// not changed by looking.
#[test]
fn summary_counts_completed_content_as_ready_without_promoting() {
    let book = ResourceBook::new(Fake::default());
    let (a, _) = book.create(buffer(0x100, Purpose::GpuOnly)).unwrap();
    book.create(buffer(0x200, Purpose::GpuOnly)).unwrap();
    book.upload(a, &[0; 4], Dst::Buffer { offset: 0 }).unwrap();
    let before = book.try_summary(measure).unwrap();
    assert_eq!(before.ready, Tally::default(), "the copy has not completed");
    assert_eq!(before.allocated, Tally { count: 2, bytes: 0x300 });
    book.backend.done.store(1, SeqCst);
    let s = book.try_summary(measure).unwrap();
    assert_eq!(s.completed, Proof::copy(1));
    assert_eq!(s.ready, Tally { count: 1, bytes: 0x100 });
    assert_eq!(s.landed, Tally { count: 1, bytes: 0x100 });
    assert_eq!(s.allocated, Tally { count: 1, bytes: 0x200 });
    let mut states = Vec::new();
    book.try_for_each(|v| states.push(v.state)).unwrap();
    assert!(states.iter().all(|s| matches!(s, State::Allocated { .. })), "the report promoted nothing");
}

/// Creators group by the seam call that asked, largest bytes first.
#[test]
fn creators_are_grouped_and_ranked_by_bytes() {
    let book = ResourceBook::new(Fake::default());
    for _ in 0..3 {
        book.create(buffer(0x10, Purpose::GpuOnly)).unwrap();
    }
    let (big, _) = book.create(buffer(0x1000, Purpose::GpuOnly)).unwrap();
    // Two call sites, the bigger one first.
    let creators = book.try_creators(measure, 12).unwrap();
    assert_eq!(creators.len(), 2);
    assert_eq!(creators[0].tally, Tally { count: 1, bytes: 0x1000 });
    assert_eq!(creators[1].tally, Tally { count: 3, bytes: 0x30 });
    book.release(big, 0).unwrap();
    let after = book.try_creators(measure, 12).unwrap();
    assert_eq!(after[0].tally, Tally { count: 3, bytes: 0x30 }, "a retiring entry is not live");
}

/// A chunked walk visits every entry once, in shard and slot order, and ends
/// at the last shard's end; a shard held exclusive answers `Busy`.
#[test]
fn a_chunked_walk_visits_every_entry_once() {
    let book = ResourceBook::new(Fake::default());
    let mut keys = Vec::new();
    for size in 1..=7u64 {
        keys.push(book.create(buffer(size * 0x10, Purpose::GpuOnly)).unwrap().0);
    }
    book.release(keys[3], 0).unwrap();
    let mut whole = Vec::new();
    book.try_for_each(|v| whole.push(v.key)).unwrap();
    let mut chunked = Vec::new();
    let mut next = Some(0);
    let mut chunks = 0;
    while let Some(start) = next {
        next = book.try_for_each_chunk(start, 3, |v| chunked.push(v.key)).unwrap();
        chunks += 1;
    }
    assert_eq!(chunked, whole, "the same entries in the same order");
    assert_eq!(chunks, 3, "7 slots in chunks of 3");
    assert_eq!(book.try_for_each_chunk(usize::MAX, 3, |_| panic!("past the end")).unwrap(), None);
    let held = book.write(keys[0]);
    assert_eq!(book.try_for_each_chunk(0, 3, |_| ()), Err(Busy));
    drop(held);
}

#[test]
fn a_batched_walk_sees_every_entry_once_and_consumes_unlocked() {
    let book = ResourceBook::new(Fake::default());
    let mut keys = Vec::new();
    for size in 1..=200u64 {
        keys.push(book.create(buffer(size, Purpose::GpuOnly)).unwrap().0);
    }
    let mut seen = Vec::new();
    book.try_for_each_batched(3, 0, Duration::ZERO, |v| v.key, |k| seen.push(k)).unwrap();
    let mut whole = Vec::new();
    book.try_for_each(|v| whole.push(v.key)).unwrap();
    assert_eq!(seen, whole);
    let held = book.write(keys[0]);
    assert_eq!(book.try_for_each_batched(3, 2, Duration::ZERO, |v| v.key, |_| ()), Err(Busy));
    drop(held);
}

/// Entries released, collected and booked between two batches (from the
/// consumer, which would deadlock if a shard were still held): no panic, and
/// an untouched entry is still seen exactly once.
#[test]
fn a_batched_walk_survives_entries_coming_and_going() {
    let book = ResourceBook::new(Fake::default());
    let mut keys = Vec::new();
    for size in 1..=200u64 {
        keys.push(book.create(buffer(size, Purpose::GpuOnly)).unwrap().0);
    }
    let kept: Vec<_> = keys.iter().copied().skip(1).step_by(2).collect();
    let mut gone: Vec<_> = keys.iter().copied().step_by(2).collect();
    let mut seen = Vec::new();
    book.try_for_each_batched(
        4,
        0,
        Duration::ZERO,
        |v| v.key,
        |k| {
            seen.push(k);
            if let Some(victim) = gone.pop() {
                book.release(victim, 0).unwrap();
                book.collect();
                book.create(buffer(8, Purpose::GpuOnly)).unwrap();
            }
        },
    )
    .unwrap();
    for key in kept {
        assert_eq!(seen.iter().filter(|k| **k == key).count(), 1);
    }
}

/// The longest one batch holds a shard with 130,000 entries booked. Run:
/// `cargo test --release -p enginehook-core batch_hold -- --ignored --nocapture`.
#[test]
#[ignore = "timing"]
fn batch_hold_bench() {
    let book = ResourceBook::new(Fake::default());
    for i in 0..130_000u64 {
        book.create(buffer(1 + i % 4096, Purpose::GpuOnly)).unwrap();
    }
    for slots in [512, 2048, usize::MAX] {
        let (mut worst, mut total) = (Duration::ZERO, Duration::ZERO);
        for _ in 0..20 {
            let mut next = Some(0);
            while let Some(start) = next {
                let mut batch = Vec::with_capacity(slots.min(200_000));
                let held = Instant::now();
                next = book
                    .try_for_each_chunk(start, slots, |v| batch.push((v.key, v.state, v.origin, v.published, *v.host)))
                    .unwrap();
                let held = held.elapsed();
                std::hint::black_box(&batch);
                worst = worst.max(held);
                total += held;
            }
        }
        println!("slots={slots}: longest hold {worst:?}, walk {:?}", total / 20);
    }
}

#[test]
fn the_summary_reads_the_clock_without_submitting() {
    let book = ResourceBook::new(Fake::default());
    let (a, _) = book.create(buffer(0x100, Purpose::GpuOnly)).unwrap();
    book.upload(a, &[0; 4], Dst::Buffer { offset: 0 }).unwrap();
    book.backend().done.store(1, SeqCst);
    book.backend().blocking.store(true, SeqCst);
    let s = book.try_summary(measure).unwrap();
    assert_eq!(s.completed, Proof::copy(1));
    assert_eq!(s.landed, Tally { count: 1, bytes: 0x100 });
}
