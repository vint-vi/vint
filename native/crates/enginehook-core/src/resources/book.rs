//! The slab behind [`ResourceBook`]: slots, free list, generations, retirement.
//!
//! The slab is split into [`SHARDS`] shards, each its own slots, free list,
//! retiring list and GPU address index behind its own `RwLock`. A key's low
//! [`SHARD_BITS`] bits name its shard, so a key operation locks that shard
//! only: lookups (`with`, the first half of `upload`/`load`/producers) take
//! it shared, bookings and releases exclusive. A create books in its
//! thread's home shard (assigned round robin at the thread's first create),
//! so concurrent creators book in different shards. Nothing needs an order
//! across shards: a slot's generation, an entry's clocks and its retirement
//! are the shard's own, and `collect` frees each shard under its own lock.
//!
//! The backend is never called while a shard is held: `create` runs before
//! booking, `upload` and `with_produced` run on an `Arc` clone of the host
//! object, and `collect` hands destroyed hosts to the backend after
//! unlocking. No call holds two shards at once except the reports' `try_`
//! walks, which never wait.

use std::num::NonZeroU64;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, RwLockReadGuard, RwLockWriteGuard};

use enginehook_telemetry::lock::{LockStats, TimedRwLock};

use enginehook_telemetry::{count, counters, timed};

use super::{Backend, Dst, Key, Load, Plan, Proof, Published, QueueUse, Refusal, State};

/// Per resource create, release, upload and readiness query: the slab's
/// shards, summed into one row.
static SLAB: LockStats = LockStats::new("core/resource-book");

/// Key index bits that name the shard (the low bits).
pub(super) const SHARD_BITS: u32 = 4;
/// Shards of the slab.
pub(super) const SHARDS: usize = 1 << SHARD_BITS;
const SHARD_MASK: u32 = SHARDS as u32 - 1;
/// Slots per shard: the key index (`local << SHARD_BITS | shard`) stays
/// below `u32::MAX`, so `index + 1` never wraps for a packed key.
const SHARD_SLOTS: u32 = u32::MAX >> SHARD_BITS;

/// Retiring entries `collect` judges per hold of a shard's lock.
pub(super) const COLLECT_RUN: usize = 32;

/// The shard a key names.
pub(super) fn shard_of(key: Key) -> usize {
    (key.index & SHARD_MASK) as usize
}

/// The slot a key names inside its shard.
pub(super) fn local(key: Key) -> usize {
    (key.index >> SHARD_BITS) as usize
}

/// The calling thread's home shard: where its creates book.
pub(super) fn home_shard() -> usize {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    thread_local! {
        static HOME: usize = NEXT.fetch_add(1, Relaxed) % SHARDS;
    }
    HOME.with(|home| *home)
}

counters! {
    pub BOOK_CREATE = "book/create";
    pub BOOK_UPLOAD = "book/upload";
    pub BOOK_CONTENT_READY = "book/content-ready";
    pub BOOK_LOAD = "book/load";
    pub BOOK_RELEASE = "book/release";
    pub BOOK_COLLECT = "book/collect";
    pub BOOK_COLLECT_DESTROYED = "book/collect-destroyed";
    // The clock reads inside `collect` (the copy clock first submits the
    // open upload batch), timed apart from the sweep.
    pub BOOK_COLLECT_CLOCKS = "book/collect-clocks";
    // The part of `book/create` outside the book: the backend's create (heap
    // and resource creation). The rest is the create record and the booking.
    pub BOOK_CREATE_BACKEND = "book/create-backend";
    // GPU address -> entry lookups (module `gva`), timed: under the lock.
    pub BOOK_GVA_LOOKUPS = "book/gva-lookups";
    // Views booked over another entry's memory (`super::views`).
    pub BOOK_VIEW = "book/view";
}

