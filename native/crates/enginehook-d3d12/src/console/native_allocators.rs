//! The native command allocators behind the title's.
//!
//! The title makes one allocator per arena block and type (450) and resets it
//! only when the ring of blocks comes round, about three frames of lists
//! later. A PC driver takes memory for every one and does not give it back.
//! Here the lists, not the title's allocators, own the use of native ones, as
//! in a PC title:
//!
//! - a list **leases** a native allocator at its `ResetX` and leaves it at
//!   its `Close`: at most one open list on each;
//! - lists recorded one after another share one, up to [`LISTS`] lists or
//!   [`WORK`] draws, so a driver that keeps an allocator at its largest use
//!   keeps little on each;
//! - each list's submission tells the queue and its value; the allocator is
//!   reset at a lease once the queues completed every list on it. A closed
//!   list that was never submitted holds it until the list is recorded again
//!   or dropped.
//!
//! - past [`USUAL`] native allocators, lists go on filling those in flight
//!   instead of making more. What the driver holds is therefore bounded by
//!   the lists open at once, however long the play and however far the card
//!   falls behind.
//!
//! No lock and no allocation per list: a bit per allocator that can be
//! leased, a bit per full one; the queues' progress is read only when no
//! allocator with room is left. [`Shares`] is the bookkeeping, without a
//! device.

use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use enginehook_contract::refusal::Refusal;
use enginehook_core::resources::QUEUE_CLOCKS;
use enginehook_telemetry::doing::{Doing, during};
use enginehook_telemetry::{count, counters};
use windows::Win32::Graphics::Direct3D12::{ID3D12CommandAllocator, ID3D12Device};
use windows::core::Interface;

use super::queue::{EngineClocks, EngineTimeline};
use crate::command::{Allocator, AllocatorRef};
use crate::error::Result;
use crate::queue::{Compute, Direct};
use crate::machine::memory::shared_ledger::{self, Item};

counters! {
    // Lists opened on a native allocator (units: of them, on one with lists
    // the card may not have finished).
    pub TITLE_LEASES = "console/allocator-leases";
    // Native allocators reset.
    pub TITLE_RESETS = "console/allocator-resets";
}

const WORDS: usize = 4;
/// Native allocators of one type made for lists in flight; past it only a list
/// opened while all are open makes one.
pub(super) const USUAL: u32 = 64;
/// Native allocators of one type: more than the title makes of its own.
pub(super) const MOST: usize = WORDS * 64;
/// Lists on one native allocator between two resets.
pub(super) const LISTS: u32 = 8;
/// Draws, dispatches and copies after which it takes no further list.
pub(super) const WORK: u32 = 1024;
/// More than [`MOST`] would be open at once.
pub const BOUND: Refusal = Refusal::new("title-allocators-bound");

/// What the lessee has to do before it records.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Lease {
    Make,
    Reset,
    Share,
}

#[derive(Default)]
struct Slot {
    /// Lists since the last reset; the lessee's.
    lists: AtomicU32,
    work: AtomicU32,
    /// A list that runs every frame is on it: never reset.
    kept: AtomicBool,
    /// Recordings leased and not submitted (or given up) yet.
    unsubmitted: AtomicU32,
    /// Per engine queue, the newest value its lists were submitted at.
    last: [AtomicU64; QUEUE_CLOCKS],
}

/// One bit per slot.
#[derive(Default)]
struct Bits([AtomicU64; WORDS]);

impl Bits {
    /// Takes the bit of `index`; one caller gets it.
    fn take(&self, index: usize) -> bool {
        let bit = 1 << (index % 64);
        self.0[index / 64].fetch_and(!bit, Ordering::Acquire) & bit != 0
    }

    fn put(&self, index: usize) {
        self.0[index / 64].fetch_or(1 << (index % 64), Ordering::Release);
    }

