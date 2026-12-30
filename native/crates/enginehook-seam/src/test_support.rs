//! A synthetic executable page for the loader's tests: no game, no GPU, no
//! title code, just bytes the tests write and call.
//!
//! The page is `PAGE_EXECUTE_READWRITE` so a test can write an instruction
//! stream and call it; the patch tests themselves exercise the production
//! `VirtualProtect` path around the site.

use std::ptr;

use windows_sys::Win32::System::Diagnostics::Debug::FlushInstructionCache;
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_EXECUTE_READWRITE, VirtualAlloc, VirtualFree,
};
use windows_sys::Win32::System::Threading::GetCurrentProcess;

/// One page, the size the installer's stub page uses.
pub const SIZE: usize = 0x1000;

pub struct Page {
    base: *mut u8,
}

impl Page {
    pub fn new() -> Option<Page> {
        Self::alloc(std::ptr::null())
    }

    /// A page within a 32-bit jump of `hint`, nearest-first below and then
    /// above, so a test that calls into a Rust function (in the test
    /// binary's own text, far from `VirtualAlloc(null)`) can be reached by a
    /// direct `rel32` branch. The same probe a detour's page uses.
    pub fn near(hint: usize) -> Option<Page> {
        const GRANULE: usize = 0x1_0000;
        for k in 0..0x4000usize {
            for hint in [
                hint.checked_sub(GRANULE + k * GRANULE),
                Some(hint + GRANULE + k * GRANULE),
            ] {
                let Some(hint) = hint else { continue };
                // SAFETY: a fresh allocation at that address, or null.
                let base = unsafe {
                    VirtualAlloc(
                        hint as *const core::ffi::c_void,
                        SIZE,
                        MEM_COMMIT | MEM_RESERVE,
                        PAGE_EXECUTE_READWRITE,
                    )
                } as *mut u8;
                if !base.is_null() {
                    return Some(Page::fill(base));
                }
            }
        }
        None
    }

    fn alloc(hint: *const core::ffi::c_void) -> Option<Page> {
        // SAFETY: a fresh allocation, or null; the bytes are ours.
        let base = unsafe {
            VirtualAlloc(
                hint,
                SIZE,
                MEM_COMMIT | MEM_RESERVE,
                PAGE_EXECUTE_READWRITE,
            )
        } as *mut u8;
        if base.is_null() {
            return None;
        }
        Some(Page::fill(base))
    }

    fn fill(base: *mut u8) -> Page {
        let page = Page { base };
        // A trap fill makes an unexpected fall-through visible in a test.
        // SAFETY: the page is ours and writable.
        unsafe { ptr::write_bytes(base, 0xCC, SIZE) };
        page.flush(0, SIZE);
        page
    }

    pub fn base(&self) -> usize {
        self.base as usize
    }

    /// The runtime address of offset `at`.
    pub fn at(&self, at: usize) -> usize {
        self.base as usize + at
    }

    pub fn write(&self, at: usize, bytes: &[u8]) {
        assert!(at + bytes.len() <= SIZE, "write outside the test page");
        // SAFETY: inside the page, which is ours.
        unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), self.base.add(at), bytes.len()) };
        self.flush(at, bytes.len());
    }

    pub fn read(&self, at: usize, len: usize) -> Vec<u8> {
        assert!(at + len <= SIZE, "read outside the test page");
        // SAFETY: inside the page, which is ours.
        unsafe { std::slice::from_raw_parts(self.base.add(at), len).to_vec() }
    }

    /// Calls `int fn()` at `at`.
    pub fn call0(&self, at: usize) -> i32 {
        // SAFETY: the test wrote a function's bytes there.
        let f: extern "system" fn() -> i32 = unsafe { std::mem::transmute(self.base.add(at)) };
        f()
    }

    fn flush(&self, at: usize, len: usize) {
        // SAFETY: inside the page, which is ours.
        unsafe {
            FlushInstructionCache(GetCurrentProcess(), self.base.add(at) as *const _, len);
        }
    }
}

impl Drop for Page {
    fn drop(&mut self) {
        // SAFETY: the allocation was made by `new`, once.
        unsafe { VirtualFree(self.base as *mut _, 0, MEM_RELEASE) };
    }
}
