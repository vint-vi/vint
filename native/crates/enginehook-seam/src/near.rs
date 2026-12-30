//! Pages of ours within `rel32` reach of a title addresses range.
//!
//! The ported emitter needs only the placement half of the loader's TLS
//! support: one writable page near the site for a stub or a relay. The
//! probing and the release behaviour are the loader's.

use std::ffi::c_void;

use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc,
};

/// One writable page within `rel32` reach of `[base, base + size)`. Leaked:
/// title code calls into it for the life of the process (these stubs and the
/// blocks of [`crate::patch`]).
pub(crate) fn near(base: usize, size: usize) -> Option<*mut u8> {
    near_block(base, size, 4096)
}

/// `len` writable, zeroed bytes within `rel32` reach of `[base, base + size)`,
/// leaked like [`near`]'s page.
pub(crate) fn near_block(base: usize, size: usize, len: usize) -> Option<*mut u8> {
    const GRANULE: usize = 0x1_0000;
    // The search spans 1 GiB each side, so every call site stays in reach.
    if size >= 1 << 30 {
        return None;
    }
    let above = (base + size).next_multiple_of(GRANULE);
    for k in 0..(1usize << 14) {
        for hint in [
            base.checked_sub(len.next_multiple_of(GRANULE) + k * GRANULE),
            Some(above + k * GRANULE),
        ] {
            let Some(hint) = hint else { continue };
            // SAFETY: a fresh allocation at that address, or null.
            let p = unsafe {
                VirtualAlloc(
                    hint as *const c_void,
                    len,
                    MEM_COMMIT | MEM_RESERVE,
                    PAGE_READWRITE,
                )
            };
            if !p.is_null() {
                return Some(p.cast());
            }
        }
    }
    None
}
