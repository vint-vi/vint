//! Vehicle buffers: one thread at a time resizes a slot of the title's
//! 16-bit range allocator.
//!
//! `slot_ensure` reads a slot's size, frees it and allocates again, each step
//! under the allocator's lock but nothing across them. Two job threads on one
//! slot can both pass the size check and link one node twice; the list then
//! loops (a freeze) or yields the -1 link (a crash). The whole function runs
//! inside one hold of that lock, which is recursive; a second row makes the
//! free-node test refuse the -1 link. Authors and licence: `NOTICE`.

use std::sync::OnceLock;
use std::sync::atomic::AtomicUsize;

use enginehook_contract::refusal::stop;

use super::{NOT_INSTALLED, SEAM, own};

/// The function's displaced entry, set by its detour.
pub(super) static ENSURE: AtomicUsize = AtomicUsize::new(0);
pub(super) static LOCK: OnceLock<TitleLock> = OnceLock::new();

/// One of the title's recursive locks and its two functions.
#[derive(Clone, Copy, Debug)]
pub(super) struct TitleLock {
    pub object: usize,
    pub take: usize,
    pub give: usize,
}

impl TitleLock {
    /// Runs `inside` with the lock held.
    ///
    /// # Safety
    /// The three addresses are those of the verified, running title.
    pub unsafe fn hold<R>(&self, inside: impl FnOnce() -> R) -> R {
        // SAFETY: `void(lock)` both, the pair the title itself uses.
        let (take, give) = unsafe {
            (
                std::mem::transmute::<usize, extern "system" fn(usize)>(self.take),
                std::mem::transmute::<usize, extern "system" fn(usize)>(self.give),
            )
        };
        take(self.object);
        let result = inside();
        give(self.object);
        result
    }
}

/// In place of `usize slot_ensure(this, u32 size, slot)`.
pub(super) extern "system" fn ensure(this: usize, size: u32, slot: usize) -> usize {
    let Some(lock) = LOCK.get() else { stop(SEAM, NOT_INSTALLED) };
    // SAFETY: the function as the title wrote it, with its own arguments.
    let ensure: extern "system" fn(usize, u32, usize) -> usize =
        unsafe { std::mem::transmute::<usize, extern "system" fn(usize, u32, usize) -> usize>(own(&ENSURE)) };
    // SAFETY: the allocator's lock, resolved from the verified rows.
    unsafe { lock.hold(|| ensure(this, size, slot)) }
}
