//! A source released before its views ([`super::views`]): the engine gives a
//! streamed chunk back while its deferred list still holds buffers over it.
//! The backend here knows which memory each view reads and refuses (panics on)
//! a destroy that would free it too early, on every path.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};
use std::sync::{Arc, Barrier, Mutex};
use std::thread;

use enginehook_contract::plan::{BufferFlags, BufferPlan};

use super::book::STALE_KEY;
use super::tests::DST;
use super::*;

/// One host: its id and, for a view, the id of the memory it reads.
#[derive(Debug)]
struct Memory {
    id: u64,
    of: Option<u64>,
    va: u64,
}

const SIZE: u64 = 0x1_0000;

#[derive(Default)]
struct Aliasing {
    created: AtomicU64,
    /// The copy clock, the direct queue's issued value (booked by every
    /// release) and its retired value.
    copy: AtomicU64,
    issued: AtomicU64,
    done: AtomicU64,
    /// Every host not destroyed: id -> the memory it reads.
    alive: Mutex<BTreeMap<u64, Option<u64>>>,
    order: Mutex<Vec<u64>>,
}

impl Aliasing {
    fn add(&self, of: Option<u64>, va: Option<u64>) -> (Memory, Published) {
        let id = self.created.fetch_add(1, SeqCst) + 1;
        self.alive.lock().unwrap().insert(id, of);
        let va = va.unwrap_or(id * 0x100_0000);
        (Memory { id, of, va }, Published { resource: 0x9_0000 + id as usize, gpu_va: va, mapped: 0 })
    }
}

impl Backend for Aliasing {
    type Host = Memory;

    fn create(&self, _: &Plan) -> Result<(Memory, Published), Refusal> {
        Ok(self.add(None, None))
    }
    fn create_view(&self, source: &Memory, _: &Plan, offset: u64) -> Result<(Memory, Published), Refusal> {
        assert!(self.alive.lock().unwrap().contains_key(&source.id), "a view over destroyed memory");
        Ok(self.add(Some(source.id), Some(source.va + offset)))
    }
    fn upload(&self, _: &Memory, _: &Plan, _: &[u8], _: Dst) -> Result<u64, Refusal> {
        Ok(1)
    }
    fn load(&self, _: &Memory, _: &Plan, _: &Load) -> Result<Proof, Refusal> {
        Ok(Proof::copy(1))
    }
    fn completed(&self) -> Proof {
        Proof::copy(self.copy.load(SeqCst))
    }
    fn queue_issued(&self) -> QueueUse {
        QueueUse::direct(self.issued.load(SeqCst))
    }
    fn queue_completed(&self) -> QueueUse {
        QueueUse::direct(self.done.load(SeqCst))
    }
    fn queue_retired(&self) -> QueueUse {
        self.queue_completed()
    }
    fn measure(&self, host: &Memory, _: &Plan) -> Measure {
        // A view owns no memory.
        Measure { bytes: if host.of.is_some() { 0 } else { SIZE }, mapped_len: 0, gpu_len: SIZE }
    }
    fn destroy(&self, hosts: Vec<Memory>) {
        let mut alive = self.alive.lock().unwrap();
        for host in hosts {
            assert!(alive.remove(&host.id).is_some(), "destroyed twice");
            assert!(alive.values().all(|of| *of != Some(host.id)), "memory {} freed under a view", host.id);
            self.order.lock().unwrap().push(host.id);
        }
    }
}

fn plan() -> Plan {
    Plan::Buffer(BufferPlan { size: SIZE, stride: 0, flags: BufferFlags::default(), purpose: Purpose::GpuOnly })
}

fn book() -> ResourceBook<Aliasing> {
    let book = ResourceBook::new(Aliasing::default());
    book.backend().copy.store(1, SeqCst);
    book
}

