//! Book semantics against a fake backend: no GPU, a fence the test advances.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use enginehook_contract::plan::{BufferFlags, BufferPlan, LoadLane};

use super::book::{CPU_ONLY_UPLOAD, RETIRING, STALE_KEY, ZERO_FENCE};
use super::*;

pub(super) struct Fake {
    completed: AtomicU64,
    /// Each DirectStorage queue's clock and its newest value: timelines of
    /// their own.
    direct_done: AtomicU64,
    loads_done: [AtomicU64; LoadLane::COUNT],
    loads: [AtomicU64; LoadLane::COUNT],
    /// The engine queue's clock: its own timeline, never the copy clock.
    queue_done: AtomicU64,
    /// The most the retirement's direct clock answers (a list recorded
    /// before a release still open or running); `u64::MAX`: nothing held.
    retire_held: AtomicU64,
    /// One async compute queue's clock (index 1): a third timeline.
    compute_done: AtomicU64,
    /// The compute queue's newest issued value, read by every release.
    compute_issued: AtomicU64,
    next_fence: AtomicU64,
    created: AtomicUsize,
    pub(super) destroyed: Mutex<Vec<u32>>,
    refuse_create: Mutex<bool>,
    /// Set to the book so `create` can call back into it (lock-free proof).
    book: OnceLock<Weak<ResourceBook<Fake>>>,
}

impl Fake {
    pub(super) fn new() -> Self {
        Self {
            completed: AtomicU64::new(0),
            direct_done: AtomicU64::new(0),
            loads_done: Default::default(),
            loads: Default::default(),
            queue_done: AtomicU64::new(0),
            retire_held: AtomicU64::new(u64::MAX),
            compute_done: AtomicU64::new(0),
            compute_issued: AtomicU64::new(0),
            next_fence: AtomicU64::new(0),
            created: AtomicUsize::new(0),
            destroyed: Mutex::new(Vec::new()),
            refuse_create: Mutex::new(false),
            book: OnceLock::new(),
        }
    }
}

impl Backend for Fake {
    type Host = u32;

    fn create(&self, _plan: &Plan) -> Result<(u32, Published), Refusal> {
        if let Some(b) = self.book.get().and_then(Weak::upgrade) {
            // Would deadlock if the book held its lock across the backend.
            let _ = b.len();
        }
        if *self.refuse_create.lock().unwrap() {
            return Err(Refusal::new("fake-refused"));
        }
        let id = self.created.fetch_add(1, SeqCst) as u32;
        Ok((id, Published { resource: 0x1000 + id as usize, gpu_va: 0, mapped: 0 }))
    }

    fn create_view(&self, _source: &u32, _plan: &Plan, offset: u64) -> Result<(u32, Published), Refusal> {
        if offset == u64::MAX {
            return Err(Refusal::new("fake-view-refused"));
        }
        let id = self.created.fetch_add(1, SeqCst) as u32;
        Ok((id, Published { resource: 0x1000 + id as usize, gpu_va: 0, mapped: 0 }))
    }

    fn upload(&self, _h: &u32, _p: &Plan, _b: &[u8], _d: Dst) -> Result<u64, Refusal> {
        if let Some(b) = self.book.get().and_then(Weak::upgrade) {
            let _ = b.len();
        }
        Ok(self.next_fence.fetch_add(1, SeqCst) + 1)
    }

    fn load(&self, _h: &u32, _p: &Plan, load: &Load) -> Result<Proof, Refusal> {
        if load.raw_len == 0 {
            return Err(Refusal::new("fake-load-empty"));
        }
        let lane = LoadLane::of(load.dst);
        Ok(Proof::load(lane, self.loads[lane.index()].fetch_add(1, SeqCst) + 1))
    }

    fn completed(&self) -> Proof {
        Proof { copy: self.completed.load(SeqCst), direct: self.direct_done.load(SeqCst), loads: self.loads_done.each_ref().map(|done| done.load(SeqCst)) }
    }

    fn queue_issued(&self) -> QueueUse {
        let mut clocks = QueueUse::NONE;
        clocks.0[1] = self.compute_issued.load(SeqCst);
        clocks
    }