    /// Takes the lowest slot that is `right`: the fewest stay in use.
    fn take_lowest(&self, right: impl Fn(usize) -> bool) -> Option<usize> {
        for (word, bits) in self.0.iter().enumerate() {
            let mut left = bits.load(Ordering::Acquire);
            while left != 0 {
                let index = word * 64 + left.trailing_zeros() as usize;
                left &= left - 1;
                if right(index) && self.take(index) {
                    // Ours now. Before that it may have been leased and
                    // filled again behind the first look.
                    if right(index) {
                        return Some(index);
                    }
                    self.put(index);
                }
            }
        }
        None
    }
}

pub(super) struct Shares {
    /// Slots with room for lists, on lease to nobody.
    open: Bits,
    /// Slots that take no more lists until their reset.
    full: Bits,
    slots: Box<[Slot]>,
    made: AtomicU32,
    /// Per queue, a value known to be completed.
    completed: [AtomicU64; QUEUE_CLOCKS],
}

impl Default for Shares {
    fn default() -> Self {
        Self { open: Bits::default(), full: Bits::default(), slots: (0..MOST).map(|_| Slot::default()).collect(), made: AtomicU32::new(0), completed: Default::default() }
    }
}

impl Shares {
    /// Whether the queues are known to have finished every list on the slot.
    /// Stays true for who took the slot.
    fn finished(&self, index: usize) -> bool {
        let slot = &self.slots[index];
        // A submission writes its value before it leaves the count.
        slot.unsubmitted.load(Ordering::Acquire) == 0
            && slot.last.iter().zip(&self.completed).all(|(last, done)| last.load(Ordering::Relaxed) <= done.load(Ordering::Relaxed))
    }

    /// A free slot: one with room, or a full one the queues finished.
    fn free(&self) -> Option<(usize, Lease)> {
        if let Some(index) = self.open.take_lowest(|_| true) {
            return Some((index, if self.finished(index) { Lease::Reset } else { Lease::Share }));
        }
        self.full.take_lowest(|index| self.finished(index)).map(|index| (index, Lease::Reset))
    }

    /// A slot for one recording, for this caller alone until [`Self::closed`].
    /// `passed`: per queue, a value it completed for good, read when no slot
    /// known to be free is left.
    pub fn lease(&self, passed: impl FnOnce() -> [u64; QUEUE_CLOCKS]) -> std::result::Result<(usize, Lease), Refusal> {
        let found = self.free().or_else(|| {
            for (known, now) in self.completed.iter().zip(passed()) {
                known.fetch_max(now, Ordering::Relaxed);
            }
            self.free()
        });
        // Enough are made: one in flight takes more.
        let found = found.or_else(|| {
            let enough = self.made.load(Ordering::Relaxed) >= USUAL;
            enough.then(|| self.take_least_full()).flatten().map(|index| (index, Lease::Share))
        });
        let (index, lease) = if let Some(found) = found {
            found
        } else {
            let index = self.made.fetch_add(1, Ordering::Relaxed) as usize;
            if index >= MOST {
                return Err(BOUND);
            }
            (index, Lease::Make)
        };
        let slot = &self.slots[index];
        if lease == Lease::Reset {
            slot.lists.store(0, Ordering::Relaxed);
            slot.work.store(0, Ordering::Relaxed);
        }
        slot.unsubmitted.fetch_add(1, Ordering::Relaxed);
        Ok((index, lease))
    }

    /// Takes the full slot with the fewest lists.
    fn take_least_full(&self) -> Option<usize> {
        loop {
            let full = |index: &usize| self.full.0[index / 64].load(Ordering::Acquire) >> (index % 64) & 1 != 0;
            let least = (0..MOST).filter(full).min_by_key(|&index| self.slots[index].lists.load(Ordering::Relaxed))?;
            if self.full.take(least) {
                return Some(least);
            }
        }
    }

    /// The slot's lists are never reset under: one of them runs every frame.
    /// Called by the lessee.
    pub fn keep(&self, index: usize) {
        self.slots[index].kept.store(true, Ordering::Relaxed);
    }