/// The key does not name a live entry: unknown slot, old generation, or an
/// entry already released.
pub const STALE_KEY: Refusal = Refusal::new("stale-key");
/// The entry is released and waiting for the GPU; nothing may use it.
pub const RETIRING: Refusal = Refusal::new("retiring");
/// A `CpuOnly` resource has no GPU copy; the engine writes its host RAM.
pub const CPU_ONLY_UPLOAD: Refusal = Refusal::new("cpu-only-upload");
/// A producer reported completion with fence 0 (no fence at all).
pub const ZERO_FENCE: Refusal = Refusal::new("zero-fence");
/// More live resources than a `u32` slot index can name.
pub const BOOK_FULL: Refusal = Refusal::new("book-full");

pub(super) struct Entry<H> {
    pub(super) plan: Plan,
    pub(super) host: Arc<H>,
    pub(super) state: State,
    /// What the create handed back: read only by failure reports.
    pub(super) published: Published,
    /// The seam call that asked for it and its create's number (0 = a view):
    /// read only by failure reports.
    pub(super) origin: super::Origin,
    pub(super) created: u64,
    /// The newest copy-clock value of a copy that reads this entry (a
    /// streamed texture's retained mips copied into its successor,
    /// [`ResourceBook::with_copied`]); 0 = none. The release books it with the
    /// pending upload, so the object outlives every copy that reads it.
    pub(super) copy_read: Proof,
    /// The published GPU range and where the slab's index keeps it.
    pub(super) gpu: super::gva::Range,
    /// The host whose memory this entry is a view of ([`super::views`]), or
    /// `None` for an entry that owns its memory. Dropped when `collect`
    /// destroyed the view: until then the source's host is shared and the
    /// source cannot be destroyed.
    pub(super) view_of: Option<Arc<H>>,
    /// Collects that found this retiring entry past every clock and its host
    /// still shared ([`super::views::HELD_BOUND`]).
    pub(super) held: u32,
}

pub(super) struct Slot<H> {
    pub(super) generation: u32,
    pub(super) entry: Option<Entry<H>>,
}

pub(super) struct Slab<H> {
    /// This shard's number: the low bits of its keys.
    pub(super) shard: u32,
    pub(super) slots: Vec<Slot<H>>,
    free: Vec<u32>,
    /// `Retiring` entries, filed by the clock that holds them back
    /// ([`super::retire`]): `collect` visits only those a clock released.
    retiring: super::retire::Retiring,
    live: usize,
    /// GPU address -> slot ([`super::gva`]), kept with the slots.
    pub(super) gpu: super::gva::Index,
}

impl<H> Slab<H> {
    fn new(shard: u32) -> Self {
        Self { shard, slots: Vec::new(), free: Vec::new(), retiring: Default::default(), live: 0, gpu: Default::default() }
    }

    /// The key of this shard's slot `local`.
    pub(super) fn key(&self, local: u32, generation: u32) -> Key {
        Key { index: local << SHARD_BITS | self.shard, generation }
    }

    /// `key` must name this shard (the caller locked it by [`shard_of`]).
    pub(super) fn entry_mut(&mut self, key: Key) -> Result<&mut Entry<H>, Refusal> {
        let slot = self.slots.get_mut(local(key)).ok_or(STALE_KEY)?;
        match &mut slot.entry {
            Some(e) if slot.generation == key.generation => Ok(e),
            _ => Err(STALE_KEY),
        }
    }

    pub(super) fn entry(&self, key: Key) -> Result<&Entry<H>, Refusal> {
        let slot = self.slots.get(local(key)).ok_or(STALE_KEY)?;
        match &slot.entry {
            Some(e) if slot.generation == key.generation => Ok(e),
            _ => Err(STALE_KEY),
        }
    }

    /// A live (not retiring) entry, shared.
    pub(super) fn live_entry(&self, key: Key) -> Result<&Entry<H>, Refusal> {
        let e = self.entry(key)?;
        if matches!(e.state, State::Retiring { .. }) {
            return Err(RETIRING);
        }
        Ok(e)
    }

