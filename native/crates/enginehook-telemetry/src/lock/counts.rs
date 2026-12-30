//! Acquisitions by thread: every thread adds in a block of its own, with a
//! plain load and store, so counting moves no cache line between threads and
//! makes no locked instruction. The reader sums the blocks.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::{Acquire, Relaxed, Release}};
use std::sync::{Mutex, PoisonError};

/// Lock kinds a block counts; a later kind is counted by its shared atomic.
pub(super) const KINDS: usize = 64;

/// One thread's counts by lock kind. A block whose thread ended goes to the
/// next new thread, which adds to what is there: the sums never go back.
#[repr(align(64))]
struct Block {
    used: AtomicBool,
    counts: [AtomicU64; KINDS],
}

static BLOCKS: Mutex<Vec<&'static Block>> = Mutex::new(Vec::new());

/// The calling thread's block; handed back when the thread ends.
struct Own(Cell<Option<&'static Block>>);

impl Drop for Own {
    fn drop(&mut self) {
        if let Some(block) = self.0.get() {
            block.used.store(false, Release);
        }
    }
}

thread_local! {
    static OWN: Own = const { Own(Cell::new(None)) };
}

#[cold]
fn claim(own: &Own) -> &'static Block {
    let mut blocks = BLOCKS.lock().unwrap_or_else(PoisonError::into_inner);
    let free = blocks.iter().copied().find(|b| b.used.compare_exchange(false, true, Acquire, Relaxed).is_ok());
    let block = free.unwrap_or_else(|| {
        let block: &'static Block =
            Box::leak(Box::new(Block { used: AtomicBool::new(true), counts: [const { AtomicU64::new(0) }; KINDS] }));
        blocks.push(block);
        block
    });
    own.0.set(Some(block));
    block
}

/// Counts one acquisition of lock kind `kind` (from 1) for the calling
/// thread; `false`: not counted here (a kind past [`KINDS`], or a thread past
/// its destructors).
#[inline]
pub(super) fn add(kind: u32) -> bool {
    let at = kind as usize - 1;
    if at >= KINDS {
        return false;
    }
    OWN.try_with(|own| {
        let cell = &own.0.get().unwrap_or_else(|| claim(own)).counts[at];
        // The block's one writer.
        cell.store(cell.load(Relaxed).wrapping_add(1), Relaxed);
    })
    .is_ok()
}

/// The sums over all threads of the first `kinds` kinds.
pub(super) fn sums(kinds: usize) -> Vec<u64> {
    let blocks = BLOCKS.lock().unwrap_or_else(PoisonError::into_inner);
    (0..kinds.min(KINDS)).map(|at| blocks.iter().map(|b| b.counts[at].load(Relaxed)).sum()).collect()
}
