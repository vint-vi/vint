//! The measuring build's count of this program's own heap: the Rust
//! allocations of every crate, blocks and bytes, made and freed. The memory
//! itself comes from the system allocator as in the product build, which does
//! not carry this.
//!
//! Two adds per allocation and two per free, to a cell picked by the thread,
//! so two threads rarely share one. Only the sums mean anything: a block may
//! be freed on another thread. Who made a block is `heap_sites`'s: every
//! large block, one in [`SAMPLED`] of the others.

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::measure::heap_sites::{self, EXACT, SAMPLED};

const CELLS: usize = 64;

#[repr(align(64))]
struct Cell {
    made: AtomicU64,
    made_bytes: AtomicU64,
    freed: AtomicU64,
    freed_bytes: AtomicU64,
}

static CELL: [Cell; CELLS] = [const {
    Cell { made: AtomicU64::new(0), made_bytes: AtomicU64::new(0), freed: AtomicU64::new(0), freed_bytes: AtomicU64::new(0) }
}; CELLS];

pub struct Tally;

#[global_allocator]
static ALLOCATOR: Tally = Tally;

#[inline]
fn cell() -> &'static Cell {
    // SAFETY: reads the caller's own thread id.
    let thread = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() } as usize;
    // Thread ids are multiples of four.
    &CELL[(thread >> 2) % CELLS]
}

/// Whether the cell's `n`-th allocation is a sample: one in [`SAMPLED`],
/// scattered so that a repeating pattern of sizes is not always hit alike.
#[inline]
fn picked(n: u64) -> bool {
    n.wrapping_mul(0x9E37_79B9_7F4A_7C15) >> (64 - SAMPLED.trailing_zeros()) == 0
}

#[inline]
fn made(block: usize, size: usize) {
    let cell = cell();
    let n = cell.made.fetch_add(1, Ordering::Relaxed);
    cell.made_bytes.fetch_add(size as u64, Ordering::Relaxed);
    if size >= EXACT {
        heap_sites::made(block, size, 1);
    } else if picked(n) {
        heap_sites::made(block, size, SAMPLED);
    }
}

/// Before the block is given back: its address may be another's right after.
#[inline]
fn freed(block: usize, size: usize) {
    let cell = cell();
    cell.freed.fetch_add(1, Ordering::Relaxed);
    cell.freed_bytes.fetch_add(size as u64, Ordering::Relaxed);
    if size >= EXACT {
        heap_sites::freed(block);
    } else {
        heap_sites::freed_small(block);
    }
}

/// Blocks and bytes since start.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub made: u64,
    pub made_bytes: u64,
    pub freed: u64,
    pub freed_bytes: u64,
}

pub fn totals() -> Totals {
    // The frees first: a block freed meanwhile was made before.
    let sum = |field: fn(&Cell) -> &AtomicU64| CELL.iter().map(|cell| field(cell).load(Ordering::Relaxed)).fold(0, u64::wrapping_add);
    let (freed, freed_bytes) = (sum(|c| &c.freed), sum(|c| &c.freed_bytes));
    Totals { made: sum(|c| &c.made), made_bytes: sum(|c| &c.made_bytes), freed, freed_bytes }
}

/// Live blocks and bytes.
pub fn live() -> (u64, u64) {
    let t = totals();
    (t.made.saturating_sub(t.freed), t.made_bytes.saturating_sub(t.freed_bytes))
}

// SAFETY: every call goes to `System` with the caller's arguments; the counts
// touch only fixed tables and never allocate.
unsafe impl GlobalAlloc for Tally {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's contract.
        let block = unsafe { System.alloc(layout) };
        if !block.is_null() {
            made(block as usize, layout.size());
        }
        block
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's contract.
        let block = unsafe { System.alloc_zeroed(layout) };
        if !block.is_null() {
            made(block as usize, layout.size());
        }
        block
    }

    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        freed(block as usize, layout.size());
        // SAFETY: the caller's contract.
        unsafe { System.dealloc(block, layout) };
    }

    unsafe fn realloc(&self, block: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        freed(block as usize, layout.size());
        // SAFETY: the caller's contract.
        let moved = unsafe { System.realloc(block, layout, size) };
        // A block that could not grow is still there.
        let (now, bytes) = if moved.is_null() { (block, layout.size()) } else { (moved, size) };
        made(now as usize, bytes);
        moved
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Other tests allocate at the same time: the blocks here are far larger
    /// than anything they hold.
    #[test]
    fn blocks_made_and_freed_many_times_return_to_the_start() {
        const BLOCK: usize = 64 << 20;
        const SLACK: u64 = (BLOCK / 2) as u64;
        let start = live().1;
        for _ in 0..200 {
            let mut block: Vec<u8> = Vec::with_capacity(BLOCK);
            assert!(live().1 + SLACK > start + BLOCK as u64);
            block.reserve_exact(2 * BLOCK);
            assert!(live().1 + SLACK > start + 2 * BLOCK as u64);
            // Freed on another thread: the sum still closes.
            std::thread::spawn(move || drop(block)).join().unwrap();
        }
        assert!(live().1 < start + SLACK, "{} after {start}", live().1);
    }

    #[test]
    fn one_block_in_the_sampled_number_is_picked() {
        let hits = (0..64_000u64).filter(|n| picked(*n)).count();
        assert!((900..1100).contains(&hits), "{hits}");
    }

    /// What the counting costs per block, against the bare allocator: run by
    /// name with `--ignored --nocapture`, in an optimised build.
    #[test]
    #[ignore = "a benchmark"]
    fn the_cost_per_block() {
        const ROUNDS: usize = 400_000;
        fn time(a: &(impl GlobalAlloc + Sync), size: usize, threads: usize) -> f64 {
            let layout = Layout::from_size_align(size, 8).unwrap();
            let started = std::time::Instant::now();
            std::thread::scope(|s| {
                for _ in 0..threads {
                    s.spawn(|| {
                        let mut held = [std::ptr::null_mut::<u8>(); 64];
                        for i in 0..ROUNDS {
                            let slot = &mut held[i % 64];
                            // SAFETY: each block is freed once with its layout.
                            unsafe {
                                if !slot.is_null() {
                                    a.dealloc(*slot, layout);
                                }
                                *slot = std::hint::black_box(a.alloc(layout));
                            }
                        }
                        // SAFETY: as above.
                        held.iter().for_each(|b| unsafe { a.dealloc(*b, layout) });
                    });
                }
            });
            started.elapsed().as_nanos() as f64 / ROUNDS as f64
        }
        for threads in [1, 8] {
            for size in [48, 1024, 32 << 10] {
                let best = |f: &dyn Fn() -> f64| (0..5).map(|_| f()).fold(f64::MAX, f64::min);
                let (bare, counted) = (best(&|| time(&System, size, threads)), best(&|| time(&Tally, size, threads)));
                println!("{threads} threads, {size} bytes: bare {bare:.0} ns, counted {counted:.0} ns, +{:.0} ns per alloc+free", counted - bare);
            }
        }
    }
}