    /// A live (not retiring) entry.
    pub(super) fn live_entry_mut(&mut self, key: Key) -> Result<&mut Entry<H>, Refusal> {
        let e = self.entry_mut(key)?;
        if matches!(e.state, State::Retiring { .. }) {
            return Err(RETIRING);
        }
        Ok(e)
    }

    pub(super) fn insert(&mut self, mut entry: Entry<H>) -> Result<Key, Refusal> {
        let index = match self.free.pop() {
            Some(i) => i,
            None => {
                let i = u32::try_from(self.slots.len()).ok().filter(|&i| i < SHARD_SLOTS).ok_or(BOOK_FULL)?;
                self.slots.push(Slot { generation: 0, entry: None });
                i
            }
        };
        entry.gpu.place = self.gpu.insert(entry.gpu.base, entry.gpu.len, index);
        let slot = &mut self.slots[index as usize];
        slot.entry = Some(entry);
        self.live += 1;
        let generation = slot.generation;
        Ok(self.key(index, generation))
    }
}

impl<H> Slab<H> {
    /// Judges `candidates`: an entry that is done leaves its slot for `dead`
    /// (whose capacity the caller made), every other is filed again. One found
    /// shared for the [`super::views::HELD_BOUND`]th time is named in `overdue`.
    fn free_done(&mut self, candidates: &[u32], completed: &Proof, retired: &QueueUse, dead: &mut Vec<(Key, Entry<H>)>, overdue: &mut Vec<Key>) {
        for &index in candidates {
            let shard = self.shard;
            let slot = &mut self.slots[index as usize];
            let verdict = match &mut slot.entry {
                Some(Entry { state: State::Retiring { copy, queue }, host, held, .. }) => {
                    let verdict = super::retire::verdict(copy, queue, completed, retired, Arc::strong_count(host) == 1);
                    if verdict == super::retire::Verdict::Shared {
                        *held = held.saturating_add(1);
                        if *held == super::views::HELD_BOUND {
                            overdue.push(Key { index: index << SHARD_BITS | shard, generation: slot.generation });
                        }
                    }
                    verdict
                }
                // Only `collect` frees a retiring slot: not reached.
                _ => super::retire::Verdict::Shared,
            };
            if verdict != super::retire::Verdict::Done {
                self.retiring.file(index, verdict);
                continue;
            }
            let entry = slot.entry.take().expect("judged above");
            let generation = slot.generation;
            // A slot whose generation would wrap is never reused: a
            // wrapped generation would make a stale key name a new entry.
            if let Some(next) = generation.checked_add(1) {
                slot.generation = next;
                self.free.push(index);
            }
            let key = self.key(index, generation);
            self.gpu.remove(&entry.gpu, index);
            self.live -= 1;
            dead.push((key, entry));
        }
    }
}

/// Books what proves submitted content on an entry: it is not ready until
/// each producer named there reached its value; a `Retiring` entry (released while the
/// copy was submitted) keeps living until the GPU finished writing it.
fn book_content(state: &mut State, proof: Proof) {
    match state {
        State::Allocated { pending } => *pending = pending.and(proof),
        State::Ready => *state = State::Allocated { pending: proof },
        State::Retiring { copy, .. } => *copy = copy.and(proof),
    }
}

/// One shard on its own cache line: shards taken by different threads never
/// share the lock word.
#[repr(align(64))]
pub(super) struct Shard<H>(pub(super) TimedRwLock<Slab<H>>, pub(super) Retiring);

/// The length of a shard's retiring list, stored under its exclusive lock:
/// `collect` skips a shard with none without locking it. A stale zero only
/// delays a free to the next collect, never allows an early one.
#[derive(Default)]
pub(super) struct Retiring(pub(super) AtomicUsize);