/// A chunk with content.
fn chunk(book: &ResourceBook<Aliasing>) -> Key {
    let (key, _) = book.create(plan()).unwrap();
    book.upload(key, &[1], DST).unwrap();
    key
}

fn view(book: &ResourceBook<Aliasing>, source: Key, offset: u64) -> Key {
    book.create_view(source, plan(), offset).unwrap().0
}

fn id(book: &ResourceBook<Aliasing>, key: Key) -> u64 {
    book.with(key, |host, _| host.id).unwrap()
}

/// Collects until nothing more goes (a source may be judged in a shard swept
/// before its view's).
fn settle(book: &ResourceBook<Aliasing>) -> usize {
    std::iter::repeat_with(|| book.collect()).take_while(|&n| n != 0).sum()
}

#[test]
fn a_source_released_first_keeps_its_memory_until_the_last_view_passed_its_own_queues() {
    let book = book();
    let source = chunk(&book);
    let (a, b) = (view(&book, source, 0), view(&book, source, 0x100));
    let memory = id(&book, source);
    book.release(source, 3).unwrap();
    // Released for everyone, once.
    assert_eq!(book.release(source, 3), Err(STALE_KEY));
    assert_eq!(book.with(source, |_, _| ()), Err(RETIRING));
    assert_eq!(book.upload(source, &[1], DST), Err(RETIRING));
    assert_eq!(book.create_view(source, plan(), 0).map(|_| ()), Err(RETIRING));
    // The source's own value passed long ago: the views hold it.
    book.backend().done.store(5, SeqCst);
    assert_eq!(settle(&book), 0);
    assert_eq!(book.holders_of(source), Ok(2));
    // The views still work.
    assert_eq!(book.ready(a), Ok(true));
    book.release(a, 6).unwrap();
    book.release(b, 9).unwrap();
    book.backend().done.store(6, SeqCst);
    assert_eq!(settle(&book), 1, "the first view");
    book.backend().done.store(8, SeqCst);
    assert_eq!(settle(&book), 0, "the last view's value, later than the source's");
    book.backend().done.store(9, SeqCst);
    assert_eq!(settle(&book), 2);
    assert!(book.is_empty());
    assert_eq!(book.backend().order.lock().unwrap().last(), Some(&memory), "the memory goes last");
    assert_eq!(book.release(source, 0), Err(STALE_KEY));
}

/// The view's use can be later than the source's in the ordinary order too.
#[test]
fn a_view_released_first_still_holds_the_source_until_its_later_value() {
    let book = book();
    let source = chunk(&book);
    let a = view(&book, source, 0);
    book.release(a, 9).unwrap();
    book.release(source, 3).unwrap();
    book.backend().done.store(8, SeqCst);
    assert_eq!(settle(&book), 0);
    book.backend().done.store(9, SeqCst);
    assert_eq!(settle(&book), 2);
}

/// Streamed content over an asset buffer: the asset's buffer goes at the
/// asset's destructor, the view's record 4 frames later, a list reads the view
/// in between.
#[test]
fn a_streamed_view_outlives_its_asset_buffer_by_the_engines_frames() {
    let book = book();
    let asset = chunk(&book);
    let streamed = view(&book, asset, 0);
    let backend = book.backend();
    for frame in 1..=6u64 {
        backend.issued.store(frame + 1, SeqCst);
        backend.done.store(frame - 1, SeqCst);
        match frame {
            1 => book.release(asset, QueueUse::NONE).unwrap(),
            5 => book.release(streamed, QueueUse::NONE).unwrap(),
            _ => {}
        }
        assert_eq!(book.collect(), 0, "frame {frame}");
        assert_eq!(backend.alive.lock().unwrap().len(), 2);
    }
    backend.done.store(6, SeqCst);
    assert_eq!(settle(&book), 2);
}

