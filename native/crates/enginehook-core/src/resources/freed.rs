//! The last [`RECENT_FREES`] destroys the book performed, for a failure
//! report: which booked resource an address belonged to *before* it was
//! freed (a GPU fault on a freed VA, a CPU pointer into a freed mapping).
//!
//! Recording is `collect`'s only extra work per destroyed entry: one
//! `fetch_add` and twenty-four relaxed stores into a fixed slot, and one clock
//! read per swept batch. No allocation, no lock, no stack walk (the creator is the origin and number the create
//! already booked). Read only when the process is already failing; like
//! [`super::RecentCreates`] a slot written while it is read is skipped.

use std::sync::atomic::{AtomicU64, Ordering, fence};

use enginehook_contract::plan::Published;

use super::inspect::{Hit, Measure};
use super::recent::{PlanSummary, pack_purpose, unpack_purpose};
use super::{Key, Origin, QUEUE_CLOCKS, QueueUse};

/// How many destroys the record keeps: about ten seconds at the live rate of
/// up to 3k destroys per second (6.3 MB; a faulting buffer was once freed 190
/// frames before the GPU read it); in a diagnostics build a whole run (ten
/// minutes, about 200 MB), because a stale address can be read long after its
/// memory went.
pub const RECENT_FREES: usize = if cfg!(feature = "diagnostics") { 1 << 20 } else { 1 << 15 };

/// One destroyed entry, newest first in [`RecentFrees::read`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Freed {
    /// The destroy's number since the book was made (1 = first).
    pub number: u64,
    pub key: Key,
    pub plan: PlanSummary,
    /// What its create handed back (object, GPU VA, CPU mapping).
    pub published: Published,
    /// Bytes behind `published.gpu_va` / `published.mapped` (0 = none).
    pub gpu_len: u64,
    pub mapped_len: u64,
    /// Bytes it held, a texture's too (0 = a view: its source's).
    pub bytes: u64,
    /// The seam call that asked for it, and its create's number (0 = a
    /// view: not numbered).
    pub origin: Origin,
    pub created: u64,
    /// At release: the pending copy value and the direct queue's
    /// retirement value.
    pub released_copy: u64,
    pub released_direct: u64,
    /// The compute queues' retirement values at release.
    pub released_compute: [u64; QUEUE_CLOCKS - 1],
    /// At destroy: the copy clock and the direct queue's completed values
    /// `collect` judged it by.
    pub destroyed_copy: u64,
    pub destroyed_direct: u64,
    /// The presented frames before the destroy ([`RecentFrees::frame`]), and
    /// its time (`progress::now_ms`).
    pub frame: u64,
    pub at_ms: u64,
}

impl Freed {
    /// How `address` relates to this freed entry, like a live lookup.
    pub fn hit(&self, address: u64) -> Option<Hit> {
        let p = self.published;
        if p.resource != 0 && address == p.resource as u64 {
            return Some(Hit::Object);
        }
        if let Some(offset) = super::inspect::within(address, p.mapped as u64, self.mapped_len) {
            return Some(Hit::Mapped { offset });
        }
        super::inspect::within(address, p.gpu_va, self.gpu_len).map(|offset| Hit::Gpu { offset })
    }
}

#[derive(Default)]
struct Slot {
    /// `2n + 1` while destroy `n` is written, `2n + 2` once complete.
    stamp: AtomicU64,
    key: AtomicU64,
    kind_purpose: AtomicU64,
    size: AtomicU64,
    shape: AtomicU64,
    resource: AtomicU64,
    gpu_va: AtomicU64,
    gpu_len: AtomicU64,
    mapped: AtomicU64,
    mapped_len: AtomicU64,
    bytes: AtomicU64,
    origin: [AtomicU64; 2],
    created: AtomicU64,
    released_copy: AtomicU64,
    released: [AtomicU64; QUEUE_CLOCKS],
    destroyed: [AtomicU64; 2],
    frame: AtomicU64,
    at_ms: AtomicU64,
}

/// What [`RecentFrees::record`] stores for one destroyed entry.
pub(super) struct FreedEntry<'a> {
    pub key: Key,
    pub plan: &'a enginehook_contract::plan::Plan,
    pub published: Published,
    pub measure: Measure,
    pub origin: Origin,
    pub created: u64,
    /// The copy value and the queues' values at release.
    pub released: (u64, QueueUse),
    /// `(copy, direct queue)` at destroy, and its time.
    pub destroyed: (u64, u64),
    pub at_ms: u64,
}

/// The fixed record behind the book (one per book).
pub struct RecentFrees {
    next: AtomicU64,
    /// Presented frames so far ([`RecentFrees::frame_presented`]).
    frame: AtomicU64,
    slots: Box<[Slot]>,
}

