//! `create/arena-cpu-buffer`: the CPU blocks the engine asks of the DStorage
//! arena through its book-keeping pair.
//!
//! The engine looks the address up and gives the block back with the booked
//! size and class. Its users keep a downloaded texture's file and decoded
//! pixels, a serialized record or a CPU-drawn image in it: the CPU writes and
//! reads the bytes. The arena carves from the console page pool the port does
//! not create; both calls are answered here with ordinary committed read-write
//! memory, and the engine's table stays as it is.
//!
//! The class only told the console which page protection to use; ordinary
//! memory has one. A texture the engine then creates over such a block is the
//! texture create's decision, not this seam's.

use std::ffi::c_void;
use std::sync::Mutex;

use enginehook_contract::refusal::{Refusal, Value, hex, stop_with};
use enginehook_telemetry::count;
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
};

/// The seam name of the site rows.
pub const SEAM_ARENA: &str = "create/arena-cpu-buffer";

enginehook_telemetry::counters! {
    pub ARENA_ALLOC = "cpu-alloc-sites/arena-buffer-alloc";
    pub ARENA_FREE = "cpu-alloc-sites/arena-buffer-free";
}

const UNEXPECTED_CLASS: Refusal = Refusal::new("arena-cpu-buffer-unexpected-class");
const OS_REFUSED: Refusal = Refusal::new("arena-cpu-buffer-os-refused");
const UNKNOWN_BASE: Refusal = Refusal::new("arena-cpu-buffer-unknown-base");
const SHAPE_MISMATCH: Refusal = Refusal::new("arena-cpu-buffer-shape-mismatch");
const OS_RELEASE_FAILED: Refusal = Refusal::new("arena-cpu-buffer-os-release-failed");

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Block {
    base: usize,
    size: usize,
    class: u8,
}

/// The live blocks: a handful (one or two per downloaded texture).
static BLOCKS: Mutex<Vec<Block>> = Mutex::new(Vec::new());

fn blocks() -> std::sync::MutexGuard<'static, Vec<Block>> {
    BLOCKS.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Both sites write only the low byte of the class register (`setz`): the
/// rest is whatever the register held.
fn class_of(raw: u32) -> Result<u8, Refusal> {
    match raw as u8 {
        class @ (0 | 1) => Ok(class),
        _ => Err(UNEXPECTED_CLASS),
    }
}

/// Commits and books one block (64 KiB aligned, as the arena's large
/// blocks). A size of 0 gets an address with no usable byte, as the arena
/// answers it. `Err` is the named refusal, nothing booked.
pub fn alloc(size: usize, class: u32) -> Result<*mut c_void, Refusal> {
    let class = class_of(class)?;
    // SAFETY: a fresh allocation in this process.
    let base = unsafe {
        VirtualAlloc(std::ptr::null(), size.max(1), MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE)
    };
    if base.is_null() {
        return Err(OS_REFUSED);
    }
    blocks().push(Block { base: base as usize, size, class });
    count!(ARENA_ALLOC, size);
    Ok(base)
}

/// Whether a booked block starts at `base` (the memory report's name).
pub fn holds(base: usize) -> bool {
    blocks().iter().any(|block| block.base == base)
}

/// Releases one block; forgotten only after the OS released it. The engine
/// returns on a null address before the call.
pub fn release(base: usize, size: usize, class: u32) -> Result<(), Refusal> {
    let class = class_of(class)?;
    let mut book = blocks();
    let Some(at) = book.iter().position(|block| block.base == base) else {
        return Err(UNKNOWN_BASE);
    };
    if (book[at].size, book[at].class) != (size, class) {
        return Err(SHAPE_MISMATCH);
    }
    // SAFETY: `base` is the allocation base this seam made and has not released.
    if unsafe { VirtualFree(base as *mut c_void, 0, MEM_RELEASE) } == 0 {
        return Err(OS_RELEASE_FAILED);
    }
    book.swap_remove(at);
    count!(ARENA_FREE, size);
    Ok(())
}

/// Bytes currently booked.
pub fn booked_bytes() -> usize {
    blocks().iter().map(|block| block.size).sum()
}

pub extern "system" fn arena_alloc(size: usize, class: u32) -> *mut c_void {
    alloc(size, class).unwrap_or_else(|refusal| {
        stop_with(
            SEAM_ARENA,
            refusal,
            &[("size", Value::U(size as u64)), ("class", Value::U(u64::from(class as u8)))],
        )
    })
}

pub extern "system" fn arena_free(base: usize, size: usize, class: u32) {
    if let Err(refusal) = release(base, size, class) {
        stop_with(
            SEAM_ARENA,
            refusal,
            &[
                ("base", hex(base as u64)),
                ("size", Value::U(size as u64)),
                ("class", Value::U(u64::from(class as u8))),
            ],
        )
    }
}