/// A slot and an address are reused only after the memory is gone, and the
/// old key never reaches a new entry.
#[test]
fn a_new_chunk_never_meets_a_released_one_that_views_still_hold() {
    let book = book();
    let old = chunk(&book);
    let old_va = book.with(old, |host, _| host.va).unwrap();
    let a = view(&book, old, 0);
    book.release(old, 0).unwrap();
    assert_eq!(settle(&book), 0);
    let new = chunk(&book);
    assert_ne!((old.index, old.generation), (new.index, new.generation));
    assert_ne!(old.index, new.index, "the held slot is not free");
    // The address index still answers the held range, as retiring only.
    let hits = |address| {
        let mut out = Vec::new();
        book.gpu_hits(address, |_, v| out.push((v.key, matches!(v.state, State::Retiring { .. }))));
        out
    };
    assert_eq!(hits(old_va), vec![(old, true)]);
    let summary = book.try_summary(|p, h| book.backend().measure(h, p)).unwrap();
    assert_eq!(summary.held, Tally { count: 1, bytes: SIZE });
    assert_eq!(summary.retiring, summary.held);
    book.release(a, 0).unwrap();
    assert_eq!(settle(&book), 2);
    assert_eq!(hits(old_va), vec![]);
    // The freed record names both, for a fault on the old address.
    let mut freed = Vec::new();
    book.freed().read(|f| freed.push(f.key));
    assert!(freed.contains(&old) && freed.contains(&a));
    // The slot may now serve a new entry: the old key stays stale.
    let reused = chunk(&book);
    assert_ne!(old, reused);
    assert_eq!(book.with(old, |_, _| ()), Err(STALE_KEY));
    assert_eq!(book.with(new, |_, _| ()), Ok(()));
}

/// A view nobody releases: the memory stays, the summary counts it, and the
/// one log line comes at the bound, once.
#[test]
fn a_view_that_never_goes_is_counted_and_never_freed() {
    let book = book();
    let source = chunk(&book);
    let a = view(&book, source, 0);
    book.release(source, 0).unwrap();
    let held = |book: &ResourceBook<Aliasing>| book.read(source).entry(source).unwrap().held;
    for _ in 0..HELD_BOUND - 1 {
        assert_eq!(book.collect(), 0);
    }
    assert_eq!(held(&book), HELD_BOUND - 1);
    assert_eq!(book.collect(), 0, "the bound logs, it frees nothing");
    assert_eq!(book.collect(), 0);
    assert_eq!(held(&book), HELD_BOUND + 1);
    let summary = book.try_summary(|p, h| book.backend().measure(h, p)).unwrap();
    assert_eq!(summary.held.count, 1);
    book.release(a, 0).unwrap();
    assert_eq!(settle(&book), 2);
}

/// A world teardown: hundreds of chunks given back in one pass, their views
/// released over the next frames, in another order and from other threads.
#[test]
fn a_teardown_gives_back_many_chunks_before_their_views() {
    const CHUNKS: usize = 300;
    let book = book();
    let sources: Vec<Key> = (0..CHUNKS).map(|_| chunk(&book)).collect();
    let mut views: Vec<Key> = (0..4 * CHUNKS).map(|i| view(&book, sources[i % CHUNKS], i as u64 * 16)).collect();
    book.backend().issued.store(2, SeqCst);
    for &source in sources.iter().rev() {
        book.release(source, 0).unwrap();
    }
    // Another order: a stride through the list.
    views = (0..views.len()).map(|i| views[i * 7 % views.len()]).collect();
    book.backend().done.store(2, SeqCst);
    assert_eq!(settle(&book), 0, "every chunk has a view");
    thread::scope(|s| {
        for part in views.chunks(views.len() / 4) {
            let book = &book;
            s.spawn(move || {
                for (i, &key) in part.iter().enumerate() {
                    book.release(key, 3 + i as u64 % 5).unwrap();
                }
            });
        }
        // The frame thread collects meanwhile (`destroy` checks each free).
        for done in 3..8 {
            book.backend().done.store(done, SeqCst);
            book.collect();
        }
    });
    settle(&book);
    assert!(book.is_empty());
    assert_eq!(book.backend().order.lock().unwrap().len(), 5 * CHUNKS);
}

