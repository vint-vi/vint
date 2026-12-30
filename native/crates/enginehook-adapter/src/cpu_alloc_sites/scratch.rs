//! `create/streaming-scratch-heap`: the backing of the engine allocator.
//!
//! The arena carves its blocks from the console page pool, which the port does
//! not create, so the call is answered here with ordinary committed read-write
//! memory. The one release comes back to [`scratch_free`]. CPU-only: the block
//! is never aliased to a GPU address (not on this route).

use std::ffi::c_void;
use std::sync::Mutex;

use enginehook_contract::refusal::{Refusal, stop};
use enginehook_telemetry::count;
use windows_sys::Win32::System::Memory::{MEM_RELEASE, VirtualFree};

/// The seam name of the site rows.
pub const SEAM_SCRATCH: &str = "create/streaming-scratch-heap";

enginehook_telemetry::counters! {
    pub SCRATCH_ALLOC = "cpu-alloc-sites/scratch-alloc";
    pub SCRATCH_FREE = "cpu-alloc-sites/scratch-free";
}

/// The arena kind the engine passes at this site (`mov dl, 1`): a host block.
pub const ENGINE_KIND: u8 = 1;

const UNEXPECTED_KIND: Refusal = Refusal::new("streaming-scratch-heap-unexpected-kind");
const ZERO_SIZE: Refusal = Refusal::new("streaming-scratch-heap-zero-size");
const ALREADY_BOOKED: Refusal = Refusal::new("streaming-scratch-heap-already-booked");
const OS_REFUSED: Refusal = Refusal::new("streaming-scratch-heap-os-refused");
const UNKNOWN_BASE: Refusal = Refusal::new("streaming-scratch-heap-unknown-base");
const OS_RELEASE_FAILED: Refusal = Refusal::new("streaming-scratch-heap-os-release-failed");

#[derive(Clone, Copy)]
struct Block {
    base: usize,
    size: usize,
}

/// The one block handed out; boot, content reload and exit only.
static BLOCK: Mutex<Option<Block>> = Mutex::new(None);

fn block() -> std::sync::MutexGuard<'static, Option<Block>> {
    BLOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The one request shape: the size to commit.
pub fn validate(size: usize, kind: u8) -> Result<usize, Refusal> {
    if kind != ENGINE_KIND {
        return Err(UNEXPECTED_KIND);
    }
    if size == 0 {
        return Err(ZERO_SIZE);
    }
    Ok(size)
}

/// Commits and books the block. `Err` is the named refusal, nothing booked.
pub fn alloc(size: usize, kind: u8) -> Result<*mut c_void, Refusal> {
    let size = validate(size, kind)?;
    let mut book = block();
    if book.is_some() {
        return Err(ALREADY_BOOKED);
    }
    let base = crate::cpu_heaps::os_alloc(size);
    if base.is_null() {
        return Err(OS_REFUSED);
    }
    *book = Some(Block { base: base as usize, size });
    count!(SCRATCH_ALLOC, size);
    Ok(base)
}

/// Releases the block; forgotten only after the OS released it. A null base
/// is the engine's own no-op (the arena free returns on 0).
pub fn release(base: usize) -> Result<(), Refusal> {
    if base == 0 {
        return Ok(());
    }
    let mut book = block();
    let Some(Block { size: _freed, .. }) = book.filter(|entry| entry.base == base) else {
        return Err(UNKNOWN_BASE);
    };
    // SAFETY: `base` is the allocation base this seam made and has not released.
    if unsafe { VirtualFree(base as *mut c_void, 0, MEM_RELEASE) } == 0 {
        return Err(OS_RELEASE_FAILED);
    }
    count!(SCRATCH_FREE, _freed);
    *book = None;
    Ok(())
}

/// The bases of the live blocks.
pub fn bases() -> Vec<usize> {
    block().iter().map(|block| block.base).collect()
}

/// Bytes of the block currently booked.
pub fn booked_bytes() -> usize {
    block().map_or(0, |entry| entry.size)
}

pub extern "system" fn scratch_alloc(size: usize, kind: u8) -> *mut c_void {
    match alloc(size, kind) {
        Ok(base) => {
            tracing::info!(
                target: "enginehook::cpu_alloc_sites",
                size,
                base = format_args!("{:#x}", base as usize),
                "streaming scratch heap"
            );
            base
        }
        Err(refusal) => stop(SEAM_SCRATCH, refusal),
    }
}

/// The call-site hook of the arena free in an engine function.
pub extern "system" fn scratch_free(base: usize) {
    if let Err(refusal) = release(base) {
        stop(SEAM_SCRATCH, refusal)
    }
}
