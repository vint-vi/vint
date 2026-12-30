//! A pool of fixed-size blocks, each sub-allocated by a [`RangeAllocator`].
//!
//! Generic over what a block is (a D3D12 heap, a mapped buffer chunk, a test
//! token), so the block bookkeeping is tested without a device. Finding a
//! block with room is a bitmap lookup ([`Rooms`]) on each block's O(1)
//! free-size bound, never a walk over every block. Blocks are created outside the lock
//! (the caller holds the source). Empty blocks are kept up to the pool's
//! keep limit (one by default); the heap reserve ([`super::reserve`]) raises
//! the limit, adds empty blocks ahead of demand and trims its own surplus.

use enginehook_contract::refusal::Refusal;

use super::range::{RangeAllocator, RangeHandle, guaranteed_bound};
use super::rooms::Rooms;

pub const POOL_STALE_BLOCK: Refusal = Refusal::new("alloc-stale-block");
pub const POOL_REQUEST_TOO_LARGE: Refusal = Refusal::new("alloc-request-exceeds-pool-block");

/// Near candidates tried per request (best fit by bound). The bound is
/// per-bucket, so a candidate can still miss; a miss is not a scan. After
/// them one block past the request's bucket is tried, which cannot miss.
const CANDIDATES: usize = 4;

/// Where blocks come from and how their creation and release are accounted.
pub trait BlockSource {
    type Block: Clone;
    /// Creates one block of the pool's block size.
    fn create(&self) -> Result<Self::Block, Refusal>;
    /// A block left the pool: the last chance to account for it. The block
    /// is dropped by the caller after this returns.
    fn destroyed(&self, block: &Self::Block);
    /// The pool fell under its reserve target (an allocation took an empty
    /// block, or made one): the reserve should fill it. Called outside the
    /// pool lock; must not block.
    fn short(&self) {}
}

/// A sub-allocation inside a pool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PoolAlloc {
    pub block: u32,
    pub block_epoch: u32,
    pub range: RangeHandle,
    pub offset: u64,
    pub size: u64,
}

struct Slot<B> {
    epoch: u32,
    live: Option<Live<B>>,
}

struct Live<B> {
    block: B,
    range: RangeAllocator,
    /// The bound filed in `by_room`, to remove the right key.
    filed: u64,
}

/// Empty blocks a pool keeps on a free when nothing else says otherwise:
/// one spare, so a pool that empties and fills again does not churn.
pub const KEEP_EMPTY_DEFAULT: u32 = 1;

pub struct Pool<B> {
    block_bytes: u64,
    granule: u64,
    max_request: u64,
    slots: Vec<Slot<B>>,
    vacant: Vec<u32>,
    by_room: Rooms,
    empty: u32,
    /// Empty blocks a free keeps; past it the emptied block is released.
    keep_empty: u32,
    /// Empty blocks under which the source is told ([`super::reserve::wake_under`])
    /// ([`BlockSource::short`]). 0: no reserve.
    target: u32,
    /// Times a block went from empty to used (demand for fresh blocks):
    /// the reserve's demand measure.
    consumed: u64,
    /// Bytes allocated in the live blocks.
    used: u64,
}

/// Bytes of the pool's live blocks and of the ranges allocated in them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PoolStats {
    pub blocks: u64,
    pub block_bytes: u64,
    pub used_bytes: u64,
    /// Blocks no range takes (the reserve's, or the pool's one spare).
    pub empty_blocks: u64,
    /// Blocks less than a quarter used, and their free bytes: heap memory a
    /// few surviving ranges keep from going back.
    pub sparse_blocks: u64,
    pub sparse_free_bytes: u64,
}

impl<B> Pool<B> {
    /// Blocks of `block_bytes`, ranges in units of `granule`, requests up to
    /// `max_request` bytes (bigger ones are the caller's dedicated case).
    pub fn new(block_bytes: u64, granule: u64, max_request: u64) -> Self {
        Self {
            block_bytes,
            granule,
            max_request: max_request.min(block_bytes),
            slots: Vec::new(),
            vacant: Vec::new(),
            by_room: Rooms::new(granule),
            empty: 0,
            keep_empty: KEEP_EMPTY_DEFAULT,
            target: 0,
            consumed: 0,
            used: 0,
        }
    }

    pub fn block_bytes(&self) -> u64 {
        self.block_bytes
    }

    /// Largest request a block takes; bigger ones are the caller's dedicated case.
    pub fn max_request(&self) -> u64 {
        self.max_request
    }

    pub fn granule(&self) -> u64 {
        self.granule
    }

    /// The live blocks and their allocated bytes: a walk over the blocks,
    /// for the measuring build's memory line only (never on an allocation).
    pub fn stats(&self) -> PoolStats {
        let mut stats = PoolStats::default();
        for live in self.slots.iter().filter_map(|s| s.live.as_ref()) {
            stats.blocks += 1;
            stats.block_bytes += self.block_bytes;
            let used = live.range.used();
            stats.used_bytes += used;
            if used == 0 {
                stats.empty_blocks += 1;
            } else if used < self.block_bytes / 4 {
                stats.sparse_blocks += 1;
                stats.sparse_free_bytes += self.block_bytes - used;
            }
        }
        stats
    }

