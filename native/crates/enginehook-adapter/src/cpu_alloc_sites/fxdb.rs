//! `create/fxdb-file-buffer`: the CPU buffer the shader effect database
//! loader reads its file into.
//!
//! `{+0 heap flag, +8 size, +0x10 pointer}`. With the flag set the buffer
//! comes from the engine's general CPU allocator; with it clear it is asked of
//! the DStorage arena as one class-A block, which carves from the console page
//! pool the port does not create. That call is answered here with ordinary
//! committed read-write memory.
//!
//! CPU-only: the file stream reads into it (stream slot 0x50), the loader
//! parses it on the CPU, and the same function releases it before it returns:
//! nothing outlives the load. That call comes back to [`fxdb_free`].

use std::ffi::c_void;
use std::sync::Mutex;

use enginehook_contract::refusal::{Refusal, Value, hex, stop_with};
use enginehook_telemetry::count;
use windows_sys::Win32::System::Memory::{MEM_RELEASE, VirtualFree};

/// The seam name of the site rows.
pub const SEAM_FXDB: &str = "create/fxdb-file-buffer";

enginehook_telemetry::counters! {
    pub FXDB_ALLOC = "cpu-alloc-sites/fxdb-alloc";
    pub FXDB_FREE = "cpu-alloc-sites/fxdb-free";
}

/// The arena class the holder asks for at both sites (`xor edx, edx` /
/// `xor r8d, r8d`): class A, the CPU block.
pub const ENGINE_CLASS: u32 = 0;

const UNEXPECTED_CLASS: Refusal = Refusal::new("fxdb-file-buffer-unexpected-class");
const ZERO_SIZE: Refusal = Refusal::new("fxdb-file-buffer-zero-size");
const OS_REFUSED: Refusal = Refusal::new("fxdb-file-buffer-os-refused");
const UNKNOWN_BASE: Refusal = Refusal::new("fxdb-file-buffer-unknown-base");
const SIZE_MISMATCH: Refusal = Refusal::new("fxdb-file-buffer-size-mismatch");
const OS_RELEASE_FAILED: Refusal = Refusal::new("fxdb-file-buffer-os-release-failed");

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Block {
    base: usize,
    size: usize,
}

/// The live buffers (one per load in flight; boot and content reload only).
static BLOCKS: Mutex<Vec<Block>> = Mutex::new(Vec::new());

fn blocks() -> std::sync::MutexGuard<'static, Vec<Block>> {
    BLOCKS.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Commits and books one buffer. `Err` is the named refusal, nothing booked.
pub fn alloc(size: usize, class: u32) -> Result<*mut c_void, Refusal> {
    if class != ENGINE_CLASS {
        return Err(UNEXPECTED_CLASS);
    }
    if size == 0 {
        return Err(ZERO_SIZE);
    }
    let base = crate::cpu_heaps::os_alloc(size);
    if base.is_null() {
        return Err(OS_REFUSED);
    }
    blocks().push(Block { base: base as usize, size });
    count!(FXDB_ALLOC, size);
    Ok(base)
}

/// Releases one buffer; forgotten only after the OS released it. The holder
/// never calls the free with a null pointer (it tests `+0x10` first).
pub fn release(base: usize, size: usize, class: u32) -> Result<(), Refusal> {
    if class != ENGINE_CLASS {
        return Err(UNEXPECTED_CLASS);
    }
    let mut book = blocks();
    let Some(at) = book.iter().position(|block| block.base == base) else {
        return Err(UNKNOWN_BASE);
    };
    if book[at].size != size {
        return Err(SIZE_MISMATCH);
    }
    // SAFETY: `base` is the allocation base this seam made and has not released.
    if unsafe { VirtualFree(base as *mut c_void, 0, MEM_RELEASE) } == 0 {
        return Err(OS_RELEASE_FAILED);
    }
    book.swap_remove(at);
    count!(FXDB_FREE, size);
    Ok(())
}

/// The bases of the live blocks.
pub fn bases() -> Vec<usize> {
    blocks().iter().map(|block| block.base).collect()
}

/// Bytes currently booked.
pub fn booked_bytes() -> usize {
    blocks().iter().map(|block| block.size).sum()
}

pub extern "system" fn fxdb_alloc(size: usize, class: u32) -> *mut c_void {
    alloc(size, class).unwrap_or_else(|refusal| {
        stop_with(SEAM_FXDB, refusal, &[("size", Value::U(size as u64)), ("class", Value::U(u64::from(class)))])
    })
}

pub extern "system" fn fxdb_free(base: usize, size: usize, class: u32) {
    if let Err(refusal) = release(base, size, class) {
        stop_with(
            SEAM_FXDB,
            refusal,
            &[("base", hex(base as u64)), ("size", Value::U(size as u64)), ("class", Value::U(u64::from(class)))],
        )
    }
}
