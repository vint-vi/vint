//! The book's GPU address index: which booked entry a GPU virtual address
//! falls in, in O(log n).
//!
//! Part of the slab, not a second table: each shard indexes its own entries.
//! An entry's GPU range (its published `gpu_va` and the backend's `gpu_len`,
//! measured once at create, outside the lock) is added when the entry is
//! booked and removed when `collect` frees its slot, under the shard's lock.
//! A lookup asks every shard in turn under its shared lock. A `Retiring` entry stays indexed until it
//! is destroyed, exactly as it stays in the slab; callers that want only
//! live entries filter on [`EntryView::state`] (a released chunk held by a
//! view answers as `Retiring`, and its addresses are given to no other entry
//! until it is destroyed). Nothing is created on lookup.
//!
//! Ranges are kept disjoint in a `BTreeMap` keyed by base address, so the
//! one candidate for an address is the nearest base at or below it. A range
//! that overlaps one already indexed (two booked objects on the same GPU
//! addresses: aliasing placement) is kept apart in a list scanned on every
//! lookup, so the answer stays exact; it is expected to stay empty. Overlap
//! is detected within a shard: two aliasing objects booked in different
//! shards each sit in their own shard's disjoint map, and both still answer.
//!
//! Users: the BVH hold reads a top-level build's instance descriptors
//! (`bvh_memory`), and the RT static index decode needs the same
//! GPU address -> resource answer.

use std::collections::BTreeMap;

use enginehook_telemetry::timed;

use super::book::{Entry, SHARDS, Slab};
use super::inspect::{EntryView, within};
use super::{Backend, ResourceBook};

/// Where an entry's GPU range is kept.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Place {
    /// No GPU range (address 0 or length 0): not indexed.
    #[default]
    None,
    Disjoint,
    Overlapping,
}

/// One entry's GPU range, booked with it.
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Range {
    pub(super) base: u64,
    pub(super) len: u64,
    pub(super) place: Place,
}

#[derive(Default)]
pub(super) struct Index {
    /// Disjoint ranges: base -> (slot index in the shard, length).
    disjoint: BTreeMap<u64, (u32, u64)>,
    /// Ranges that overlapped an indexed one when booked.
    overlapping: Vec<(u64, u64, u32)>,
}

impl Index {
    /// Indexes slot `index`'s range; answers where it was kept.
    pub(super) fn insert(&mut self, base: u64, len: u64, index: u32) -> Place {
        if base == 0 || len == 0 {
            return Place::None;
        }
        let end = base.saturating_add(len);
        // Disjoint ranges are ordered by end as by base: the nearest base
        // below `end` is the only one that can reach into `[base, end)`.
        let clashes = self.disjoint.range(..end).next_back().is_some_and(|(&b, &(_, l))| b.saturating_add(l) > base);
        if clashes {
            self.overlapping.push((base, len, index));
            Place::Overlapping
        } else {
            self.disjoint.insert(base, (index, len));
            Place::Disjoint
        }
    }

    pub(super) fn remove(&mut self, range: &Range, index: u32) {
        match range.place {
            Place::None => {}
            Place::Disjoint => {
                self.disjoint.remove(&range.base);
            }
            Place::Overlapping => {
                if let Some(i) = self.overlapping.iter().position(|&(b, _, s)| b == range.base && s == index) {
                    self.overlapping.swap_remove(i);
                }
            }
        }
    }

    /// Calls `f(slot, offset)` for every indexed range `address` falls in.
    fn hits(&self, address: u64, mut f: impl FnMut(u32, u64)) {
        if let Some((&base, &(slot, len))) = self.disjoint.range(..=address).next_back()
            && let Some(offset) = within(address, base, len)
        {
            f(slot, offset);
        }
        for &(base, len, slot) in &self.overlapping {
            if let Some(offset) = within(address, base, len) {
                f(slot, offset);
            }
        }
    }

    /// Ranges kept in the overlap list (tests and reports).
    pub(super) fn overlapping(&self) -> usize {
        self.overlapping.len()
    }
}

impl<H> Slab<H> {
    fn view(&self, index: u32) -> Option<EntryView<'_, H>> {
        let slot = self.slots.get(index as usize)?;
        let entry = slot.entry.as_ref()?;
        let Entry { plan, host, state, published, origin, created, .. } = entry;
        Some(EntryView {
            key: self.key(index, slot.generation),
            plan,
            published: *published,
            state: *state,
            host: &**host,
            origin: *origin,
            created: *created,
            holders: entry.holders(),
        })
    }
}

impl<B: Backend> ResourceBook<B> {
    /// Calls `found(offset, view)` for every booked entry (any state,
    /// `Retiring` included until destroyed) whose published GPU range holds
    /// `address`, at `offset` from its base. Takes each shard's shared lock
    /// in turn (blocking only behind a writer of that shard): O(shards ×
    /// log n), `found` must be short and must not call back into the book.
    pub fn gpu_hits(&self, address: u64, mut found: impl FnMut(u64, &EntryView<'_, B::Host>)) {
        timed!(super::book::BOOK_GVA_LOOKUPS);
        for shard in 0..SHARDS {
            let slab = self.read_shard(shard);
            slab.gpu.hits(address, |slot, offset| {
                if let Some(view) = slab.view(slot) {
                    found(offset, &view);
                }
            });
        }
    }

    /// GPU ranges kept apart because they overlap another range booked in
    /// the same shard.
    pub fn gpu_overlapping(&self) -> usize {
        (0..SHARDS).map(|shard| self.read_shard(shard).gpu.overlapping()).sum()
    }
}
