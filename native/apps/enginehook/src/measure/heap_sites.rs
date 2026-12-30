//! The measuring build's owners of this program's heap: live Rust
//! allocations by the call stack that made them.
//!
//! - A block of [`EXACT`] bytes or more is recorded, every one.
//! - Of the smaller ones, one in [`SAMPLED`] is recorded and stands for that
//!   many (`heap_tally` picks it). Their exact sum is counted there, so what
//!   the samples miss or overstate is a figure of its own, never hidden.
//!
//! Called from the build's allocator, so nothing here allocates: fixed tables
//! behind one lock. A full table counts its misses. [`snapshot`] and
//! [`frames`] run on the reporter thread.

use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

/// Every block of this size or more is recorded.
pub const EXACT: usize = 16 << 10;
/// One in this many smaller blocks is.
pub const SAMPLED: u32 = 64;
/// Past this size the OS heap gives a block its own pages.
pub const OWN_PAGES: usize = 508 << 10;

const BLOCKS: usize = 1 << 17;
/// Past this fill a probe grows long: the block is counted as missed.
const MOST_BLOCKS: usize = BLOCKS / 8 * 7;
const SITES: usize = 1 << 12;
/// Frames kept of a stack, after the allocator's own.
pub const FRAMES: usize = 16;
const OWN_FRAMES: u32 = 2;

#[derive(Clone, Copy)]
struct Block {
    /// 0: empty.
    base: usize,
    bytes: usize,
    site: u16,
    weight: u16,
}

/// What one call stack made. Sampled blocks count [`SAMPLED`] times.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Site {
    pub frames: [usize; FRAMES],
    hash: u32,
    pub live_blocks: u64,
    pub live_bytes: u64,
    pub made_bytes: u64,
    pub freed_bytes: u64,
    pub peak_bytes: u64,
}

const NO_SITE: Site =
    Site { frames: [0; FRAMES], hash: 0, live_blocks: 0, live_bytes: 0, made_bytes: 0, freed_bytes: 0, peak_bytes: 0 };

struct Tables {
    blocks: [Block; BLOCKS],
    held: usize,
    sites: [Site; SITES],
    used: usize,
    /// Site id + 1 by stack hash, open addressing; 0 is empty.
    index: [u16; SITES * 2],
}

static TABLES: Mutex<Tables> = Mutex::new(Tables {
    blocks: [Block { base: 0, bytes: 0, site: 0, weight: 0 }; BLOCKS],
    held: 0,
    sites: [NO_SITE; SITES],
    used: 0,
    index: [0; SITES * 2],
});

/// Blocks no table had room for.
static MISSED: AtomicU64 = AtomicU64::new(0);

/// How many recorded small blocks hash to each cell: a free of a small block
/// looks into the table only where one may be.
const FILTER: usize = 1 << 20;
static SMALL: [AtomicU8; FILTER] = [const { AtomicU8::new(0) }; FILTER];

fn mixed(base: usize) -> usize {
    ((base as u64 >> 4).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32) as usize
}

fn home(base: usize) -> usize {
    mixed(base) % BLOCKS
}

impl Tables {
    fn site(&mut self, frames: &[usize; FRAMES], hash: u32) -> Option<u16> {
        let mut at = hash as usize % self.index.len();
        loop {
            match self.index[at] {
                0 => break,
                id if self.sites[id as usize - 1].hash == hash && self.sites[id as usize - 1].frames == *frames => return Some(id - 1),
                _ => at = (at + 1) % self.index.len(),
            }
        }
        let id = self.used;
        *self.sites.get_mut(id)? = Site { frames: *frames, hash, ..NO_SITE };
        self.used += 1;
        self.index[at] = id as u16 + 1;
        Some(id as u16)
    }

    fn add(&mut self, base: usize, bytes: usize, weight: u32, frames: &[usize; FRAMES], hash: u32) -> bool {
        if self.held >= MOST_BLOCKS {
            return false;
        }
        let Some(site) = self.site(frames, hash) else { return false };
        let mut at = home(base);
        while self.blocks[at].base != 0 {
            at = (at + 1) % BLOCKS;
        }
        self.blocks[at] = Block { base, bytes, site, weight: weight as u16 };
        self.held += 1;
        let (n, bytes) = (u64::from(weight), u64::from(weight) * bytes as u64);
        let site = &mut self.sites[site as usize];
        site.live_blocks += n;
        site.live_bytes += bytes;
        site.made_bytes += bytes;
        site.peak_bytes = site.peak_bytes.max(site.live_bytes);
        true
    }

    /// Whether `base` was recorded.
    fn remove(&mut self, base: usize) -> bool {
        let mut at = home(base);
        while self.blocks[at].base != base {
            if self.blocks[at].base == 0 {
                return false;
            }
            at = (at + 1) % BLOCKS;
        }
        let block = self.blocks[at];
        let site = &mut self.sites[block.site as usize];
        let bytes = u64::from(block.weight) * block.bytes as u64;
        site.live_blocks -= u64::from(block.weight);
        site.live_bytes -= bytes;
        site.freed_bytes += bytes;
        self.held -= 1;
        // The entries after it move back, so no probe crosses a hole and no
        // marker of a removed one is left to slow the next ones down.
        let mut next = (at + 1) % BLOCKS;
        while self.blocks[next].base != 0 {
            let from = home(self.blocks[next].base);
            if (next + BLOCKS - from) % BLOCKS >= (next + BLOCKS - at) % BLOCKS {
                self.blocks[at] = self.blocks[next];
                at = next;
            }
            next = (next + 1) % BLOCKS;
        }
        self.blocks[at].base = 0;
        true
    }
}

