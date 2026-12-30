//! Seam `create/file-handle-block`: the CPU block behind each buffered file
//! handle of the title is one native allocation per handle, made when the
//! title creates the handle and freed when it closes it.
//!
//! Decision: the handle create asks its fixed list of 16 blocks for one, and
//! the handle close gives it back. Both calls are redirected here; the title's
//! list is no longer taken from or given to, so the number of open handles is
//! bounded by host memory. The block is CPU-only: a 64 KiB read buffer
//! followed by the handle's fields, which the create fills right after the
//! call.
//!
//! Each block carries one word of ours in front of it, so a close of a block
//! this seam did not hand out (or handed out and already freed) is a named
//! refusal. No table, no lock: the title serializes both calls itself.

mod install;
#[cfg(test)]
mod tests;

use std::alloc::{Layout, alloc, dealloc};
use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::refusal::{Refusal, stop};
use enginehook_telemetry::count;

pub use install::{audit, install, install_table};

/// Seam of the buffered file handle's block.
pub const SEAM: &str = "create/file-handle-block";

enginehook_telemetry::counters! {
    pub TAKEN = "file-handles/blocks-taken";
    pub GIVEN = "file-handles/blocks-given";
}

const NOT_INSTALLED: Refusal = Refusal::new("file-handle-block-seam-not-installed");
const OTHER_LIST: Refusal = Refusal::new("file-handle-block-unexpected-list");
const OTHER_SIZE: Refusal = Refusal::new("file-handle-block-unexpected-size");
const OS_REFUSED: Refusal = Refusal::new("file-handle-block-os-refused");
const NULL_BLOCK: Refusal = Refusal::new("file-handle-block-release-null");
const UNKNOWN_BLOCK: Refusal = Refusal::new("file-handle-block-release-unknown");

/// Bytes of ours in front of each block: the state word, padded so the
/// block keeps the 16-byte alignment the title's list gave it.
const FRONT: usize = 16;
/// State word of a block the title holds.
const HELD: u64 = 0x454E_4746_4842_4C4B;
/// State word written just before a block is freed.
const FREED: u64 = 0x454E_4746_4844_4F4E;

/// The request both hooks expect, set by `install` from the verified rows
/// before any byte is patched.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Shape {
    /// Address of the title's list record (rcx of both calls).
    pub list: usize,
    /// Bytes of one block (edx of the take call).
    pub size: usize,
}

static LIST: AtomicUsize = AtomicUsize::new(0);
static SIZE: AtomicUsize = AtomicUsize::new(0);

pub(super) fn set_shape(shape: Shape) {
    SIZE.store(shape.size, Ordering::Release);
    LIST.store(shape.list, Ordering::Release);
}

fn shape() -> Result<Shape, Refusal> {
    let list = LIST.load(Ordering::Acquire);
    let size = SIZE.load(Ordering::Acquire);
    if list == 0 || size == 0 { Err(NOT_INSTALLED) } else { Ok(Shape { list, size }) }
}

fn layout(size: usize) -> Result<Layout, Refusal> {
    Layout::from_size_align(size.checked_add(FRONT).ok_or(OTHER_SIZE)?, FRONT).map_err(|_| OTHER_SIZE)
}

/// One block for a handle the title is creating: `size` bytes of native CPU
/// memory, uninitialized like a block of the title's list (the create writes
/// the fields; the buffer is filled by reads). `Err` allocates nothing.
pub fn take(expected: Shape, list: usize, size: usize) -> Result<*mut u8, Refusal> {
    if list != expected.list {
        return Err(OTHER_LIST);
    }
    if size != expected.size {
        return Err(OTHER_SIZE);
    }
    let layout = layout(size)?;
    // SAFETY: a non-zero size.
    let base = unsafe { alloc(layout) };
    if base.is_null() {
        return Err(OS_REFUSED);
    }
    // SAFETY: the first word of the allocation just made (16-aligned).
    unsafe { base.cast::<u64>().write(HELD) };
    count!(TAKEN, size);
    // SAFETY: inside the allocation.
    Ok(unsafe { base.add(FRONT) })
}

/// Frees the block of a handle the title closed. `Err` frees nothing.
///
/// # Safety
/// `block` is null or a pointer [`take`] returned for `expected`, with no
/// other user (the title's close is its last one).
pub unsafe fn give(expected: Shape, list: usize, block: *mut u8) -> Result<(), Refusal> {
    if list != expected.list {
        return Err(OTHER_LIST);
    }
    if block.is_null() {
        return Err(NULL_BLOCK);
    }
    let layout = layout(expected.size)?;
    // SAFETY: by this function's contract the word in front is ours.
    let base = unsafe { block.sub(FRONT) };
    let state = base.cast::<u64>();
    // SAFETY: as above.
    if unsafe { state.read() } != HELD {
        return Err(UNKNOWN_BLOCK);
    }
    // SAFETY: the allocation `take` made with this layout, freed once (the
    // state word refuses a second close while the memory is still mapped).
    unsafe {
        state.write(FREED);
        dealloc(base, layout);
    }
    count!(GIVEN, expected.size);
    Ok(())
}

/// The call-site hook of the handle create: `(list, size)` → the block.
pub extern "system" fn take_block(list: usize, size: usize) -> *mut u8 {
    match shape().and_then(|expected| take(expected, list, size)) {
        Ok(block) => block,
        Err(refusal) => stop(SEAM, refusal),
    }
}

/// The call-site hook of the handle close: `(list, block)`. The title does
/// not read the result.
pub extern "system" fn give_block(list: usize, block: *mut u8) -> u64 {
    // SAFETY: the block the title's handle close passes: the one its create
    // received from `take_block`; anything else is refused by the state word.
    match shape().and_then(|expected| unsafe { give(expected, list, block) }) {
        Ok(()) => 0,
        Err(refusal) => stop(SEAM, refusal),
    }
}
