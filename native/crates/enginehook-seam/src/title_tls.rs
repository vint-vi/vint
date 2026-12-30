//! The title's thread-local storage: which entry of a thread's TLS array
//! (`gs:[0x58]`) is the title image's.
//!
//! The title's code indexes entry 0, as on the console. On the host entry 0 is
//! `enginehook.exe`'s, and the system gives the title's image a later one: the
//! loader aims the title's own loads at it (`enginehook_loader::tls`) and
//! names it here. A hook that reads title TLS asks this module, never entry 0.

use std::sync::atomic::{AtomicUsize, Ordering};

/// No title image with TLS is mapped.
const UNSET: usize = usize::MAX;

static SLOT: AtomicUsize = AtomicUsize::new(UNSET);

/// Names the title image's entry. The loader calls it once, at the map,
/// before any title code runs.
pub fn set_slot(slot: u32) {
    SLOT.store(slot as usize, Ordering::Release);
}

/// The title image's entry; `None` before [`set_slot`].
pub fn slot() -> Option<usize> {
    match SLOT.load(Ordering::Acquire) {
        UNSET => None,
        slot => Some(slot),
    }
}

/// The title's TLS block of this thread; 0 on a thread without one and before
/// [`set_slot`].
#[inline]
pub fn block() -> usize {
    let slot = SLOT.load(Ordering::Relaxed);
    if slot == UNSET {
        return 0;
    }
    let entries: *const usize;
    // SAFETY: `gs:[0x58]` is the TEB's TLS array pointer on x64 Windows.
    unsafe { core::arch::asm!("mov {}, gs:[0x58]", out(reg) entries, options(nostack, readonly, preserves_flags)) };
    if entries.is_null() {
        return 0;
    }
    // SAFETY: the system gives the array of every thread an entry for each
    // loaded image with TLS, and `slot` is the index of the mapped title's.
    unsafe { entries.add(slot).read() }
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe extern "C" {
        /// This test binary's own entry, set by the system.
        static _tls_index: u32;
    }

    thread_local! {
        static MARK: u64 = const { 0x5EA1 };
    }

    /// One test: the entry is the process's.
    #[test]
    fn the_block_is_the_named_images_and_none_before() {
        assert_eq!((slot(), block()), (None, 0));
        // SAFETY: the CRT's index, written before `main`.
        let own = unsafe { _tls_index };
        set_slot(own);
        assert_eq!(slot(), Some(own as usize));
        let inside = || {
            let mark = MARK.with(|m| std::ptr::from_ref(m) as usize);
            let start = block();
            assert_ne!(start, 0);
            assert!((start..start + 0x1_0000).contains(&mark), "{mark:#x} in the block at {start:#x}");
            start
        };
        let here = inside();
        assert_ne!(std::thread::spawn(inside).join().unwrap(), here);
    }
}