fn tables() -> std::sync::MutexGuard<'static, Tables> {
    TABLES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A block of `bytes` at `base` was allocated by the calling stack, standing
/// for `weight` blocks.
#[cold]
#[inline(never)]
pub fn made(base: usize, bytes: usize, weight: u32) {
    use windows_sys::Win32::System::Diagnostics::Debug::RtlCaptureStackBackTrace;
    let mut frames = [0usize; FRAMES];
    let mut hash = 0u32;
    // SAFETY: a writable array of the length passed.
    unsafe { RtlCaptureStackBackTrace(OWN_FRAMES, FRAMES as u32, frames.as_mut_ptr().cast(), &mut hash) };
    if !tables().add(base, bytes, weight, &frames, hash) {
        MISSED.fetch_add(1, Ordering::Relaxed);
    } else if weight != 1 {
        SMALL[mixed(base) % FILTER].fetch_add(1, Ordering::Relaxed);
    }
}

/// The block of [`EXACT`] bytes or more at `base` is about to be freed.
#[cold]
#[inline(never)]
pub fn freed(base: usize) {
    tables().remove(base);
}

/// The smaller block at `base` is about to be freed.
#[inline]
pub fn freed_small(base: usize) {
    let cell = &SMALL[mixed(base) % FILTER];
    if cell.load(Ordering::Relaxed) != 0 {
        freed_sampled(base, cell);
    }
}

#[cold]
#[inline(never)]
fn freed_sampled(base: usize, cell: &AtomicU8) {
    if tables().remove(base) {
        cell.fetch_sub(1, Ordering::Relaxed);
    }
}

/// Every site by id, the live blocks with their own pages as
/// `(address, bytes, site)` in address order, and the blocks missed.
pub fn snapshot() -> (Vec<Site>, Vec<(usize, usize, usize)>, u64) {
    // Room taken before the lock: an allocation under it would wait on itself.
    let mut sites = Vec::with_capacity(SITES);
    let mut own_pages = Vec::with_capacity(8192);
    {
        let tables = tables();
        sites.extend_from_slice(&tables.sites[..tables.used]);
        let large = tables.blocks.iter().filter(|b| b.base != 0 && b.bytes >= OWN_PAGES);
        own_pages.extend(large.take(own_pages.capacity()).map(|b| (b.base, b.bytes, b.site as usize)));
    }
    own_pages.sort_unstable();
    (sites, own_pages, MISSED.load(Ordering::Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A size no other test asks for, small beside the slack of
    /// `heap_tally`'s test, which runs at the same time.
    #[test]
    fn a_large_block_is_on_its_site_while_it_lives() {
        const BYTES: usize = (3 << 20) + 0x5670;
        let live = || snapshot().1.into_iter().find(|b| b.1 == BYTES);
        let block: Vec<u8> = Vec::with_capacity(BYTES);
        let (_, _, id) = live().expect("the block is recorded");
        let site = snapshot().0[id];
        assert!(site.live_blocks >= 1 && site.live_bytes >= BYTES as u64 && site.peak_bytes >= BYTES as u64);
        assert!(site.frames.iter().any(|f| *f != 0));
        drop(block);
        assert!(live().is_none());
        assert!(snapshot().0[id].freed_bytes >= BYTES as u64);
    }

    #[test]
    fn a_removed_entry_leaves_the_ones_it_displaced_reachable() {
        // Zeroed on the heap: the tables do not fit a test thread's stack.
        // SAFETY: every field is an integer or an array of them.
        let mut t: Box<Tables> = unsafe { Box::new_zeroed().assume_init() };
        let first = 0x1000_0000usize;
        let same: Vec<usize> = (1..).map(|i| first + (i << 4)).filter(|b| home(*b) == home(first)).take(2).collect();
        let next = (1..).map(|i| first + (i << 4)).find(|b| home(*b) == (home(first) + 1) % BLOCKS).unwrap();
        let frames = [7; FRAMES];
        for base in [first, same[0], next, same[1]] {
            assert!(t.add(base, 10, SAMPLED, &frames, 1));
        }
        assert_eq!((t.used, t.sites[0].live_blocks, t.sites[0].live_bytes), (1, 256, 2560));
        for base in [first, next, same[1], same[0]] {
            assert!(t.remove(base), "{base:#x}");
            assert!(!t.remove(base));
        }
        let site = t.sites[0];
        assert_eq!((t.held, site.live_blocks, site.live_bytes, site.freed_bytes, site.peak_bytes), (0, 0, 0, 2560, 2560));
        assert!(t.blocks.iter().all(|b| b.base == 0));
        // Another stack with the same hash is another site.
        assert!(t.add(first, 1, 1, &[8; FRAMES], 1));
        assert_eq!(t.used, 2);
    }
}