/// The race of the live stop: views released, created and read on other
/// threads at the very moment the source is released, with a collect running.
#[test]
fn releases_and_creates_racing_the_sources_release_never_free_early() {
    for round in 0..200u64 {
        let book = book();
        let source = chunk(&book);
        let views: Vec<Key> = (0..3).map(|i| view(&book, source, i * 0x100)).collect();
        let start = Barrier::new(6);
        let late = Arc::new(Mutex::new(None));
        thread::scope(|s| {
            for (i, &key) in views.iter().enumerate() {
                let (book, start) = (&book, &start);
                s.spawn(move || {
                    start.wait();
                    book.release(key, i as u64 + round % 3).unwrap();
                });
            }
            {
                let (book, start, late) = (&book, &start, Arc::clone(&late));
                s.spawn(move || {
                    start.wait();
                    match book.create_view(source, plan(), 0x800) {
                        Ok((key, _)) => *late.lock().unwrap() = Some(key),
                        Err(r) => assert!(r == RETIRING || r == STALE_KEY, "{r:?}"),
                    }
                });
            }
            {
                let (book, start) = (&book, &start);
                s.spawn(move || {
                    start.wait();
                    book.release(source, round % 4).unwrap();
                });
            }
            start.wait();
            for done in 0..6 {
                book.backend().done.store(done, SeqCst);
                book.collect();
            }
        });
        book.backend().done.store(9, SeqCst);
        settle(&book);
        if let Some(key) = late.lock().unwrap().take() {
            assert_eq!(book.len(), 2, "the late view keeps the memory");
            book.release(key, 0).unwrap();
            settle(&book);
        }
        assert!(book.is_empty(), "round {round}");
    }
}

/// Random creates, releases and clock moves against a model: every collect
/// frees nothing the rule holds, and in the end everything goes.
#[test]
fn collect_frees_a_source_only_after_every_view_whatever_the_order() {
    let book = book();
    let mut seed = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = move |bound: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % bound
    };
    // (key, memory id, memory it reads, released at value).
    let mut model: Vec<(Key, u64, Option<u64>, Option<u64>)> = Vec::new();
    let mut done = 0;
    for _ in 0..4000 {
        match next(5) {
            0 => {
                let key = chunk(&book);
                model.push((key, id(&book, key), None, None));
            }
            1 | 2 => {
                let live: Vec<_> = model.iter().filter(|e| e.2.is_none() && e.3.is_none()).map(|e| (e.0, e.1)).collect();
                if !live.is_empty() {
                    let (source, memory) = live[next(live.len() as u64) as usize];
                    let key = view(&book, source, next(64) * 16);
                    model.push((key, id(&book, key), Some(memory), None));
                }
            }
            3 => {
                let live: Vec<usize> = (0..model.len()).filter(|&i| model[i].3.is_none()).collect();
                if !live.is_empty() {
                    let i = live[next(live.len() as u64) as usize];
                    let value = done + next(12);
                    book.release(model[i].0, value).unwrap();
                    model[i].3 = Some(value);
                }
            }
            _ => {
                done += next(3);
                book.backend().done.store(done, SeqCst);
                book.collect();
                let alive = book.backend().alive.lock().unwrap().clone();
                for &(_, id, _, released) in &model {
                    if released.is_none_or(|value| value > done) {
                        assert!(alive.contains_key(&id), "{id} freed before its own release value");
                    }
                }
                model.retain(|e| alive.contains_key(&e.1));
            }
        }
    }
    for (key, ..) in model.iter().filter(|e| e.3.is_none()) {
        book.release(*key, 0).unwrap();
    }
    book.backend().done.store(u64::MAX, SeqCst);
    settle(&book);
    assert!(book.is_empty());
}
