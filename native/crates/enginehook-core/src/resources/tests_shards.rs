//! The book's shards: keys name their shard, creators spread over shards,
//! lookups share a shard, and nothing crosses shards.

use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Barrier};
use std::thread;

use enginehook_contract::plan::{BufferFlags, BufferPlan};

use super::book::{SHARDS, STALE_KEY, home_shard, local, shard_of};
use super::*;

/// Buffers at `0x1_0000 * id` (or at the next forced address); the copy
/// clock is the test's, every queue clock already passed.
#[derive(Default)]
struct Fake {
    created: AtomicU64,
    next_va: AtomicU64,
    completed: AtomicU64,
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
        Proof::copy(self.completed.load(SeqCst))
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

/// Books `plan` from a thread whose home shard is none of `used`.
fn create_elsewhere(book: &ResourceBook<Fake>, used: &[usize], plan: Plan) -> (Key, Published) {
    for _ in 0..4 * SHARDS {
        let booked = thread::scope(|s| {
            s.spawn(|| (!used.contains(&home_shard())).then(|| book.create(plan).unwrap())).join().unwrap()
        });
        if let Some(booked) = booked {
            assert!(!used.contains(&shard_of(booked.0)));
            return booked;
        }
    }
    panic!("no thread got a new home shard");
}

#[test]
fn concurrent_creators_book_in_their_own_shards_and_the_count_holds() {
    let book = Arc::new(ResourceBook::new(Fake::default()));
    let per_thread: Vec<Vec<Key>> = thread::scope(|s| {
        let workers: Vec<_> = (0..8)
            .map(|_| {
                s.spawn(|| {
                    let mut kept = Vec::new();
                    for round in 0..500 {
                        let (k, _) = book.create(gpu(0x100)).unwrap();
                        book.upload(k, &[1], Dst::Buffer { offset: 0 }).unwrap();
                        if round % 2 == 0 {
                            book.release(k, 0).unwrap();
                        } else {
                            kept.push(k);
                        }
                    }
                    kept
                })
            })
            .collect();
        workers.into_iter().map(|w| w.join().unwrap()).collect()
    });
    for keys in &per_thread {
        // A thread's creates all land in its home shard.
        assert!(keys.iter().all(|k| shard_of(*k) == shard_of(keys[0])));
    }
    let mut shards: Vec<usize> = per_thread.iter().map(|keys| shard_of(keys[0])).collect();
    shards.sort_unstable();
    shards.dedup();
    assert!(shards.len() > 1, "eight creator threads spread over shards");
    assert_eq!(book.len(), 8 * 500);
    book.backend().completed.store(1, SeqCst);
    assert_eq!(book.collect(), 8 * 250);
    assert_eq!(book.len(), 8 * 250);
    for keys in &per_thread {
        for &k in keys {
            assert_eq!(book.with(k, |h, _| *h), Ok(0x100));
        }
    }
}

#[test]
fn a_key_reused_in_one_shard_never_names_an_entry_of_another() {
    let book = ResourceBook::new(Fake::default());
    let (a, _) = book.create(gpu(0x10)).unwrap();
    let (b, _) = create_elsewhere(&book, &[shard_of(a)], gpu(0x20));
    // Both are the first slot of their shard: different keys all the same.
    assert_eq!((local(a), local(b)), (0, 0));
    assert_ne!(a.index, b.index);
    book.release(a, 0).unwrap();
    book.backend().completed.store(1, SeqCst);
    assert_eq!(book.collect(), 1);
    let (c, _) = book.create(gpu(0x30)).unwrap();
    assert_eq!((c.index, c.generation), (a.index, 1), "the slot is reused in its own shard");
    assert_eq!(book.with(a, |_, _| ()), Err(STALE_KEY));
    // b's shard never saw the reuse: b's slot keeps generation 0.
    assert_eq!(book.with(b, |h, _| *h), Ok(0x20));
    assert_eq!(book.with(Key { index: b.index, generation: 1 }, |_, _| ()), Err(STALE_KEY));
    assert_eq!(book.with(c, |h, _| *h), Ok(0x30));
}

#[test]
fn an_address_lookup_asks_every_shard() {
    let book = ResourceBook::new(Fake::default());
    let (a, pa) = book.create(gpu(0x1000)).unwrap();
    // An aliasing object booked in another shard: both answer, and the
    // per-shard overlap list stays empty.
    book.backend().next_va.store(pa.gpu_va + 0x100, SeqCst);
    let (b, pb) = create_elsewhere(&book, &[shard_of(a)], gpu(0x100));
    assert_eq!(pb.gpu_va, pa.gpu_va + 0x100);
    let (c, pc) = create_elsewhere(&book, &[shard_of(a), shard_of(b)], gpu(0x100));
    let mut seen = Vec::new();
    book.gpu_hits(pa.gpu_va + 0x180, |offset, view| seen.push((offset, view.key)));
    seen.sort_by_key(|&(offset, _)| offset);
    assert_eq!(seen, vec![(0x80, b), (0x180, a)]);
    assert_eq!(book.gpu_overlapping(), 0);
    let mut seen = Vec::new();
    book.gpu_hits(pc.gpu_va + 4, |offset, view| seen.push((offset, view.key)));
    assert_eq!(seen, vec![(4, c)]);
    // Freed in its shard: gone from the lookup.
    book.release(b, 0).unwrap();
    book.backend().completed.store(1, SeqCst);
    assert_eq!(book.collect(), 1);
    let mut seen = Vec::new();
    book.gpu_hits(pa.gpu_va + 0x180, |_, view| seen.push(view.key));
    assert_eq!(seen, vec![a]);
}

#[test]
fn collect_frees_each_shard_on_its_own_clock() {
    let book = ResourceBook::new(Fake::default());
    let (a, _) = book.create(gpu(0x10)).unwrap();
    let (b, _) = create_elsewhere(&book, &[shard_of(a)], gpu(0x10));
    // a waits for a copy at 5, b for none.
    book.backend().completed.store(0, SeqCst);
    book.content_ready(a, 5).unwrap();
    book.release(a, 0).unwrap();
    book.release(b, 0).unwrap();
    assert_eq!(book.collect(), 1, "only b's shard had a due entry");
    assert_eq!(book.len(), 1);
    book.backend().completed.store(5, SeqCst);
    assert_eq!(book.collect(), 1);
    assert!(book.is_empty());
}

#[test]
fn readers_share_a_shard_and_a_writer_elsewhere_never_waits() {
    let book = ResourceBook::new(Fake::default());
    let (a, _) = book.create(gpu(0x10)).unwrap();
    let inside = Barrier::new(2);
    let done = Barrier::new(2);
    thread::scope(|s| {
        s.spawn(|| {
            book.with(a, |_, _| {
                inside.wait();
                // Held shared until the other thread finished its lookups.
                done.wait();
            })
            .unwrap();
        });
        inside.wait();
        // Same shard, shared: answers while the other lookup holds it.
        assert_eq!(book.with(a, |h, _| *h), Ok(0x10));
        // A create in another shard books while `a`'s shard is held.
        let (b, _) = create_elsewhere(&book, &[shard_of(a)], gpu(0x20));
        assert_eq!(book.with(b, |h, _| *h), Ok(0x20));
        done.wait();
    });
}
