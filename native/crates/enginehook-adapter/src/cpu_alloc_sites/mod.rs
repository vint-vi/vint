//! The title's console allocation call sites reached at boot that no other
//! seam owns, each answered with native CPU memory.
//!
//! - `create/streaming-cpu-heap`: the second CRT static initializer asks for a
//!   20 MiB CPU heap with a console allocation call and builds the engine's
//!   own heap object over it. The call site goes to [`heap_alloc`], which
//!   checks the one shape the engine uses and answers with ordinary committed
//!   read-write memory; the engine's exit-time release goes to [`heap_free`].
//!   One allocation, booked here only to serve that release.
//! - `create/streaming-physical-pages`: the streaming pool's console
//!   physical-page table (reached from the graphics streaming boot) is not
//!   allocated: its call is skipped. The engine discards the call's result;
//!   the table's only reader is the page-in, which the port does not run (it
//!   would stop at its own console allocation first).
//! - `create/streaming-scratch-heap`: the 900 MiB host block behind the
//!   graphics object allocator, asked of the DStorage arena (page-pool backed)
//!   at boot; see [`scratch`].
//! - `create/fxdb-file-buffer`: the CPU buffer the shader effect database
//!   loader reads its file into, asked of the same arena; see [`fxdb`].
//! - `create/arena-cpu-buffer`: the blocks the engine asks of the same arena
//!   through its book-keeping pair (downloaded textures, serialized records);
//!   see [`arena_buffer`].
//!
//! - `create/audio-cpu-buffers`: the audio engine's CPU blocks, asked with
//!   the same console call shape as the heap; see [`audio`].
//!
//! Every other shape is a named refusal and `STRICT STOP`; no fallback.

pub mod arena_buffer;
pub mod audio;
pub mod fxdb;
mod install;
pub mod scratch;
#[cfg(test)]
mod tests;

use std::ffi::c_void;
use std::sync::Mutex;

use enginehook_contract::refusal::{Refusal, stop};
use enginehook_telemetry::count;
use windows_sys::Win32::System::Memory::{MEM_RELEASE, VirtualFree};

pub use install::{audit, install, install_table};

/// The CPU heap of the streaming static initializer.
pub const SEAM_HEAP: &str = "create/streaming-cpu-heap";
/// The streaming pool's console physical-page table: not allocated.
pub const SEAM_PAGES: &str = "create/streaming-physical-pages";

enginehook_telemetry::counters! {
    pub HEAP_ALLOC = "cpu-alloc-sites/heap-alloc";
    pub HEAP_FREE = "cpu-alloc-sites/heap-free";
}

/// The allocation type the engine passes: console large/physical pages with
/// `MEM_COMMIT | MEM_RESERVE` (0x20000000 | 0x400000 | 0x3000).
pub const ENGINE_TYPE: u32 = 0x2040_3000;
/// The engine's 4th argument at the heap site.
pub const ENGINE_FLAGS: u32 = 0x181;
/// The protect value: plain `PAGE_READWRITE`, no console GPU or
/// write-combine bit.
pub const ENGINE_PROTECT: u32 = 0x4;
/// What the exit-time release passes as the free type: `MEM_RELEASE`.
pub const ENGINE_FREE_TYPE: u32 = 0x8000;

const ADDRESS_HINT: Refusal = Refusal::new("streaming-cpu-heap-address-hint");
const UNEXPECTED_TYPE: Refusal = Refusal::new("streaming-cpu-heap-unexpected-type");
const UNEXPECTED_FLAGS: Refusal = Refusal::new("streaming-cpu-heap-unexpected-flags");
const UNEXPECTED_PROTECT: Refusal = Refusal::new("streaming-cpu-heap-unexpected-protect");
const ZERO_SIZE: Refusal = Refusal::new("streaming-cpu-heap-zero-size");
const ALREADY_BOOKED: Refusal = Refusal::new("streaming-cpu-heap-already-booked");
const OS_REFUSED: Refusal = Refusal::new("streaming-cpu-heap-os-refused");
const UNEXPECTED_FREE: Refusal = Refusal::new("streaming-cpu-heap-unexpected-free");
const UNKNOWN_BASE: Refusal = Refusal::new("streaming-cpu-heap-unknown-base");
const OS_RELEASE_FAILED: Refusal = Refusal::new("streaming-cpu-heap-os-release-failed");