    pub fn blocks(&self) -> usize {
        self.slots.len() - self.vacant.len()
    }

    /// Bytes of the live blocks no range takes, in no particular size.
    pub fn free_bytes(&self) -> u64 {
        (self.blocks() as u64 * self.block_bytes).saturating_sub(self.used)
    }

    /// Empty blocks the pool holds now.
    pub fn empty_blocks(&self) -> u32 {
        self.empty
    }

    /// Times a block went from empty to used since the pool was made.
    pub fn consumed(&self) -> u64 {
        self.consumed
    }

    /// Sets under how many empty blocks the reserve is told (`target`) and how
    /// many a free may keep (`keep`, at least the target and at least
    /// [`KEEP_EMPTY_DEFAULT`]).
    pub fn set_reserve(&mut self, target: u32, keep: u32) {
        self.target = target;
        self.keep_empty = keep.max(target).max(KEEP_EMPTY_DEFAULT);
    }

    /// Whether the pool holds fewer empty blocks than its reserve target.
    pub fn below_target(&self) -> bool {
        self.empty < self.target
    }

    fn refile(&mut self, idx: u32) {
        let live = self.slots[idx as usize].live.as_mut().expect("live slot");
        self.by_room.unfile(live.filed, idx);
        live.filed = live.range.largest_free_bound();
        self.by_room.file(live.filed, idx);
    }

}

impl<B: Clone> Pool<B> {
    /// Tries the blocks that can have room. `Ok(None)`: none had.
    pub fn try_alloc(&mut self, size: u64, align: u64) -> Result<Option<(PoolAlloc, B)>, Refusal> {
        if size > self.max_request() {
            return Err(POOL_REQUEST_TOO_LARGE);
        }
        let need = size.max(1) + align.max(self.granule) - self.granule;
        // A fixed array: no heap allocation on the allocation path.
        let mut candidates = [0u32; CANDIDATES];
        let n = self.by_room.first_at_least(need, &mut candidates);
        for &idx in &candidates[..n] {
            if let Some(found) = self.alloc_in(idx, size, align)? {
                return Ok(Some(found));
            }
        }
        // The near candidates share the request's bucket and may all be a
        // little short. The best block whose bound is past that bucket fits
        // for certain: a new block is made only when no block has room.
        let Some(sure) = guaranteed_bound(size, align, self.granule) else {
            return Ok(None);
        };
        let mut first = [0u32; 1];
        let first_sure = (self.by_room.first_at_least(sure, &mut first) == 1).then_some(first[0]);
        match first_sure {
            Some(idx) if !candidates[..n].contains(&idx) => self.alloc_in(idx, size, align),
            _ => Ok(None),
        }
    }

    fn alloc_in(&mut self, idx: u32, size: u64, align: u64) -> Result<Option<(PoolAlloc, B)>, Refusal> {
        let slot = &mut self.slots[idx as usize];
        let epoch = slot.epoch;
        let live = slot.live.as_mut().expect("filed slot is live");
        let was_empty = live.range.is_empty();
        let range = match live.range.alloc(size, align) {
            Ok(r) => r,
            Err(e) if e == super::range::RANGE_FULL => return Ok(None),
            Err(e) => return Err(e),
        };
        let block = live.block.clone();
        self.used += range.size;
        if was_empty {
            self.empty -= 1;
            self.consumed += 1;
        }
        self.refile(idx);
        Ok(Some((
            PoolAlloc { block: idx, block_epoch: epoch, range: range.handle, offset: range.offset, size: range.size },
            block,
        )))
    }

    /// Adds a fresh block and allocates from it (it is empty, so a request
    /// within `max_request` fits). On a refusal the pool does not keep the
    /// block: the caller accounts its release.
    pub fn insert_and_alloc(&mut self, block: B, size: u64, align: u64) -> Result<(PoolAlloc, B), Refusal> {
        let range = RangeAllocator::new(self.block_bytes, self.granule)?;
        let idx = match self.vacant.pop() {
            Some(i) => i,
            None => {
                self.slots.push(Slot { epoch: 0, live: None });
                (self.slots.len() - 1) as u32
            }
        };
        let slot = &mut self.slots[idx as usize];
        slot.epoch = slot.epoch.wrapping_add(1);
        slot.live = Some(Live { block, range, filed: 0 });
        self.empty += 1;
        match self.alloc_in(idx, size, align) {
            Ok(Some(found)) => Ok(found),
            refused => {
                // Roll the block back out: it cannot hold the request, or
                // the request itself was refused. Never a live block that no
                // lookup can find.
                self.slots[idx as usize].live = None;
                self.vacant.push(idx);
                self.empty -= 1;
                Err(refused.err().unwrap_or(super::range::RANGE_FULL))
            }
        }
    }

