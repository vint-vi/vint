//! What the reports ask of the whole book, kept at each change of a block:
//! the bytes booked and committed in RAM per class, and in a measuring build
//! the class B chunks held in RAM per store. A report reads them; none walks
//! the book. The book holds tens of thousands of blocks, and a walk under
//! its lock, whole or in runs, kept every ask and give-back of a chunk
//! waiting for milliseconds.
//!
//! Kept by [`Book::insert`](super::Book), `remove` and `change`, the three
//! ways a block enters, leaves or changes: `change` takes the block out of
//! the sums, lets its caller write, and counts it again.

#[cfg(feature = "telemetry")]
use std::collections::BTreeMap;

use super::{Block, Class};

/// The row of a 4 KiB block of the small-chunk slab in [`Sums::held`]: it
/// holds chunks of any store. No store's vtable is this address.
#[cfg(feature = "telemetry")]
pub(super) const SLAB: usize = usize::MAX;

#[derive(Default, Debug, PartialEq, Eq)]
pub(super) struct Sums {
    /// The sizes asked of the blocks in RAM, class A and B.
    booked: [usize; 2],
    /// Their committed bytes, without the blocks whose pages were released.
    committed: [usize; 2],
    /// Class B held in RAM, by store vtable (0: none; [`SLAB`]): chunks and
    /// committed bytes. A store with none has no row.
    #[cfg(feature = "telemetry")]
    held: BTreeMap<usize, (u64, u64)>,
}

const fn at(class: Class) -> usize {
    match class {
        Class::Objects => 0,
        Class::Staging => 1,
    }
}

impl Sums {
    /// Counts a block that enters the book, or has just been changed.
    pub(super) fn add(&mut self, block: &Block) {
        if !block.in_ram() {
            return;
        }
        let class = at(block.class);
        self.booked[class] += block.size;
        if block.released {
            return;
        }
        let bytes = block.ram_bytes();
        self.committed[class] += bytes;
        #[cfg(feature = "telemetry")]
        if block.class == Class::Staging {
            let row = self.held.entry(row(block)).or_default();
            row.0 += 1;
            row.1 += bytes as u64;
        }
    }

    /// Takes out a block that leaves the book, or is about to be changed:
    /// exactly what [`Sums::add`] counted for it.
    pub(super) fn sub(&mut self, block: &Block) {
        if !block.in_ram() {
            return;
        }
        let class = at(block.class);
        self.booked[class] -= block.size;
        if block.released {
            return;
        }
        let bytes = block.ram_bytes();
        self.committed[class] -= bytes;
        #[cfg(feature = "telemetry")]
        if block.class == Class::Staging {
            let key = row(block);
            if let Some(row) = self.held.get_mut(&key) {
                row.0 -= 1;
                row.1 -= bytes as u64;
                if *row == (0, 0) {
                    self.held.remove(&key);
                }
            }
        }
    }

    /// RAM bytes booked, class A and B.
    pub(super) fn booked(&self) -> (usize, usize) {
        (self.booked[0], self.booked[1])
    }

    /// RAM bytes committed, class A and B.
    pub(super) fn committed(&self) -> (usize, usize) {
        (self.committed[0], self.committed[1])
    }

    #[cfg(feature = "telemetry")]
    pub(super) fn held(&self) -> &BTreeMap<usize, (u64, u64)> {
        &self.held
    }

    /// The sums of `blocks` counted one by one: what a walk would answer.
    #[cfg(test)]
    pub(super) fn of<'a>(blocks: impl Iterator<Item = &'a Block>) -> Self {
        let mut sums = Self::default();
        blocks.for_each(|block| sums.add(block));
        sums
    }
}

#[cfg(feature = "telemetry")]
fn row(block: &Block) -> usize {
    if block.kind == super::Kind::SlabBlock { SLAB } else { block.store }
}

#[cfg(test)]
mod tests;