    fn queue_completed(&self) -> QueueUse {
        let mut clocks = QueueUse::NONE;
        clocks.0[0] = self.queue_done.load(SeqCst);
        clocks.0[1] = self.compute_done.load(SeqCst);
        clocks
    }

    fn queue_retired(&self) -> QueueUse {
        let mut clocks = self.queue_completed();
        clocks.0[0] = clocks.0[0].min(self.retire_held.load(SeqCst));
        clocks
    }

    fn measure(&self, _: &u32, _: &Plan) -> Measure {
        Measure::default()
    }

    fn destroy(&self, hosts: Vec<u32>) {
        self.destroyed.lock().unwrap().extend(hosts);
    }
}

fn buffer(purpose: Purpose) -> Plan {
    Plan::Buffer(BufferPlan { size: 256, stride: 0, flags: BufferFlags::default(), purpose })
}

pub(super) fn gpu() -> Plan {
    buffer(Purpose::GpuOnly)
}

pub(super) const DST: Dst = Dst::Buffer { offset: 0 };

pub(super) fn complete(book: &ResourceBook<Fake>, fence: u64) {
    book.backend().completed.store(fence, SeqCst);
}

pub(super) fn complete_queue(book: &ResourceBook<Fake>, value: u64) {
    book.backend().queue_done.store(value, SeqCst);
}

fn complete_compute(book: &ResourceBook<Fake>, value: u64) {
    book.backend().compute_done.store(value, SeqCst);
}

#[test]
fn create_books_and_publishes() {
    let book = ResourceBook::new(Fake::new());
    let (key, published) = book.create(gpu()).unwrap();
    assert_eq!(published.resource, 0x1000);
    assert_eq!(book.len(), 1);
    assert_eq!(book.with(key, |h, p| (*h, p.purpose())).unwrap(), (0, Purpose::GpuOnly));
    assert_eq!(book.ready(key), Ok(false), "allocation is not content");
}

#[test]
fn refused_create_books_nothing() {
    let book = ResourceBook::new(Fake::new());
    *book.backend().refuse_create.lock().unwrap() = true;
    assert_eq!(book.create(gpu()).unwrap_err().name(), "fake-refused");
    assert!(book.is_empty());
    *book.backend().refuse_create.lock().unwrap() = false;
    let (key, _) = book.create(gpu()).unwrap();
    assert_eq!(super::book::local(key), 0, "the refused create consumed no slot");
}

#[test]
fn unknown_key_is_stale() {
    let book = ResourceBook::new(Fake::new());
    let key = Key { index: 7, generation: 0 };
    assert_eq!(book.with(key, |_, _| ()), Err(STALE_KEY));
    assert_eq!(book.ready(key), Err(STALE_KEY));
    assert_eq!(book.release(key, 1), Err(STALE_KEY));
}

#[test]
fn upload_is_pending_until_the_fence_completes() {
    let book = ResourceBook::new(Fake::new());
    let (key, _) = book.create(gpu()).unwrap();
    book.upload(key, &[1, 2, 3], DST).unwrap();
    assert_eq!(book.ready(key), Ok(false));
    complete(&book, 0);
    assert_eq!(book.ready(key), Ok(false));
    complete(&book, 1);
    assert_eq!(book.ready(key), Ok(true));
    // Stays ready once promoted.
    complete(&book, 1);
    assert_eq!(book.ready(key), Ok(true));
}

#[test]
fn second_upload_makes_it_unready_until_its_fence() {
    let book = ResourceBook::new(Fake::new());
    let (key, _) = book.create(gpu()).unwrap();
    book.upload(key, &[1], DST).unwrap();
    complete(&book, 1);
    assert_eq!(book.ready(key), Ok(true));
    book.upload(key, &[2], DST).unwrap();
    assert_eq!(book.ready(key), Ok(false));
    complete(&book, 2);
    assert_eq!(book.ready(key), Ok(true));
}

