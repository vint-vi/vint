//! The card's memory by what it holds, for the performance panel: the bytes
//! of the allocator's local heaps, counted where a heap is made and where it
//! goes. A heap holds one [`HeapCategory`] all its life, so no pool is locked
//! and no resource walked to know this; a heap costs a kernel call, the
//! count one addition. The free room inside a heap counts for its owner.

use std::sync::atomic::{AtomicU64, Ordering};

use crate::resource::alloc::HeapCategory;
use crate::resource::alloc::heaps::CATEGORIES;

/// In [`HeapCategory`]'s order.
static BYTES: [AtomicU64; CATEGORIES] = [const { AtomicU64::new(0) }; CATEGORIES];

pub(crate) fn made(category: HeapCategory, bytes: u64) {
    BYTES[category as usize].fetch_add(bytes, Ordering::Relaxed);
}

pub(crate) fn gone(category: HeapCategory, bytes: u64) {
    BYTES[category as usize].fetch_sub(bytes, Ordering::Relaxed);
}

/// Bytes of the local heaps that hold `category`.
pub fn bytes(category: HeapCategory) -> u64 {
    BYTES[category as usize].load(Ordering::Relaxed)
}
