//! The book's address index: which live block holds a pointer, answered
//! without the book's lock (the title heap free of an unowned pointer asks
//! ~1,100 times a frame, ~3,250 at peaks).
//!
//! Every block is its own `VirtualAlloc` ([`super::memory`]): its base is the
//! start of a reservation, aligned to the 64 KiB allocation granularity, and
//! the reservation covers whole 64 KiB granules. So a granule belongs to at
//! most one block, and the granules of a block are those of its committed
//! pages. The index is a two-level table by granule (`address >> 16`): a top
//! array of 2^15 leaves of 2^16 entries covers the 47-bit user space. A leaf
//! is made the first time a block lands in its 4 GiB and never freed.
//!
//! One entry is one `AtomicU64`: the block's base granule, its page end (in
//! pages from the base) and its class. A reader does two dependent loads and
//! one compare, and never sees a torn entry. Writers are serialised by the
//! book's lock: an entry is written at booking, rewritten when a tail
//! shortens the block, and cleared at give-back before the memory goes back
//! to the cache or the OS. A reader that loaded an entry just before its
//! block was given back gets the answer that was true at its load, the same
//! as a reader that took the lock just before the give-back: the free of a
//! pointer in a chunk is a no-op and dereferences nothing, so there is no
//! later use the retirement could invalidate (no generation needed).

use std::sync::atomic::{AtomicPtr, AtomicU64, Ordering};

use enginehook_contract::refusal::Refusal;

use super::Class;

const GRANULE_SHIFT: u32 = 16;
const LEAF_BITS: u32 = 16;
const TOP_BITS: u32 = 15;
const LEAF: usize = 1 << LEAF_BITS;
const TOP: usize = 1 << TOP_BITS;
/// The first address past the indexed (47-bit user) space.
const LIMIT: usize = 1 << (GRANULE_SHIFT + LEAF_BITS + TOP_BITS);
const PAGE_SHIFT: u32 = 12;
const CLASS_BIT: u64 = 1 << 31;
/// A slab block (its small chunks' class is not the block's: the slab is one
/// instance, `[slab+0x30]`); the page count keeps the other 31 high bits.
const SLAB_BIT: u64 = 1 << 63;

/// A block the index cannot hold: a base not at a 64 KiB granule, an
/// address past the user space, or a block of more than 2^32 pages.
pub(super) const OUT_OF_INDEX: Refusal = Refusal::new("streamed-chunks-out-of-index");

type Leaf = [AtomicU64; LEAF];

/// The granule table. One instance backs the book; tests and the bench make
/// their own.
pub(super) struct Index {
    top: [AtomicPtr<Leaf>; TOP],
}

/// `(base, page end, class)` of the block that holds an address.
pub(super) type Held = (usize, usize, Class);

fn encode(base: usize, end: usize, class: Class, slab: bool) -> Result<u64, Refusal> {
    if base % (1 << GRANULE_SHIFT) != 0 || end <= base || end > LIMIT {
        return Err(OUT_OF_INDEX);
    }
    let pages = u32::try_from((end - base) >> PAGE_SHIFT).map_err(|_| OUT_OF_INDEX)?;
    if pages == 0 || u64::from(pages) << 32 & SLAB_BIT != 0 {
        return Err(OUT_OF_INDEX);
    }
    let class = if class == Class::Staging { CLASS_BIT } else { 0 };
    let slab = if slab { SLAB_BIT } else { 0 };
    Ok(slab | ((pages as u64) << 32) | class | (base >> GRANULE_SHIFT) as u64)
}

fn decode(entry: u64) -> Held {
    let base = ((entry & (CLASS_BIT - 1)) as usize) << GRANULE_SHIFT;
    let end = base + ((((entry & !SLAB_BIT) >> 32) as usize) << PAGE_SHIFT);
    let class = if entry & CLASS_BIT != 0 { Class::Staging } else { Class::Objects };
    (base, end, class)
}