    /// The lessee closed the `lists` native lists of its recording, with
    /// `work` draws, dispatches and copies.
    pub fn closed(&self, index: usize, lists: u32, work: u32) {
        let slot = &self.slots[index];
        let lists = slot.lists.load(Ordering::Relaxed).saturating_add(lists);
        let work = slot.work.load(Ordering::Relaxed).saturating_add(work);
        slot.lists.store(lists, Ordering::Relaxed);
        slot.work.store(work, Ordering::Relaxed);
        if lists < LISTS && work < WORK {
            self.open.put(index);
        } else if !slot.kept.load(Ordering::Relaxed) {
            self.full.put(index);
        }
    }

    /// A closed recording was submitted on queue `clock` at `value`.
    pub fn submitted(&self, index: usize, clock: usize, value: u64) {
        self.slots[index].last[clock].fetch_max(value, Ordering::Relaxed);
        self.given_up(index);
    }

    /// A recording will never be submitted: its list was reset or dropped.
    pub fn given_up(&self, index: usize) {
        self.slots[index].unsubmitted.fetch_sub(1, Ordering::Release);
    }
}

/// The native allocators of one list type.
pub struct NativeAllocators {
    device: ID3D12Device,
    clocks: Arc<EngineClocks>,
    item: Item,
    shares: Shares,
    made: Box<[OnceLock<ID3D12CommandAllocator>]>,
}

impl NativeAllocators {
    /// For the title's `list_type`: `0` direct, `2` compute.
    pub(super) fn new(device: &ID3D12Device, clocks: &Arc<EngineClocks>, list_type: u32) -> Option<Self> {
        let item = match list_type {
            0 => Item::TitleDirect,
            2 => Item::TitleCompute,
            _ => return None,
        };
        let made = (0..MOST).map(|_| OnceLock::new()).collect();
        Some(Self { device: device.clone(), clocks: Arc::clone(clocks), item, shares: Shares::default(), made })
    }

    fn create(&self) -> Result<ID3D12CommandAllocator> {
        let native = shared_ledger::measured(self.item, || match self.item {
            Item::TitleCompute => Allocator::<Compute>::create(&self.device).map(|a| a.raw().clone()),
            _ => Allocator::<Direct>::create(&self.device).map(|a| a.raw().clone()),
        })?;
        shared_ledger::object(self.item, &native, 0);
        Ok(native)
    }

    /// Leases an allocator ready for one more recording. The error names a
    /// stop.
    pub(super) fn lease(&self) -> std::result::Result<(usize, AllocatorRef), &'static str> {
        let (index, lease) = self.shares.lease(|| self.clocks.passed()).map_err(|why| why.name())?;
        count!(TITLE_LEASES, u64::from(lease == Lease::Share));
        if lease == Lease::Make {
            let native = self.create().map_err(|error| {
                tracing::error!(%error, "a native command allocator could not be made");
                "allocator-create"
            })?;
            let _ = self.made[index].set(native);
        }
        let native = self.made[index].get().ok_or("allocator-create")?;
        if lease == Lease::Reset {
            count!(TITLE_RESETS);
            // SAFETY: a live allocator with no open list, and the queues
            // completed every list recorded on it.
            shared_ledger::sampled(Item::Resets, 256, || during(Doing::CommandTitle, || unsafe { native.Reset() })).map_err(|e| {
                tracing::error!(hr = %enginehook_contract::refusal::hresult(e.code().0), "the native command allocator's reset failed");
                "allocator-reset"
            })?;
        }
        // SAFETY: made once and kept as long as `self`, which every list
        // that leased from it keeps alive.
        Ok((index, unsafe { AllocatorRef::from_raw(native.as_raw()) }))
    }

    /// The order of the engine queues the lists recorded on them go to.
    pub(super) fn engine(&self) -> &EngineTimeline {
        self.clocks.engine()
    }

    pub(super) fn shares(&self) -> &Shares {
        &self.shares
    }
}

#[cfg(test)]
#[path = "native_allocators_tests.rs"]
mod tests;
