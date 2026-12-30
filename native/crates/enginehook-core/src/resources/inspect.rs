//! Read-only views of the book for a failure report: a summary by state and
//! purpose, and which booked entry an address belongs to.
//!
//! Nothing here runs on a success path. Every view takes the shards' shared
//! locks with `try_read`: a report raised while a shard is held exclusive (a
//! crash inside a book call, on this thread or another) answers [`Busy`]
//! instead of waiting.

use std::sync::{RwLockReadGuard, TryLockError};
use std::time::Duration;

use super::book::{Entry, SHARD_BITS, SHARDS, Slab};
use super::{Backend, Key, Plan, Proof, Published, Purpose, ResourceBook, State};

/// The slab lock was held when the report asked for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Busy;

/// One booked entry as a report sees it.
pub struct EntryView<'a, H> {
    pub key: Key,
    pub plan: &'a Plan,
    pub published: Published,
    pub state: State,
    pub host: &'a H,
    /// The seam call that asked for it, and its create's number (0 = a
    /// view: not numbered).
    pub origin: super::Origin,
    pub created: u64,
    /// References to the host besides the book's: its views, or a call that
    /// holds it right now.
    pub holders: u32,
}

/// What a backend says about one host object's memory.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Measure {
    /// Bytes the object holds (device and host memory together).
    pub bytes: u64,
    /// Bytes behind the published CPU pointer (0 = none).
    pub mapped_len: u64,
    /// Bytes behind the published GPU virtual address (0 = none).
    pub gpu_len: u64,
}

/// Count and bytes of one group.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    pub count: u64,
    pub bytes: u64,
}

impl Tally {
    fn add(&mut self, bytes: u64) {
        self.count += 1;
        self.bytes = self.bytes.saturating_add(bytes);
    }
}

/// The purposes in report order.
pub const PURPOSES: [Purpose; 5] = [
    Purpose::GpuOnly,
    Purpose::CpuOnly,
    Purpose::Upload { persistent_map: false },
    Purpose::Readback,
    Purpose::Upload { persistent_map: true },
];

fn purpose_index(purpose: Purpose) -> usize {
    PURPOSES.iter().position(|p| *p == purpose).unwrap_or(0)
}

/// Entries by state and by purpose (order of [`PURPOSES`]).
///
/// Readiness is effective, not only booked: an entry still `Allocated` whose
/// pending content the backend has proven (`completed` covers it) is ready
/// in fact; the book marks it `Ready` only when someone asks
/// ([`ResourceBook::ready`]). Those are counted in `ready` and, again, in
/// `landed`, without changing the book.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Summary {
    /// Allocated with no content submitted, or content still in flight.
    pub allocated: Tally,
    /// Ready, booked or in fact.
    pub ready: Tally,
    /// Of `ready`: still booked `Allocated`, content proven on its producers' (copy
    /// clock (never polled).
    pub landed: Tally,
    pub retiring: Tally,
    /// Of `retiring`: the host is still shared, i.e. a view of its memory was
    /// not destroyed yet ([`super::views`]).
    pub held: Tally,
    pub by_purpose: [Tally; 5],
    /// What the producers of content had proven when the summary judged
    /// readiness.
    pub completed: Proof,
}

/// The live entries one creator (a seam call) asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Creator {
    pub origin: super::Origin,
    pub tally: Tally,
}

/// How an address relates to a booked entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    /// Inside the published CPU mapping, at this offset.
    Mapped { offset: u64 },
    /// Inside the published GPU virtual range, at this offset.
    Gpu { offset: u64 },
    /// Exactly the published native object pointer.
    Object,
}

impl<H> Slab<H> {
    fn views(&self) -> impl Iterator<Item = EntryView<'_, H>> {
        self.views_in(0, self.slots.len())
    }

    /// The views of the slots `start..start + count` (clamped to the slab).
    fn views_in(&self, start: usize, count: usize) -> impl Iterator<Item = EntryView<'_, H>> {
        let end = start.saturating_add(count).min(self.slots.len());
        let start = start.min(end);
        self.slots[start..end].iter().enumerate().filter_map(move |(offset, slot)| {
            let index = start + offset;
            let entry = slot.entry.as_ref()?;
            let Entry { plan, host, state, published, origin, created, .. } = entry;
            Some(EntryView {
                key: self.key(index as u32, slot.generation),
                plan,
                published: *published,
                state: *state,
                host: &**host,
                origin: *origin,
                created: *created,
                holders: entry.holders(),
            })
        })
    }
}