    /// Adds a fresh empty block, filed for the next requests (the reserve's
    /// fill). The block holds no range.
    pub fn insert_empty(&mut self, block: B) -> Result<(), Refusal> {
        let range = RangeAllocator::new(self.block_bytes, self.granule)?;
        let idx = match self.vacant.pop() {
            Some(i) => i,
            None => {
                self.slots.push(Slot { epoch: 0, live: None });
                (self.slots.len() - 1) as u32
            }
        };
        let slot = &mut self.slots[idx as usize];
        slot.epoch = slot.epoch.wrapping_add(1);
        slot.live = Some(Live { block, range, filed: 0 });
        self.empty += 1;
        self.refile(idx);
        Ok(())
    }

    /// Takes one empty block out of the pool (the reserve's trim), the one
    /// in the highest slot so low slots stay dense. A walk over the slots:
    /// the reserve thread only, never an allocation.
    pub fn take_empty(&mut self) -> Option<B> {
        if self.empty == 0 {
            return None;
        }
        let idx = self
            .slots
            .iter()
            .rposition(|s| s.live.as_ref().is_some_and(|l| l.range.is_empty()))?;
        let live = self.slots[idx].live.take().expect("live");
        self.by_room.unfile(live.filed, idx as u32);
        self.vacant.push(idx as u32);
        self.empty -= 1;
        Some(live.block)
    }

    /// Empties the pool and returns every block (shutdown).
    pub fn drain(&mut self) -> Vec<B> {
        self.by_room.clear();
        self.used = 0;
        self.vacant.clear();
        self.empty = 0;
        self.slots.drain(..).filter_map(|s| s.live.map(|l| l.block)).collect()
    }

    /// Returns a range. A block that became empty is dropped from the pool
    /// (and returned) when the pool already keeps its limit of empty blocks.
    pub fn free(&mut self, a: &PoolAlloc) -> Result<Option<B>, Refusal> {
        let slot = self.slots.get_mut(a.block as usize).ok_or(POOL_STALE_BLOCK)?;
        if slot.epoch != a.block_epoch {
            return Err(POOL_STALE_BLOCK);
        }
        let live = slot.live.as_mut().ok_or(POOL_STALE_BLOCK)?;
        live.range.free(a.range)?;
        self.used -= a.size;
        let now_empty = live.range.is_empty();
        if now_empty {
            self.empty += 1;
            if self.empty > self.keep_empty {
                self.by_room.unfile(live.filed, a.block);
                let gone = slot.live.take().expect("live").block;
                self.vacant.push(a.block);
                self.empty -= 1;
                return Ok(Some(gone));
            }
        }
        self.refile(a.block);
        Ok(None)
    }
}

/// Allocates from `pool`; makes a block with `src` (outside the lock) only
/// when no existing block has room.
pub fn alloc<S: BlockSource>(
    pool: &crate::locks::NativeMutex<Pool<S::Block>>,
    src: &S,
    size: u64,
    align: u64,
) -> Result<(PoolAlloc, S::Block), Refusal> {
    {
        let mut guard = lock(pool);
        if let Some(found) = guard.try_alloc(size, align)? {
            let short = guard.below_target();
            drop(guard);
            if short {
                src.short();
            }
            return Ok(found);
        }
    }
    // No block has room: the reserve (if any) is empty. Made here, and the
    // reserve is told so it fills ahead of the next request.
    src.short();
    let block = src.create()?;
    let mut guard = lock(pool);
    // Another thread may have freed or created room meanwhile: use it, and
    // let the new block go back if it turned out unnecessary.
    match guard.try_alloc(size, align) {
        Ok(Some(found)) => {
            drop(guard);
            src.destroyed(&block);
            Ok(found)
        }
        Ok(None) => {
            let made = guard.insert_and_alloc(block.clone(), size, align);
            drop(guard);
            if made.is_err() {
                // The pool did not keep the block: it is released here, so
                // its creation is accounted back.
                src.destroyed(&block);
            }
            made
        }
        Err(e) => {
            drop(guard);
            src.destroyed(&block);
            Err(e)
        }
    }
}

/// Frees into `pool`; an emptied surplus block is released through `src`.
pub fn free<S: BlockSource>(pool: &crate::locks::NativeMutex<Pool<S::Block>>, src: &S, a: &PoolAlloc) -> Result<(), Refusal> {
    let gone = lock(pool).free(a)?;
    if let Some(block) = gone {
        src.destroyed(&block);
    }
    Ok(())
}

fn lock<B>(pool: &crate::locks::NativeMutex<Pool<B>>) -> crate::locks::NativeGuard<'_, Pool<B>> {
    // A panic while holding the lock cannot leave the pool half-updated in a
    // way later calls would misread: every mutation is a single step.
    pool.lock().unwrap_or_else(|p| p.into_inner())
}
