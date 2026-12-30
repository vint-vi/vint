//! The blocks of the acceleration builds' outputs and scratch, lent to the
//! console allocators and shared by all of them.
//!
//! - **Who takes one**: any console allocator of any type. The blocks are
//!   buffers made in `COMMON`, and a buffer decays to `COMMON` when the
//!   submission that used it ends, so what the last user did with one does
//!   not matter to the next.
//! - **When it comes back**: at the engine's `Reset` of the allocator that
//!   had it (`console::allocator_data`), which the engine calls only after
//!   its own fence passed every list recorded there. No fence is kept here.
//! - **When its memory goes back**: a block that lay here through a whole
//!   round of the reserve thread. The least that lay here in the round is
//!   what the builds did not need: the "low water mark" of tcmalloc's caches
//!   (<https://gperftools.github.io/gperftools/tcmalloc.html>). The last one
//!   given is the first one taken, so the surplus is always the same blocks.

use std::sync::{Mutex, PoisonError};

use enginehook_contract::refusal::Refusal;
use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATE_COMMON;

use super::heaps::{Allocator, PlacedResource};

/// One block. A longer request gets a block of its own, never kept here.
pub const BUILD_BLOCK_BYTES: u64 = 4 << 20;

/// The blocks no allocator has now.
#[derive(Default)]
pub(super) struct BuildBlocks(Mutex<Stock<PlacedResource>>);

/// Last given, first taken.
struct Stock<T> {
    idle: Vec<T>,
    /// The fewest there were in this round.
    least: usize,
}

impl<T> Default for Stock<T> {
    fn default() -> Self {
        Self { idle: Vec::new(), least: 0 }
    }
}

impl<T> Stock<T> {
    fn take(&mut self) -> Option<T> {
        let block = self.idle.pop();
        self.least = self.least.min(self.idle.len());
        block
    }

    /// Ends a round: what nobody needed in it, the longest idle.
    fn surplus(&mut self) -> Vec<T> {
        let surplus = self.idle.drain(..self.least).collect();
        self.least = self.idle.len();
        surplus
    }
}

impl Allocator {
    /// A block of `bytes`: one the builds are done with, or a new one.
    pub fn take_build_block(&self, bytes: u64) -> Result<PlacedResource, Refusal> {
        if bytes == BUILD_BLOCK_BYTES {
            if let Some(block) = self.stock().take() {
                return Ok(block);
            }
        }
        self.create_build_buffer(bytes, D3D12_RESOURCE_STATE_COMMON)
    }

    /// Takes blocks back. The caller guarantees what
    /// [`Allocator::free_later`] asks: the GPU is done with every one.
    pub fn give_build_blocks(&self, blocks: Vec<PlacedResource>) {
        let (keep, own): (Vec<_>, Vec<_>) = blocks.into_iter().partition(|b| b.allocation.size() == BUILD_BLOCK_BYTES);
        if !keep.is_empty() {
            self.stock().idle.extend(keep);
        }
        if !own.is_empty() {
            self.free_later(own);
        }
    }

    /// Ends a round and frees its surplus: the reserve thread.
    pub(crate) fn tend_build_blocks(&self) {
        let surplus = self.stock().surplus();
        self.free_now(surplus);
    }

    /// Bytes of the blocks no allocator has.
    pub fn idle_build_bytes(&self) -> u64 {
        self.stock().idle.len() as u64 * BUILD_BLOCK_BYTES
    }

    fn stock(&self) -> std::sync::MutexGuard<'_, Stock<PlacedResource>> {
        self.build_blocks().0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use super::Stock;

    #[test]
    fn a_round_gives_back_only_what_nobody_took_in_it() {
        let mut stock = Stock::default();
        stock.idle.extend([1, 2, 3, 4]);
        assert!(stock.surplus().is_empty(), "they came in this round");
        assert_eq!((stock.take(), stock.take()), (Some(4), Some(3)), "the last given first");
        stock.idle.extend([5, 6]);
        assert_eq!(stock.surplus(), [1, 2], "two were enough");
        assert_eq!(stock.surplus(), [5, 6]);
        assert_eq!(stock.take(), None);
        assert!(stock.surplus().is_empty());
    }
}