/// The one request shape, decoded once: the size to commit.
pub fn validate(
    addr: usize,
    size: usize,
    type_: u32,
    flags: u32,
    protect: u32,
) -> Result<usize, Refusal> {
    if addr != 0 {
        return Err(ADDRESS_HINT);
    }
    if type_ != ENGINE_TYPE {
        return Err(UNEXPECTED_TYPE);
    }
    if flags != ENGINE_FLAGS {
        return Err(UNEXPECTED_FLAGS);
    }
    if protect != ENGINE_PROTECT {
        return Err(UNEXPECTED_PROTECT);
    }
    if size == 0 {
        return Err(ZERO_SIZE);
    }
    Ok(size)
}

/// The shape of the release request.
pub fn validate_free(size: usize, type_: u32) -> Result<(), Refusal> {
    if size != 0 || type_ != ENGINE_FREE_TYPE {
        return Err(UNEXPECTED_FREE);
    }
    Ok(())
}

#[derive(Clone, Copy)]
struct Heap {
    base: usize,
    size: usize,
}

/// The one heap this seam handed out. Boot and exit only.
static HEAP: Mutex<Option<Heap>> = Mutex::new(None);

fn heap() -> std::sync::MutexGuard<'static, Option<Heap>> {
    HEAP.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Commits and books the heap. `Err` is the named refusal, nothing booked.
pub fn alloc(
    addr: usize,
    size: usize,
    type_: u32,
    flags: u32,
    protect: u32,
) -> Result<*mut c_void, Refusal> {
    let size = validate(addr, size, type_, flags, protect)?;
    let mut book = heap();
    if book.is_some() {
        return Err(ALREADY_BOOKED);
    }
    let base = crate::cpu_heaps::os_alloc(size);
    if base.is_null() {
        return Err(OS_REFUSED);
    }
    *book = Some(Heap {
        base: base as usize,
        size,
    });
    count!(HEAP_ALLOC, size);
    Ok(base)
}

/// Releases the heap this seam allocated; forgotten only after the OS
/// released it.
pub fn release(base: usize, size: usize, type_: u32) -> Result<(), Refusal> {
    validate_free(size, type_)?;
    let mut book = heap();
    let Some(Heap { size: _freed, .. }) = book.filter(|entry| entry.base == base && base != 0)
    else {
        return Err(UNKNOWN_BASE);
    };
    // SAFETY: `base` is the allocation base this seam made and has not released.
    if unsafe { VirtualFree(base as *mut c_void, 0, MEM_RELEASE) } == 0 {
        return Err(OS_RELEASE_FAILED);
    }
    count!(HEAP_FREE, _freed);
    *book = None;
    Ok(())
}

/// The live blocks of the title's own `VirtualAlloc` sites that no other
/// layout names, by base (the memory walk names them).
pub fn named_blocks() -> Vec<(usize, &'static str)> {
    let named = |bases: Vec<usize>, name| bases.into_iter().map(move |base| (base, name));
    let heap = heap().iter().map(|heap| heap.base).collect();
    named(heap, "title streaming heap")
        .chain(named(audio::bases(), "title audio blocks"))
        .chain(named(fxdb::bases(), "title effect file buffers"))
        .chain(named(scratch::bases(), "title scratch block"))
        .collect()
}

/// Bytes of the heap currently booked.
pub fn booked_bytes() -> usize {
    heap().map_or(0, |entry| entry.size)
}

/// The call-site hook of the heap site: the engine's
/// `(lpAddress, size, type, flags, protect)` call answered natively.
pub extern "system" fn heap_alloc(
    addr: usize,
    size: usize,
    type_: u32,
    flags: u32,
    protect: u32,
) -> *mut c_void {
    match alloc(addr, size, type_, flags, protect) {
        Ok(base) => {
            tracing::info!(
                target: "enginehook::cpu_alloc_sites",
                size,
                base = format_args!("{:#x}", base as usize),
                "streaming cpu heap"
            );
            base
        }
        Err(refusal) => stop(SEAM_HEAP, refusal),
    }
}

/// The exit-time release hook: `(base, 0, MEM_RELEASE)`. Nonzero on
/// success, as the engine's `int3` check expects.
pub extern "system" fn heap_free(base: usize, size: usize, type_: u32) -> i32 {
    match release(base, size, type_) {
        Ok(()) => 1,
        Err(refusal) => stop(SEAM_HEAP, refusal),
    }
}