/// The book. One per process (the adapter owns the instance).
pub struct ResourceBook<B: Backend> {
    pub(super) backend: B,
    pub(super) shards: [Shard<B::Host>; SHARDS],
    pub(super) recent: super::RecentCreates,
    /// The last destroys, read only by failure reports.
    pub(super) freed: super::RecentFrees,
    /// Parent texture -> readback child ties ([`super::readback`]).
    pub(super) readback: super::ReadbackChildren,
    /// Dropped content waiting for its next ask ([`super::retained`]).
    pub(super) retained: super::retained::Retained,
}

impl<B: Backend> ResourceBook<B> {
    pub fn new(backend: B) -> Self {
        Self {
            backend,
            shards: std::array::from_fn(|i| Shard(TimedRwLock::new(&SLAB, Slab::new(i as u32)), Retiring::default())),
            recent: super::RecentCreates::default(),
            freed: super::RecentFrees::default(),
            readback: super::ReadbackChildren::default(),
            retained: super::retained::Retained::default(),
        }
    }

    /// The parent -> readback child ties; the children are booked here too.
    pub fn readback(&self) -> &super::ReadbackChildren {
        &self.readback
    }

    pub fn backend(&self) -> &B {
        &self.backend
    }

    // A panic while a shard is held cannot leave it half-updated (every
    // mutation is a single field store or push), so poisoning is ignored.