#[test]
fn content_ready_uses_the_producer_fence() {
    let book = ResourceBook::new(Fake::new());
    let (key, _) = book.create(gpu()).unwrap();
    assert_eq!(book.content_ready(key, 0), Err(ZERO_FENCE));
    book.content_ready(key, 5).unwrap();
    complete(&book, 4);
    assert_eq!(book.ready(key), Ok(false));
    complete(&book, 5);
    assert_eq!(book.ready(key), Ok(true));
}

#[test]
fn cpu_only_upload_is_refused() {
    let book = ResourceBook::new(Fake::new());
    let (key, _) = book.create(buffer(Purpose::CpuOnly)).unwrap();
    assert_eq!(book.upload(key, &[1], DST), Err(CPU_ONLY_UPLOAD));
}

#[test]
fn retiring_entry_refuses_use_and_double_release() {
    let book = ResourceBook::new(Fake::new());
    let (key, _) = book.create(gpu()).unwrap();
    book.release(key, 3).unwrap();
    assert_eq!(book.with(key, |_, _| ()), Err(RETIRING));
    assert_eq!(book.upload(key, &[1], DST), Err(RETIRING));
    assert_eq!(book.content_ready(key, 1), Err(RETIRING));
    assert_eq!(book.ready(key), Err(RETIRING));
    assert_eq!(book.release(key, 3), Err(STALE_KEY), "double release");
}

#[test]
fn release_waits_for_the_upload_on_the_copy_clock_and_the_last_use_on_the_queue_clock() {
    let book = ResourceBook::new(Fake::new());
    let (a, _) = book.create(gpu()).unwrap();
    book.upload(a, &[1], DST).unwrap(); // pending copy value 1
    assert_eq!(book.retiring(), 0);
    book.release(a, 0).unwrap();
    complete(&book, 0);
    assert_eq!(book.collect(), 0);
    assert_eq!(book.retiring(), 1);
    assert_eq!(book.len(), 1, "pending upload value 1 not reached on the copy clock");
    complete(&book, 1);
    assert_eq!(book.collect(), 1);
    assert_eq!((book.len(), book.retiring()), (0, 0));

    let (b, _) = book.create(gpu()).unwrap();
    book.upload(b, &[1], DST).unwrap(); // pending copy value 2
    book.release(b, 9).unwrap();
    complete(&book, 2);
    complete_queue(&book, 8);
    assert_eq!(book.collect(), 0);
    assert_eq!(book.len(), 1, "queue last use 9 not reached");
    complete_queue(&book, 9);
    assert_eq!(book.collect(), 1);
    assert_eq!(book.len(), 0);
}

#[test]
fn a_copy_access_holds_the_release_but_gives_no_content() {
    // A first-use initialisation on the copy clock (a target's discard):
    // the release waits it, the entry stays without content.
    let book = ResourceBook::new(Fake::new());
    let (key, _) = book.create(gpu()).unwrap();
    assert_eq!(book.copy_access(key, 0), Err(ZERO_FENCE));
    book.copy_access(key, 4).unwrap();
    complete(&book, 4);
    assert_eq!(book.ready(key), Ok(false), "an initialisation is no content");
    book.release(key, 0).unwrap();
    assert_eq!(book.copy_access(key, 5), Err(RETIRING), "a retiring entry takes no access");
    let (other, _) = book.create(gpu()).unwrap();
    book.copy_access(other, 7).unwrap();
    book.release(other, 0).unwrap();
    complete(&book, 6);
    assert_eq!(book.collect(), 1, "only the first: the second waits its access at 7");
    complete(&book, 7);
    assert_eq!(book.collect(), 1);
}

#[test]
fn a_copy_between_two_entries_books_the_destination_and_holds_the_source() {
    use std::num::NonZeroU64;
    let book = ResourceBook::new(Fake::new());
    let (old, _) = book.create(gpu()).unwrap();
    let (new, _) = book.create(gpu()).unwrap();
    assert_eq!(book.with_copied(old, old, |_, _| Ok::<_, ()>(None)), Err(STALE_KEY));
    let hosts = book.with_copied(old, new, |from, to| Ok::<_, ()>(NonZeroU64::new(u64::from(*from + *to) + 5))).unwrap();
    assert_eq!(hosts, Ok(NonZeroU64::new(6)), "both hosts handed to the producer");
    assert_eq!(book.ready(new), Ok(false), "the copy is the destination's pending content");
    book.release(old, 0).unwrap();
    complete(&book, 5);
    assert_eq!(book.collect(), 0, "the source outlives the copy that reads it");
    assert_eq!(book.ready(new), Ok(false));
    complete(&book, 6);
    assert_eq!(book.ready(new), Ok(true));
    assert_eq!(book.collect(), 1);
}