impl Default for RecentFrees {
    fn default() -> Self {
        Self { next: AtomicU64::new(0), frame: AtomicU64::new(0), slots: (0..RECENT_FREES).map(|_| Slot::default()).collect() }
    }
}

impl RecentFrees {
    /// Records one destroy. Lock-free and allocation-free.
    #[inline]
    pub(super) fn record(&self, e: &FreedEntry<'_>) {
        let n = self.next.fetch_add(1, Ordering::Relaxed);
        let slot = &self.slots[(n % RECENT_FREES as u64) as usize];
        let summary = PlanSummary::of(e.plan);
        slot.stamp.store(2 * n + 1, Ordering::Relaxed);
        fence(Ordering::Release);
        let r = Ordering::Relaxed;
        slot.key.store(u64::from(e.key.index) | u64::from(e.key.generation) << 32, r);
        slot.kind_purpose.store(pack_purpose(summary.kind, summary.purpose), r);
        slot.size.store(summary.size, r);
        slot.shape.store(summary.shape, r);
        slot.resource.store(e.published.resource as u64, r);
        slot.gpu_va.store(e.published.gpu_va, r);
        slot.gpu_len.store(e.measure.gpu_len, r);
        slot.mapped.store(e.published.mapped as u64, r);
        slot.mapped_len.store(e.measure.mapped_len, r);
        slot.bytes.store(e.measure.bytes, r);
        let [at, tag] = e.origin.pack();
        slot.origin[0].store(at, r);
        slot.origin[1].store(tag, r);
        slot.created.store(e.created, r);
        slot.released_copy.store(e.released.0, r);
        for (word, value) in slot.released.iter().zip(e.released.1.0) {
            word.store(value, r);
        }
        slot.destroyed[0].store(e.destroyed.0, r);
        slot.destroyed[1].store(e.destroyed.1, r);
        slot.frame.store(self.frame(), r);
        slot.at_ms.store(e.at_ms, r);
        slot.stamp.store(2 * n + 2, Ordering::Release);
    }

    /// One more frame was presented: the frame boundary's call.
    pub fn frame_presented(&self) {
        self.frame.fetch_add(1, Ordering::Relaxed);
    }

    /// Presented frames so far.
    pub fn frame(&self) -> u64 {
        self.frame.load(Ordering::Relaxed)
    }

    /// Destroys recorded so far.
    pub fn total(&self) -> u64 {
        self.next.load(Ordering::Relaxed)
    }

    /// Calls `f` for each complete record, newest first; a slot being
    /// written is skipped and counted. Answers the skipped count.
    pub fn read(&self, mut f: impl FnMut(&Freed)) -> usize {
        let next = self.next.load(Ordering::Acquire);
        let r = Ordering::Relaxed;
        let mut busy = 0;
        for back in 1..=(RECENT_FREES as u64).min(next) {
            let n = next - back;
            let slot = &self.slots[(n % RECENT_FREES as u64) as usize];
            let before = slot.stamp.load(Ordering::Acquire);
            let key = slot.key.load(r);
            let (kind, purpose) = unpack_purpose(slot.kind_purpose.load(r));
            let plan = PlanSummary { kind, purpose, size: slot.size.load(r), shape: slot.shape.load(r) };
            let published = Published {
                resource: slot.resource.load(r) as usize,
                gpu_va: slot.gpu_va.load(r),
                mapped: slot.mapped.load(r) as usize,
            };
            let (gpu_len, mapped_len) = (slot.gpu_len.load(r), slot.mapped_len.load(r));
            let origin = slot.origin.each_ref().map(|word| word.load(r));
            let created = slot.created.load(r);
            let bytes = slot.bytes.load(r);
            let released_copy = slot.released_copy.load(r);
            let [released_direct, released_compute @ ..] = slot.released.each_ref().map(|word| word.load(r));
            let [destroyed_copy, destroyed_direct] = slot.destroyed.each_ref().map(|word| word.load(r));
            let (frame, at_ms) = (slot.frame.load(r), slot.at_ms.load(r));
            fence(Ordering::Acquire);
            let after = slot.stamp.load(r);
            let whole = before == 2 * n + 2 && after == before;
            let Some(origin) = whole.then(|| Origin::unpack(origin)).flatten() else {
                busy += 1;
                continue;
            };
            let freed = Freed {
                number: n + 1,
                key: Key { index: key as u32, generation: (key >> 32) as u32 },
                plan,
                published,
                gpu_len,
                mapped_len,
                bytes,
                origin,
                created,
                released_copy,
                released_direct,
                released_compute,
                destroyed_copy,
                destroyed_direct,
                frame,
                at_ms,
            };
            f(&freed);
        }
        busy
    }
}