    /// Shard `shard`, shared: lookups.
    pub(super) fn read_shard(&self, shard: usize) -> RwLockReadGuard<'_, Slab<B::Host>> {
        self.shards[shard].0.read().unwrap_or_else(|p| p.into_inner())
    }

    /// Shard `shard`, exclusive: bookings, releases, frees.
    pub(super) fn write_shard(&self, shard: usize) -> RwLockWriteGuard<'_, Slab<B::Host>> {
        self.shards[shard].0.write().unwrap_or_else(|p| p.into_inner())
    }

    /// `key`'s shard, shared.
    pub(super) fn read(&self, key: Key) -> RwLockReadGuard<'_, Slab<B::Host>> {
        self.read_shard(shard_of(key))
    }

    /// `key`'s shard, exclusive.
    pub(super) fn write(&self, key: Key) -> RwLockWriteGuard<'_, Slab<B::Host>> {
        self.write_shard(shard_of(key))
    }

    /// Creates and books. Calls `backend.create` outside the lock, then books
    /// the result as `Allocated { pending: 0 }`. On a backend refusal nothing
    /// is booked and the refusal is returned. Every create and refusal is
    /// recorded in [`Self::recent`] with its number and the call that asked.
    #[track_caller]
    pub fn create(&self, plan: Plan) -> Result<(Key, Published), Refusal> {
        self.create_for(&plan, super::Origin::here(""))
    }

    /// [`Self::create`] for a call site that serves several engine entries:
    /// `tag` names the one asking, in the failure reports only.
    #[track_caller]
    pub fn create_tagged(&self, plan: Plan, tag: &'static str) -> Result<(Key, Published), Refusal> {
        self.create_for(&plan, super::Origin::here(tag))
    }

    fn create_for(&self, plan: &Plan, origin: super::Origin) -> Result<(Key, Published), Refusal> {
        timed!(BOOK_CREATE);
        enginehook_telemetry::by_role!(Create);
        enginehook_contract::progress::note(enginehook_contract::progress::Signal::Create);
        let number = self.recent.begin();
        let booked = self.create_booked(plan, origin, number);
        self.recent.record(number, plan, origin, booked.map(|(key, _)| key));
        booked
    }

    fn create_booked(&self, plan: &Plan, origin: super::Origin, created: u64) -> Result<(Key, Published), Refusal> {
        let (host, published) = timed!(BOOK_CREATE_BACKEND, self.backend.create(plan))?;
        // Fields only, outside the lock: the GPU range the index keeps.
        let gpu_len = self.backend.measure(&host, plan).gpu_len;
        let gpu = super::gva::Range { base: published.gpu_va, len: gpu_len, place: super::gva::Place::None };
        let host = Arc::new(host);
        let entry = Entry {
            plan: *plan,
            host: Arc::clone(&host),
            state: State::Allocated { pending: Proof::NONE },
            published,
            origin,
            created,
            copy_read: Proof::NONE,
            gpu,
            view_of: None,
            held: 0,
        };
        let booked = self.write_shard(home_shard()).insert(entry);
        match booked {
            Ok(key) => Ok((key, published)),
            Err(r) => {
                // Not booked: the entry was dropped by `insert`, so this is
                // the only reference. Roll back the host object.
                if let Ok(h) = Arc::try_unwrap(host) {
                    self.backend.destroy(vec![h]);
                }
                Err(r)
            }
        }
    }

    /// Runs `f` on the entry's host object and plan under its shard's shared
    /// lock (other lookups run alongside; a booking or release in the same
    /// shard waits). `f` must be short and must not call back into the book.
    /// Refuses a stale key and a `Retiring` entry (`retiring`).
    pub fn with<R>(&self, key: Key, f: impl FnOnce(&B::Host, &Plan) -> R) -> Result<R, Refusal> {
        let slab = self.read(key);
        let e = slab.live_entry(key)?;
        Ok(f(&e.host, &e.plan))
    }

    /// Runs the producer `f` on the entry's host object and plan **outside**
    /// the lock (it may record and submit GPU work), and when it answers
    /// `Ok(Some(fence))` books that fence as the content's readiness, like
    /// [`Self::upload`]: a host `Arc` is held from the first lock to the
    /// booking, so a release racing the producer cannot destroy the object
    /// (`collect` refuses a shared host) and the booking lands in the
    /// retiring entry's copy clock. The fence is non-zero by type: nothing
    /// is refused after the producer's side effect. A stale key or a
    /// `Retiring` entry is refused before `f` runs.
    pub fn with_produced<E>(
        &self,
        key: Key,
        f: impl FnOnce(&B::Host, &Plan) -> Result<Option<NonZeroU64>, E>,
    ) -> Result<Result<Option<NonZeroU64>, E>, Refusal> {
        let (host, plan) = {
            let slab = self.read(key);
            let e = slab.live_entry(key)?;
            (Arc::clone(&e.host), e.plan)
        };
        let produced = f(&host, &plan);
        if let Ok(Some(fence)) = produced {
            count!(BOOK_CONTENT_READY);
            let fence = fence.get();
            let mut slab = self.write(key);
            // The held `host` keeps the slot (and its generation) alive.
            let e = slab.entry_mut(key)?;
            // Released while the producer ran: the GPU still writes the
            // object until the produced work is done (`book_content`).
            book_content(&mut e.state, Proof::upload(fence));
            drop(slab);
        }
        drop(host);
        Ok(produced)
    }

    /// [`Self::with_produced`] for a producer that writes `key`'s content
    /// from `source`'s (a GPU copy of the mips a replaced texture holds): both
    /// hosts are held from the lock to the booking, `f` runs outside the
    /// lock, and its fence is booked as `key`'s pending content **and** as a
    /// copy read of `source` (its release then waits it), so neither object can be
    /// destroyed under the copy. Both keys must be live and different.
    pub fn with_copied<E>(
        &self,
        source: Key,
        key: Key,
        f: impl FnOnce(&B::Host, &B::Host) -> Result<Option<NonZeroU64>, E>,
    ) -> Result<Result<Option<NonZeroU64>, E>, Refusal> {
        if source == key {
            return Err(STALE_KEY);
        }
        // One shard at a time (two shared locks held together could
        // deadlock behind two waiting writers).
        let from = Arc::clone(&self.read(source).live_entry(source)?.host);
        let to = Arc::clone(&self.read(key).live_entry(key)?.host);
        let produced = f(&from, &to);
        if let Ok(Some(fence)) = produced {
            count!(BOOK_CONTENT_READY);
            let fence = fence.get();
            // The held hosts keep both slots (and generations) alive.
            book_content(&mut self.write(key).entry_mut(key)?.state, Proof::upload(fence));
            let mut slab = self.write(source);
            let s = slab.entry_mut(source)?;
            s.copy_read = s.copy_read.and(Proof::upload(fence));
            if let State::Retiring { copy, .. } = &mut s.state {
                *copy = copy.and(Proof::upload(fence));
            }
            drop(slab);
        }
        drop((from, to));
        Ok(produced)
    }

    /// Submits content (`backend.upload`) and records its fence as pending;
    /// answers that fence (a consumer outside the book, e.g. a DirectStorage
    /// status, completes on it). Refuses `CpuOnly` plans (`cpu-only-upload`:
    /// the engine writes host RAM itself) and a `Retiring` entry.
    pub fn upload(&self, key: Key, bytes: &[u8], dst: Dst) -> Result<u64, Refusal> {
        timed!(BOOK_UPLOAD);
        let (host, plan) = {
            let slab = self.read(key);
            let e = slab.live_entry(key)?;
            if e.plan.purpose() == super::Purpose::CpuOnly {
                return Err(CPU_ONLY_UPLOAD);
            }
            (Arc::clone(&e.host), e.plan)
        };
        count!(BOOK_UPLOAD, bytes.len());
        let fence = self.backend.upload(&host, &plan, bytes, dst)?;
        #[cfg(test)]
        hook::after_upload();
        // `host` is still held here: `collect` refuses an entry whose host
        // has a second reference, so a release racing this upload cannot
        // destroy the object before its copy fence is booked below. The
        // reference is dropped only after the booking.
        let mut slab = self.write(key);
        let e = slab.entry_mut(key)?;
        book_content(&mut e.state, Proof::upload(fence));
        drop(slab);
        drop(host);
        Ok(fence)
    }

    /// Submits stored content (`backend.load`: DirectStorage, GPU
    /// decompression straight into the object) and records its proof as
    /// pending, as [`upload`](Self::upload) does with its own; answers it.
    /// Refuses `CpuOnly` plans (`cpu-only-upload`) and a
    /// `Retiring` entry; the entry is booked before the load is issued.
    pub fn load(&self, key: Key, load: &Load) -> Result<Proof, Refusal> {
        let (host, plan) = {
            let slab = self.read(key);
            let e = slab.live_entry(key)?;
            if e.plan.purpose() == super::Purpose::CpuOnly {
                return Err(CPU_ONLY_UPLOAD);
            }
            (Arc::clone(&e.host), e.plan)
        };
        count!(BOOK_LOAD, u64::from(load.raw_len));
        let proof = self.backend.load(&host, &plan, load)?;
        // As in `upload`: `host` is held until the proof is booked.
        let mut slab = self.write(key);
        let e = slab.entry_mut(key)?;
        book_content(&mut e.state, proof);
        drop(slab);
        drop(host);
        Ok(proof)
    }

    /// A producer outside `upload` (a GPU pass) wrote the content; `fence`, an
    /// upload value, proves it complete.
    pub fn content_ready(&self, key: Key, fence: u64) -> Result<(), Refusal> {
        count!(BOOK_CONTENT_READY);
        if fence == 0 {
            return Err(ZERO_FENCE);
        }
        let mut slab = self.write(key);
        let e = slab.live_entry_mut(key)?;
        e.state = match e.state {
            State::Allocated { pending } => State::Allocated { pending: pending.and(Proof::upload(fence)) },
            _ => State::Allocated { pending: Proof::upload(fence) },
        };
        Ok(())
    }

    /// Work on the copy clock touched the object without giving it content
    /// (a first-use initialisation): its release waits `fence` on the copy
    /// clock, its readiness does not change. `fence` 0 is `zero-fence`.
    pub fn copy_access(&self, key: Key, fence: u64) -> Result<(), Refusal> {
        if fence == 0 {
            return Err(ZERO_FENCE);
        }
        let mut slab = self.write(key);
        let e = slab.live_entry_mut(key)?;
        e.copy_read = e.copy_read.and(Proof::upload(fence));
        Ok(())
    }

    /// Whether the content is ready (promotes `Allocated` to `Ready` when the
    /// pending fence is completed). `false` while no content was submitted.
    pub fn ready(&self, key: Key) -> Result<bool, Refusal> {
        let completed = self.backend.completed();
        let mut slab = self.write(key);
        let e = slab.live_entry_mut(key)?;
        match e.state {
            State::Ready => Ok(true),
            State::Allocated { pending } if !pending.is_none() && completed.covers(&pending) => {
                e.state = State::Ready;
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    /// The engine released the resource. The GPU may use it until every
    /// engine queue completes its retirement value at release
    /// ([`Backend::queue_issued`], read here, before the lock: the queue's
    /// next submission, which covers a list recorded before the release and
    /// executed after it), and until its
    /// pending upload (if any) completes on the copy clock. `last_use` is a
    /// use the caller knows of on top of that (a bare `u64` is a direct-queue
    /// value; [`QueueUse::NONE`] or 0 adds nothing); the booked value is the
    /// per-queue maximum of both, so a caller can never lower it. Marks
    /// `Retiring { copy: pending, queue }`. The key is stale from now on.
    /// Releasing twice is `stale-key`. Views of the entry that are still live
    /// do not refuse the release: the memory goes after the last of them
    /// ([`super::views`]).
    pub fn release(&self, key: Key, last_use: impl Into<QueueUse>) -> Result<(), Refusal> {
        count!(BOOK_RELEASE);
        let mut queue = self.backend.queue_issued();
        for (booked, known) in queue.0.iter_mut().zip(last_use.into().0) {
            *booked = (*booked).max(known);
        }
        let mut slab = self.write(key);
        let e = match slab.live_entry_mut(key) {
            Ok(e) => e,
            Err(r) if r == RETIRING => return Err(STALE_KEY),
            Err(r) => return Err(r),
        };
        let pending = match e.state {
            State::Allocated { pending } => pending,
            _ => Proof::NONE,
        };
        e.state = State::Retiring { copy: pending.and(e.copy_read), queue };
        slab.retiring.push(local(key) as u32);
        self.shards[shard_of(key)].1.0.store(slab.retiring.len(), Relaxed);
        Ok(())
    }

    /// Released entries not collected yet (a snapshot, no lock).
    pub fn retiring(&self) -> usize {
        self.shards.iter().map(|shard| shard.1.0.load(Relaxed)).sum()
    }

    /// Destroys every retiring entry whose content clocks and queue clocks passed
    /// (outside the lock) and frees its slot; answers how many it freed. Call
    /// once per frame; no wait. Each shard is swept under its own exclusive
    /// lock, at most [`COLLECT_RUN`] entries per hold, the shards in turn, so
    /// a create or a lookup waits for one short run and never for a burst of
    /// releases. Retirements need no order across shards. A shard visits
    /// only the entries a clock may have released ([`super::retire`]), so an
    /// entry held back by a queue costs nothing until its clock moves. The
    /// destroyed hosts go to the backend in one batch, after every lock.
    pub fn collect(&self) -> usize {
        timed!(BOOK_COLLECT);
        // Read the clocks once; the queue clock is read before the lock so a
        // late value only delays a free, never allows an early one.
        let clocks @ (completed, queue_completed) =
            timed!(BOOK_COLLECT_CLOCKS, (self.backend.completed(), self.backend.queue_retired()));
        // Allocated here, never under a lock.
        let mut candidates = Vec::with_capacity(COLLECT_RUN);
        let mut dead = Vec::with_capacity(COLLECT_RUN);
        let mut hosts = Vec::new();
        // Empty but once in a run, if ever: no allocation.
        let mut overdue = Vec::new();
        let mut freed = 0;
        // Entries each shard may still judge: those it held when this
        // collect first locked it (`None` before). What is released
        // meanwhile waits for the next collect at the latest.
        let mut left: [Option<usize>; SHARDS] = [None; SHARDS];
        loop {
            let mut swept = false;
            for (shard, left) in left.iter_mut().enumerate() {
                let retiring = &self.shards[shard].1.0;
                if *left == Some(0) || (left.is_none() && retiring.load(Relaxed) == 0) {
                    *left = Some(0);
                    continue;
                }
                swept = true;
                {
                    let mut guard = self.write_shard(shard);
                    let _hold = SLAB.hold();
                    let slab = &mut *guard;
                    let judge = *left.get_or_insert_with(|| {
                        slab.retiring.begin();
                        slab.retiring.len()
                    });
                    let run = judge.min(COLLECT_RUN);
                    slab.retiring.candidates(&completed, &queue_completed, run, &mut candidates);
                    *left = Some(if candidates.len() < run { 0 } else { judge - run });
                    slab.free_done(&candidates, &completed, &queue_completed, &mut dead, &mut overdue);
                    retiring.store(slab.retiring.len(), Relaxed);
                }
                freed += dead.len();
                self.buried(&mut dead, clocks, &mut hosts);
            }
            if !swept {
                break;
            }
        }
        if !hosts.is_empty() {
            self.backend.destroy(hosts);
        }
        for key in overdue {
            self.report_held(key);
        }
        freed
    }

    /// Records each freed entry for the failure reports and takes its host
    /// out, with no lock held.
    fn buried(&self, dead: &mut Vec<(Key, Entry<B::Host>)>, clocks: (Proof, QueueUse), hosts: &mut Vec<B::Host>) {
        if dead.is_empty() {
            return;
        }
        let at_ms = enginehook_contract::progress::now_ms();
        for (key, entry) in dead.drain(..) {
            let Entry { plan, host, state, published, origin, created, view_of, .. } = entry;
            let released = match state {
                State::Retiring { copy, queue } => (copy.copy, queue),
                _ => (0, QueueUse::NONE),
            };
            self.freed.record(&super::freed::FreedEntry {
                key,
                plan: &plan,
                published,
                measure: self.backend.measure(&host, &plan),
                origin,
                created,
                released,
                destroyed: (clocks.0.copy, clocks.1.0[0]),
                at_ms,
            });
            // Sole owner: the strong count was 1 under the lock and only the
            // lock holder can clone it.
            if let Ok(h) = Arc::try_unwrap(host) {
                count!(BOOK_COLLECT_DESTROYED);
                hosts.push(h);
            }
            // Only now may a view's source be found sole and destroyed: its
            // host always follows the view's to the backend.
            drop(view_of);
        }
    }

    /// Live entries (all states), for tests and telemetry: each shard's
    /// count in turn, no snapshot across shards.
    pub fn len(&self) -> usize {
        (0..SHARDS).map(|shard| self.read_shard(shard).live).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// A test's injection point between the backend's upload and the copy
/// booking: the exact gap a concurrent release could hit.
#[cfg(test)]
pub(super) mod hook {
    use std::cell::RefCell;

    thread_local! {
        static AFTER_UPLOAD: RefCell<Option<Box<dyn FnOnce()>>> = RefCell::new(None);
    }

    /// Runs `f` once, right after the next upload on this thread returns from
    /// the backend.
    pub(in super::super) fn set_after_upload(f: impl FnOnce() + 'static) {
        AFTER_UPLOAD.with(|slot| *slot.borrow_mut() = Some(Box::new(f)));
    }

    pub(super) fn after_upload() {
        if let Some(f) = AFTER_UPLOAD.with(|slot| slot.borrow_mut().take()) {
            f();
        }
    }
}