#[test]
fn the_two_clocks_are_never_compared_with_each_other() {
    // A copy clock far ahead of the queue clock proves nothing about the
    // queue's last use: only the queue clock frees a released buffer.
    let book = ResourceBook::new(Fake::new());
    let (key, _) = book.create(gpu()).unwrap();
    book.release(key, 5).unwrap();
    complete(&book, 1_000);
    complete_queue(&book, 4);
    assert_eq!(book.collect(), 0);
    complete_queue(&book, 5);
    assert_eq!(book.collect(), 1);
}

#[test]
fn an_upload_submitted_while_releasing_raises_only_the_copy_value() {
    let book = ResourceBook::new(Fake::new());
    let (key, _) = book.create(gpu()).unwrap();
    book.release(key, 2).unwrap();
    // The entry is retiring: a new upload is refused, the copy value stays 0.
    assert_eq!(book.upload(key, &[1], DST), Err(RETIRING));
    complete_queue(&book, 2);
    assert_eq!(book.collect(), 1);
}

#[test]
fn collect_destroys_only_completed_and_reuses_the_slot() {
    let book = ResourceBook::new(Fake::new());
    let (a, _) = book.create(gpu()).unwrap();
    let (b, _) = book.create(gpu()).unwrap();
    let (live, _) = book.create(gpu()).unwrap();
    book.release(a, 2).unwrap();
    book.release(b, 5).unwrap();
    complete_queue(&book, 3);
    assert_eq!(book.collect(), 1, "exactly the completed one");
    assert_eq!(*book.backend().destroyed.lock().unwrap(), vec![0]);
    assert_eq!(book.len(), 2);
    // `a` is gone for good; its key is stale, not retiring.
    assert_eq!(book.with(a, |_, _| ()), Err(STALE_KEY));
    // The freed slot is reused with a bumped generation.
    let (c, _) = book.create(gpu()).unwrap();
    assert_eq!(c.index, a.index);
    assert_eq!(c.generation, a.generation + 1);
    assert_eq!(book.with(a, |_, _| ()), Err(STALE_KEY), "old key never names the new entry");
    assert!(book.with(c, |_, _| ()).is_ok());
    assert!(book.with(live, |_, _| ()).is_ok());
    complete_queue(&book, 5);
    assert_eq!(book.collect(), 1);
    assert_eq!(*book.backend().destroyed.lock().unwrap(), vec![0, 1]);
    assert_eq!(book.collect(), 0, "a second collect in the same frame frees nothing more");
}

#[test]
fn a_slot_at_the_last_generation_is_never_reused() {
    let book = ResourceBook::new(Fake::new());
    let (a, _) = book.create(gpu()).unwrap();
    // Age the slot to its last generation: the key that names it now.
    book.write(a).slots[super::book::local(a)].generation = u32::MAX;
    let a = Key { index: a.index, generation: u32::MAX };
    book.release(a, 0).unwrap();
    assert_eq!(book.collect(), 1);
    let (b, _) = book.create(gpu()).unwrap();
    assert_ne!(b.index, a.index, "a wrapped generation would let a stale key name the new entry");
    assert_eq!(book.with(a, |_, _| ()), Err(STALE_KEY));
    assert_eq!(book.with(Key { index: a.index, generation: 0 }, |_, _| ()), Err(STALE_KEY));
}

#[test]
fn backend_is_never_called_under_the_lock() {
    let book = Arc::new(ResourceBook::new(Fake::new()));
    book.backend().book.set(Arc::downgrade(&book)).ok().unwrap();
    // create and upload both call `book.len()` from inside the backend.
    let (key, _) = book.create(gpu()).unwrap();
    book.upload(key, &[1], DST).unwrap();
    book.release(key, 1).unwrap();
    complete(&book, 1);
    complete_queue(&book, 1);
    book.collect();
    assert!(book.is_empty());
}

