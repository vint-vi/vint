//! `create/audio-cpu-buffers`: the CPU blocks of the audio engine's memory
//! (up to two) that the engine asks of the console allocation call.
//!
//! The only caller passes the constants 0xD00000 and 0, so live only the first
//! call runs; both are answered here with ordinary committed read-write memory.
//!
//! CPU-only: the protect is plain `PAGE_READWRITE`, none of the console GPU bits;
//! the engine carves the block into 64 KiB granules with a CPU byte map and hands
//! them to its own CPU sub-allocators, which zero them and write their headers.
//! The engine's shutdown releases the blocks with
//! `VirtualFree(base, 0, MEM_RELEASE)` through the import slot, two call sites
//! that come back to [`audio_free`].

use std::ffi::c_void;
use std::sync::Mutex;

use enginehook_contract::refusal::{Refusal, Value, hex, stop_with};
use enginehook_telemetry::count;
use windows_sys::Win32::System::Memory::{MEM_RELEASE, VirtualFree};

use super::{ENGINE_FLAGS, ENGINE_FREE_TYPE, ENGINE_PROTECT, ENGINE_TYPE};

/// The seam name of the site rows.
pub const SEAM_AUDIO: &str = "create/audio-cpu-buffers";

enginehook_telemetry::counters! {
    pub AUDIO_ALLOC = "cpu-alloc-sites/audio-alloc";
    pub AUDIO_FREE = "cpu-alloc-sites/audio-free";
}

/// The engine asks for at most two blocks per audio engine lifetime.
pub const MAX_BLOCKS: usize = 2;

const ADDRESS_HINT: Refusal = Refusal::new("audio-cpu-buffers-address-hint");
const UNEXPECTED_TYPE: Refusal = Refusal::new("audio-cpu-buffers-unexpected-type");
const UNEXPECTED_FLAGS: Refusal = Refusal::new("audio-cpu-buffers-unexpected-flags");
const UNEXPECTED_PROTECT: Refusal = Refusal::new("audio-cpu-buffers-unexpected-protect");
const ZERO_SIZE: Refusal = Refusal::new("audio-cpu-buffers-zero-size");
const TOO_MANY: Refusal = Refusal::new("audio-cpu-buffers-too-many");
const OS_REFUSED: Refusal = Refusal::new("audio-cpu-buffers-os-refused");
const UNEXPECTED_FREE: Refusal = Refusal::new("audio-cpu-buffers-unexpected-free");
const UNKNOWN_BASE: Refusal = Refusal::new("audio-cpu-buffers-unknown-base");
const OS_RELEASE_FAILED: Refusal = Refusal::new("audio-cpu-buffers-os-release-failed");

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Block {
    base: usize,
    size: usize,
}

/// The live blocks (audio engine init to shutdown).
static BLOCKS: Mutex<Vec<Block>> = Mutex::new(Vec::new());

fn blocks() -> std::sync::MutexGuard<'static, Vec<Block>> {
    BLOCKS.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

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

/// Commits and books one block. `Err` is the named refusal, nothing booked.
pub fn alloc(
    addr: usize,
    size: usize,
    type_: u32,
    flags: u32,
    protect: u32,
) -> Result<*mut c_void, Refusal> {
    let size = validate(addr, size, type_, flags, protect)?;
    let mut book = blocks();
    if book.len() >= MAX_BLOCKS {
        return Err(TOO_MANY);
    }
    let base = crate::cpu_heaps::os_alloc(size);
    if base.is_null() {
        return Err(OS_REFUSED);
    }
    book.push(Block { base: base as usize, size });
    count!(AUDIO_ALLOC, size);
    Ok(base)
}

/// Releases one block; forgotten only after the OS released it.
pub fn release(base: usize, size: usize, type_: u32) -> Result<(), Refusal> {
    if size != 0 || type_ != ENGINE_FREE_TYPE {
        return Err(UNEXPECTED_FREE);
    }
    let mut book = blocks();
    let Some(at) = book.iter().position(|block| block.base == base && base != 0) else {
        return Err(UNKNOWN_BASE);
    };
    // SAFETY: `base` is the allocation base this seam made and has not released.
    if unsafe { VirtualFree(base as *mut c_void, 0, MEM_RELEASE) } == 0 {
        return Err(OS_RELEASE_FAILED);
    }
    let _freed = book.swap_remove(at);
    count!(AUDIO_FREE, _freed.size);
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

pub extern "system" fn audio_alloc(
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
                "audio cpu buffer"
            );
            base
        }
        Err(refusal) => stop_with(
            SEAM_AUDIO,
            refusal,
            &[
                ("addr", hex(addr as u64)),
                ("size", Value::U(size as u64)),
                ("type", hex(u64::from(type_))),
                ("flags", hex(u64::from(flags))),
                ("protect", hex(u64::from(protect))),
            ],
        ),
    }
}

/// The release hook of both `VirtualFree(base, 0, MEM_RELEASE)` calls in an
/// engine function. Nonzero on success, as the engine's `int3` check expects.
pub extern "system" fn audio_free(base: usize, size: usize, type_: u32) -> i32 {
    match release(base, size, type_) {
        Ok(()) => 1,
        Err(refusal) => stop_with(
            SEAM_AUDIO,
            refusal,
            &[
                ("base", hex(base as u64)),
                ("size", Value::U(size as u64)),
                ("type", hex(u64::from(type_))),
            ],
        ),
    }
}