impl Index {
    pub(super) const fn new() -> Self {
        Self { top: [const { AtomicPtr::new(std::ptr::null_mut()) }; TOP] }
    }

    /// The block whose pages hold `address`, its base included. Lock-free.
    #[inline]
    pub(super) fn find(&self, address: usize) -> Option<Held> {
        self.find_block(address).map(|(held, _)| held)
    }

    /// [`Self::find`] and whether the block is a slab block. Lock-free.
    #[inline]
    pub(super) fn find_block(&self, address: usize) -> Option<(Held, bool)> {
        if address >= LIMIT {
            return None;
        }
        let granule = address >> GRANULE_SHIFT;
        let leaf = self.top[granule >> LEAF_BITS].load(Ordering::Acquire);
        if leaf.is_null() {
            return None;
        }
        // SAFETY: a published leaf is never freed while the index lives.
        let entry = unsafe { (*leaf)[granule & (LEAF - 1)].load(Ordering::Acquire) };
        if entry == 0 {
            return None;
        }
        let held = decode(entry);
        (address < held.1).then_some((held, entry & SLAB_BIT != 0))
    }

    /// Writes the block `base .. end` (its page end) into every granule of
    /// its committed span `base .. base + span`. Writers hold the book's
    /// lock. Checks first: a refusal writes nothing.
    #[cfg(test)]
    pub(super) fn publish(&self, base: usize, end: usize, span: usize, class: Class) -> Result<(), Refusal> {
        self.publish_block(base, end, span, class, false)
    }

    /// [`Self::publish`] of a block that is (`slab`) or is not a slab block.
    pub(super) fn publish_block(&self, base: usize, end: usize, span: usize, class: Class, slab: bool) -> Result<(), Refusal> {
        let entry = encode(base, end, class, slab)?;
        if span < end - base || base.checked_add(span).is_none_or(|stop| stop > LIMIT) {
            return Err(OUT_OF_INDEX);
        }
        self.store(base, span, entry);
        Ok(())
    }

    /// Clears the granules of a block's committed span (at give-back, under
    /// the book's lock, before the memory is reused).
    pub(super) fn clear(&self, base: usize, span: usize) {
        self.store(base, span, 0);
    }

    fn store(&self, base: usize, span: usize, entry: u64) {
        let first = base >> GRANULE_SHIFT;
        let last = (base + span.max(1) - 1) >> GRANULE_SHIFT;
        for granule in first..=last {
            let leaf = self.leaf(granule >> LEAF_BITS, entry != 0);
            if leaf.is_null() {
                continue;
            }
            // SAFETY: a published leaf, never freed while the index lives.
            unsafe { (*leaf)[granule & (LEAF - 1)].store(entry, Ordering::Release) };
        }
    }

    /// The leaf of `top`, made when `make` (writers only: the book's lock
    /// orders them, so a plain load-then-store cannot lose a leaf).
    fn leaf(&self, top: usize, make: bool) -> *mut Leaf {
        let slot = &self.top[top];
        let leaf = slot.load(Ordering::Acquire);
        if !leaf.is_null() || !make {
            return leaf;
        }
        let layout = std::alloc::Layout::new::<Leaf>();
        // SAFETY: a zeroed `[AtomicU64; LEAF]` is a valid leaf of empty entries.
        let fresh = enginehook_telemetry::zeroed!(PAGES_TABLES, layout.size(), unsafe { std::alloc::alloc_zeroed(layout) }).cast::<Leaf>();
        if fresh.is_null() {
            std::alloc::handle_alloc_error(layout);
        }
        slot.store(fresh, Ordering::Release);
        fresh
    }
}

impl Drop for Index {
    fn drop(&mut self) {
        for slot in &mut self.top {
            let leaf = *slot.get_mut();
            if !leaf.is_null() {
                // SAFETY: made by `leaf` with this layout; no reader outlives
                // the index (`&mut self`).
                unsafe { std::alloc::dealloc(leaf.cast(), std::alloc::Layout::new::<Leaf>()) };
            }
        }
    }
}