#[test]
fn concurrent_create_release_collect_keeps_the_count() {
    let book = Arc::new(ResourceBook::new(Fake::new()));
    let mut threads = Vec::new();
    for _ in 0..4 {
        let book = Arc::clone(&book);
        threads.push(std::thread::spawn(move || {
            for _ in 0..200 {
                let (k, _) = book.create(gpu()).unwrap();
                book.upload(k, &[1], DST).unwrap();
                book.release(k, 0).unwrap();
            }
        }));
    }
    for t in threads {
        t.join().unwrap();
    }
    complete(&book, u64::MAX);
    complete_queue(&book, u64::MAX);
    complete_compute(&book, u64::MAX);
    book.collect();
    assert!(book.is_empty());
    assert_eq!(book.backend().destroyed.lock().unwrap().len(), 800);
}

#[test]
fn a_release_waits_for_every_engine_queue_not_only_the_direct_one() {
    // Last read by a compute list (compute clock 7) while the direct queue
    // is already far ahead: only the compute clock frees it.
    let book = ResourceBook::new(Fake::new());
    let (key, _) = book.create(gpu()).unwrap();
    // The caller passes only the direct queue's value; the book reads the
    // compute queue's newest issued value itself.
    book.backend().compute_issued.store(7, SeqCst);
    book.release(key, 3).unwrap();
    complete_queue(&book, 1_000);
    complete_compute(&book, 6);
    assert_eq!(book.collect(), 0, "the compute queue has not passed its last use");
    complete_compute(&book, 7);
    assert_eq!(book.collect(), 1);
    // A later release booked with the compute queue idle frees on the direct
    // clock alone.
    let (other, _) = book.create(gpu()).unwrap();
    book.release(other, QueueUse::direct(1_001)).unwrap();
    assert_eq!(book.collect(), 0, "the caller's direct value is kept");
    complete_queue(&book, 1_001);
    assert_eq!(book.collect(), 1);
}

#[test]
fn a_release_inside_the_upload_window_never_destroys_the_copy_destination() {
    // The engine releases the key and the frame collects in the gap between
    // the backend's upload and the book's copy booking (the window a
    // concurrent release could hit). The copy (fence 1) is still in flight,
    // so nothing may be destroyed until the copy clock reaches it.
    let book = Arc::new(ResourceBook::new(Fake::new()));
    let (key, _) = book.create(gpu()).unwrap();
    let racing = Arc::clone(&book);
    super::book::hook::set_after_upload(move || {
        racing.release(key, 0).unwrap();
        assert_eq!(racing.collect(), 0, "the uploading call still holds the host");
        assert!(racing.backend().destroyed.lock().unwrap().is_empty());
    });
    book.upload(key, &[1], DST).unwrap();
    assert_eq!(book.collect(), 0, "the copy fence was booked on the retiring entry");
    assert!(book.backend().destroyed.lock().unwrap().is_empty());
    complete(&book, 1);
    assert_eq!(book.collect(), 1, "freed once the copy completed");
    assert_eq!(*book.backend().destroyed.lock().unwrap(), vec![0]);
}

#[test]
fn a_produced_fence_is_booked_after_a_producer_that_ran_outside_the_lock() {
    let book = Arc::new(ResourceBook::new(Fake::new()));
    let (key, _) = book.create(gpu()).unwrap();
    let inner = Arc::clone(&book);
    // The producer calls back into the book (it would deadlock under the
    // slab lock) and releases the key while its work is "in flight".
    let produced = book
        .with_produced(key, |_, _| {
            let _ = inner.len();
            inner.release(key, 0).unwrap();
            assert_eq!(inner.collect(), 0, "the producing call still holds the host");
            Ok::<_, Refusal>(std::num::NonZeroU64::new(3))
        })
        .unwrap()
        .unwrap();
    assert_eq!(produced.map(|f| f.get()), Some(3));
    complete(&book, 2);
    assert_eq!(book.collect(), 0, "the produced fence was booked on the retiring entry's copy clock");
    complete(&book, 3);
    assert_eq!(book.collect(), 1, "freed once the produced work completed");
    // A retiring entry is refused before the producer runs.
    let (other, _) = book.create(gpu()).unwrap();
    book.release(other, 0).unwrap();
    let refused = book.with_produced(other, |_, _| -> Result<_, Refusal> { panic!("never produced") });
    assert_eq!(refused.unwrap_err(), RETIRING);
}