pub(super) fn within(address: u64, base: u64, len: u64) -> Option<u64> {
    (base != 0 && address >= base && address - base < len).then(|| address - base)
}

impl<B: Backend> ResourceBook<B> {
    /// Shard `shard` shared, without waiting.
    fn try_shard(&self, shard: usize) -> Result<RwLockReadGuard<'_, Slab<B::Host>>, Busy> {
        match self.shards[shard].0.try_read() {
            Ok(slab) => Ok(slab),
            Err(TryLockError::Poisoned(p)) => Ok(p.into_inner()),
            Err(TryLockError::WouldBlock) => Err(Busy),
        }
    }

    /// Runs `f` over every booked entry (all states), shard by shard, with
    /// every shard held shared together (one snapshot), each taken with
    /// `try_read`. `f` must not call back into the book.
    pub fn try_for_each(&self, mut f: impl FnMut(EntryView<'_, B::Host>)) -> Result<(), Busy> {
        let mut held = Vec::with_capacity(SHARDS);
        for shard in 0..SHARDS {
            held.push(self.try_shard(shard)?);
        }
        held.iter().flat_map(|slab| slab.views()).for_each(&mut f);
        Ok(())
    }

    /// [`Self::try_for_each`] over at most `slots` slots from the cursor
    /// `start` (0 = the first; otherwise a value this call answered), one
    /// shard held at a time, so a long walk (a measuring build's periodic
    /// breakdown over the whole book) holds a lock for one bounded chunk at
    /// a time and never stalls the threads that book and release for the
    /// length of the walk. Answers the next chunk's cursor, or `None` once
    /// the walk reached the last shard's end. Chunks taken under separate
    /// locks are no snapshot: an entry booked or freed between two chunks
    /// may be seen once, twice or not at all, which a breakdown accepts and
    /// a failure report must not (it uses [`Self::try_for_each`]).
    pub fn try_for_each_chunk(
        &self,
        start: usize,
        slots: usize,
        mut f: impl FnMut(EntryView<'_, B::Host>),
    ) -> Result<Option<usize>, Busy> {
        // The cursor: the shard in the high bits, the slot inside it below.
        const LOCAL_BITS: u32 = u32::BITS - SHARD_BITS;
        let (mut shard, mut at) = (start >> LOCAL_BITS, start & ((1 << LOCAL_BITS) - 1));
        let mut left = slots;
        while shard < SHARDS && left > 0 {
            let slab = self.try_shard(shard)?;
            let end = at.saturating_add(left).min(slab.slots.len()).max(at);
            slab.views_in(at, end - at).for_each(&mut f);
            left -= end - at;
            if end < slab.slots.len() {
                return Ok(Some(shard << LOCAL_BITS | end));
            }
            shard += 1;
            at = 0;
        }
        Ok((shard < SHARDS).then_some(shard << LOCAL_BITS | at))
    }

    /// [`Self::try_for_each_chunk`] to the end for a report that must never
    /// hold a shard for long: under the lock `copy` only takes what it needs
    /// from each entry, at most `slots` slots at a time, and `consume` gets
    /// those copies with no lock held (it may group, format or call the book).
    /// A busy shard is asked again after `pause`, at most `tries` times in a
    /// row, then the walk answers [`Busy`] (what was consumed is a partial
    /// view). No snapshot, as for the chunked walk. It sleeps: never on the
    /// frame path.
    pub fn try_for_each_batched<T>(
        &self,
        slots: usize,
        tries: u32,
        pause: Duration,
        mut copy: impl FnMut(EntryView<'_, B::Host>) -> T,
        mut consume: impl FnMut(T),
    ) -> Result<(), Busy> {
        // Sized before the first lock: no allocation while a shard is held.
        let mut batch = Vec::with_capacity(slots);
        let (mut next, mut busy) = (Some(0), 0);
        while let Some(start) = next {
            match self.try_for_each_chunk(start, slots, |view| batch.push(copy(view))) {
                Ok(after) => {
                    next = after;
                    busy = 0;
                }
                Err(Busy) if busy < tries => {
                    busy += 1;
                    std::thread::sleep(pause);
                }
                Err(Busy) => return Err(Busy),
            }
            batch.drain(..).for_each(&mut consume);
        }
        Ok(())
    }

    /// Entries by state and purpose; `measure` sizes each host object.
    /// Reads what the backend last observed proven once, before the lock
    /// (see [`Summary`]; [`Backend::completed_seen`]: a report never submits
    /// or waits).
    pub fn try_summary(&self, measure: impl Fn(&Plan, &B::Host) -> Measure) -> Result<Summary, Busy> {
        let completed = self.backend.completed_seen();
        let mut summary = Summary { completed, ..Summary::default() };
        self.try_for_each(|view| {
            let bytes = measure(view.plan, view.host).bytes;
            match view.state {
                State::Allocated { pending } if !pending.is_none() && completed.covers(&pending) => {
                    summary.ready.add(bytes);
                    summary.landed.add(bytes);
                }
                State::Allocated { .. } => summary.allocated.add(bytes),
                State::Ready => summary.ready.add(bytes),
                State::Retiring { .. } => {
                    summary.retiring.add(bytes);
                    if view.holders != 0 {
                        summary.held.add(bytes);
                    }
                }
            }
            summary.by_purpose[purpose_index(view.plan.purpose())].add(bytes);
        })?;
        Ok(summary)
    }

    /// One pass over the book: calls `found(i, hit, view)` for each entry
    /// `addresses[i]` falls in (CPU mapping, GPU range, or the object
    /// pointer itself).
    pub fn try_lookup(
        &self,
        addresses: &[u64],
        measure: impl Fn(&Plan, &B::Host) -> Measure,
        mut found: impl FnMut(usize, Hit, &EntryView<'_, B::Host>),
    ) -> Result<(), Busy> {
        self.try_for_each(|view| {
            let m = measure(view.plan, view.host);
            let p = view.published;
            for (i, &address) in addresses.iter().enumerate() {
                if p.resource != 0 && address == p.resource as u64 {
                    found(i, Hit::Object, &view);
                } else if let Some(offset) = within(address, p.mapped as u64, m.mapped_len) {
                    found(i, Hit::Mapped { offset }, &view);
                } else if let Some(offset) = within(address, p.gpu_va, m.gpu_len) {
                    found(i, Hit::Gpu { offset }, &view);
                }
            }
        })
    }

    /// The live (not retiring) entries grouped by their creator
    /// ([`super::Origin`]), the `most` largest by bytes, largest first. Built
    /// at report time from the booked origins: the create path stores the
    /// origin and nothing else.
    pub fn try_creators(
        &self,
        measure: impl Fn(&Plan, &B::Host) -> Measure,
        most: usize,
    ) -> Result<Vec<Creator>, Busy> {
        let mut by: std::collections::HashMap<super::Origin, Creator> = std::collections::HashMap::new();
        self.try_for_each(|view| {
            if matches!(view.state, State::Retiring { .. }) {
                return;
            }
            let bytes = measure(view.plan, view.host).bytes;
            let creator = by.entry(view.origin).or_insert(Creator { origin: view.origin, tally: Tally::default() });
            creator.tally.add(bytes);
        })?;
        let mut creators: Vec<Creator> = by.into_values().collect();
        creators.sort_by(|a, b| b.tally.bytes.cmp(&a.tally.bytes).then(b.tally.count.cmp(&a.tally.count)));
        creators.truncate(most);
        Ok(creators)
    }

    /// The last creates the book recorded (module `recent`).
    pub fn recent(&self) -> &super::RecentCreates {
        &self.recent
    }

    /// The last destroys the book performed (module `freed`): what an
    /// address belonged to before its entry was freed.
    pub fn freed(&self) -> &super::RecentFrees {
        &self.freed
    }
}