fn stored(raw_len: u32) -> Load {
    Load { file: 0, offset: 0, stored_len: 8, raw_len, codec: StoredCodec::GDeflate, dst: DST }
}

#[test]
fn a_load_is_pending_until_its_own_queue_proves_it() {
    let book = ResourceBook::new(Fake::new());
    let (key, _) = book.create(gpu()).unwrap();
    assert_eq!(book.load(key, &stored(16)), Ok(Proof::load(LoadLane::Buffers, 1)));
    assert_eq!(book.ready(key), Ok(false), "a submitted load is not content");
    complete(&book, 9);
    book.backend().loads_done[LoadLane::Textures.index()].store(9, SeqCst);
    assert_eq!(book.ready(key), Ok(false), "neither the uploads nor the other queue prove it");
    book.backend().loads_done[LoadLane::Buffers.index()].store(1, SeqCst);
    assert_eq!(book.ready(key), Ok(true));
}

#[test]
fn an_entry_released_under_a_load_and_a_copy_waits_for_both() {
    let book = ResourceBook::new(Fake::new());
    let (key, _) = book.create(gpu()).unwrap();
    book.load(key, &stored(16)).unwrap();
    assert_eq!(book.upload(key, &[1], DST), Ok(1));
    book.release(key, 0).unwrap();
    complete(&book, 1);
    assert_eq!(book.collect(), 0, "the disk still writes it");
    complete(&book, 0);
    book.backend().loads_done[LoadLane::Buffers.index()].store(1, SeqCst);
    assert_eq!(book.collect(), 0, "the copy still writes it");
    complete(&book, 1);
    assert_eq!(book.collect(), 1);
}

#[test]
fn a_released_entry_waits_for_both_upload_routes() {
    use enginehook_contract::proof::DIRECT_ROUTE;
    let book = ResourceBook::new(Fake::new());
    let (key, _) = book.create(gpu()).unwrap();
    // Its first-use discard on the direct route, then a copy into it.
    book.copy_access(key, 4 | DIRECT_ROUTE).unwrap();
    assert_eq!(book.upload(key, &[1], DST), Ok(1));
    book.release(key, 0).unwrap();
    complete(&book, 9);
    assert_eq!(book.collect(), 0, "the copy route says nothing of the direct one");
    book.backend().direct_done.store(4, SeqCst);
    assert_eq!(book.collect(), 1);
}

#[test]
fn load_refusals_book_nothing() {
    let book = ResourceBook::new(Fake::new());
    let (cpu, _) = book.create(buffer(Purpose::CpuOnly)).unwrap();
    assert_eq!(book.load(cpu, &stored(16)), Err(CPU_ONLY_UPLOAD));
    let (key, _) = book.create(gpu()).unwrap();
    assert_eq!(book.load(key, &stored(0)).unwrap_err().name(), "fake-load-empty");
    assert_eq!(book.ready(key), Ok(false), "a refused load leaves the entry without content");
    book.release(key, 0).unwrap();
    assert_eq!(book.load(key, &stored(16)), Err(RETIRING));
}

#[test]
fn collect_reads_the_retirement_clock_not_the_completed_one() {
    // A list recorded before the release is still open: the backend holds
    // the retirement clock below the booked value although the queue's own
    // clock passed it.
    let book = ResourceBook::new(Fake::new());
    let (key, _) = book.create(gpu()).unwrap();
    book.release(key, 5).unwrap();
    book.backend().retire_held.store(4, SeqCst);
    complete_queue(&book, 9);
    assert_eq!(book.collect(), 0, "held: not destroyed");
    assert!(book.backend().destroyed.lock().unwrap().is_empty());
    book.backend().retire_held.store(u64::MAX, SeqCst);
    assert_eq!(book.collect(), 1);
}
