//! The streamed-content buffer.
//!
//! The engine builds an R16_UINT buffer from the content of a streamed asset
//! (`+0x18` a pointer, `+0x28` the length). With a buffer record, its content
//! is that record's `+0x18` block, which the asset's own create already put in
//! a GPU-only buffer: the second buffer is a **view** of the first
//! (`Engine::create_over`), never a second copy. The asset is the function's
//! third argument; the factory call inside it no longer has it, so the body
//! runs here, the same engine functions in the same order with the same
//! arguments, and the funnel call is the native create.
//!
//! Without a buffer record (`[asset+0x10] == 0`) the content is the plain
//! pointer `[asset+0x18]`: no GPU buffer holds it yet, so the create copies
//! it once (`Engine::create`, `Entry::StreamedContent`).

use std::sync::atomic::{AtomicU32, Ordering};

use super::decode::Entry;
use super::holder::{BufferArgs, Engine, buffer_factory, buffer_factory_over};

/// Asset fields the body reads.
pub mod asset_off {
    /// The asset's buffer record (or 0).
    pub const RECORD: usize = 0x10;
    /// The plain content pointer, used when there is no record.
    pub const POINTER: usize = 0x18;
    /// The content length in bytes (u32).
    pub const LENGTH: usize = 0x28;
}

/// Cache entry fields the body writes (`rsi` = entry).
pub mod entry_off {
    /// The element key, 0 when the build failed.
    pub const KEY: usize = 0x00;
    /// The ready flag, exchanged atomically (`xchg [rsi+8]`).
    pub const READY: usize = 0x08;
    /// The created buffer record.
    pub const BUFFER: usize = 0x10;
    /// The view pair (two view records and a flag byte at `+0x14`).
    pub const PAIR: usize = 0x18;
    /// The second view of the pair.
    pub const PAIR_SECOND: usize = 0x20;
}

/// The buffer's format (DXGI R16_UINT), passed to the bit-size lookup and
/// to the factory (stack slot 8).
pub const FORMAT_R16_UINT: u8 = 57;
/// The factory's bind argument (stack slot 5).
pub const BIND: u32 = 0x88;
/// The factory's stack slot 7.
pub const SLOT7: u32 = 0xFF;
/// The factory ORs 0x80 into the flags (`super::holder`).
pub const FACTORY_OR: u32 = 0x80;
/// The request the body builds on its stack (`rsp+0x50`, 0x25 bytes used).
pub const REQUEST_LEN: usize = 0x28;
/// Request `+0x18`: the stated length of the `+0x10` block.
const REQUEST_BLOCK_LEN: usize = 0x18;

/// The engine functions the body calls besides the factory's.
///
/// # Safety (implementors)
/// As [`Engine`]: each call is the engine function with exactly these
/// arguments.
pub trait StreamedEngine: Engine {
    unsafe fn format_bit_size(&self, format: u8) -> u32;
    unsafe fn view_pair(&self, pair: *mut u8, buffer: *mut u8);
    /// Releases and clears the view pair.
    unsafe fn view_pair_clear(&self, pair: *mut u8);
    /// The engine's release of the buffer record (the factory's pre-step function,
    /// `Engine::pre`).
    unsafe fn buffer_release(&self, buffer: *mut u8);
}

/// The request block of the body: `(request, source_record)`; `None` when the
/// asset has neither a record nor a pointer.
///
/// # Safety
/// `asset` is readable through `+0x2C`; a non-zero record is readable
/// through `+0x20`.
pub unsafe fn request_of(asset: *const u8) -> Option<([u64; REQUEST_LEN / 8], *const u8)> {
    // SAFETY: by this function's contract.
    unsafe {
        let len = u64::from(asset.add(asset_off::LENGTH).cast::<u32>().read_unaligned());
        let record = asset.add(asset_off::RECORD).cast::<*const u8>().read_unaligned();
        let mut request = [0u64; REQUEST_LEN / 8];
        if !record.is_null() {
            // `{0, 0, +0x10 = [record+0x18], +0x18 = len}`.
            request[2] = record.add(super::record::off::BACKING).cast::<u64>().read_unaligned();
            request[REQUEST_BLOCK_LEN / 8] = len;
            return Some((request, record));
        }
        let pointer = asset.add(asset_off::POINTER).cast::<u64>().read_unaligned();
        if pointer == 0 {
            return None;
        }
        // `{+0x00 = pointer, +0x08 = len, 0, 0}`.
        request[0] = pointer;
        request[1] = len;
        Some((request, std::ptr::null()))
    }
}

/// `ecx = len >> 1`, `edx = bits >> 3`, `r8d = 0`, `r9 = request`, slots
/// `0x88, 0, 0xFF, 57, 0`.
pub fn factory_args(len: u32, bits: u32, request: *const u8) -> BufferArgs {
    BufferArgs {
        a1: len >> 1,
        a2: bits >> 3,
        a3: 0,
        req: request,
        flags: BIND,
        s6: 0,
        s7: SLOT7,
        s8: u32::from(FORMAT_R16_UINT),
        opt: std::ptr::null(),
    }
}

/// Writes the failed state: `[entry] = 0`, `xchg [entry+8], 0`, then
/// `[entry+0x10] = 0` after the caller's own steps.
///
/// # Safety
/// `entry` is a writable cache entry.
unsafe fn ready(entry: *mut u8, value: u32) {
    // SAFETY: by this function's contract; the engine's `xchg` on an aligned
    // dword (entries are 0x30-byte aligned slots).
    unsafe { AtomicU32::from_ptr(entry.add(entry_off::READY).cast::<u32>()).swap(value, Ordering::SeqCst) };
}

/// Returns whether the entry now holds the buffer and both views.
///
/// # Safety
/// The engine's call: `entry` is a writable cache entry of 0x30 bytes,
/// `asset` a readable placed asset (see [`request_of`]).
pub unsafe fn views_build<E: StreamedEngine>(engine: &E, entry: *mut u8, key: u64, asset: *const u8) -> bool {
    // SAFETY: by this function's contract.
    unsafe {
        let Some((request, source_record)) = request_of(asset) else {
            return false;
        };
        let len = asset.add(asset_off::LENGTH).cast::<u32>().read_unaligned();
        let bits = engine.format_bit_size(FORMAT_R16_UINT);
        let args = factory_args(len, bits, request.as_ptr().cast::<u8>());
        let buffer = if source_record.is_null() {
            buffer_factory(engine, &args, FACTORY_OR, Entry::StreamedContent)
        } else {
            buffer_factory_over(engine, &args, FACTORY_OR, source_record)
        };
        let put = |at: usize, value: u64| entry.add(at).cast::<u64>().write_unaligned(value);
        put(entry_off::BUFFER, buffer as u64);
        let pair = entry.add(entry_off::PAIR);
        if buffer.is_null() {
            put(entry_off::KEY, 0);
            ready(entry, 0);
            engine.view_pair_clear(pair);
            put(entry_off::BUFFER, 0);
            return false;
        }
        engine.view_pair(pair, buffer);
        let get = |at: usize| entry.add(at).cast::<u64>().read_unaligned();
        if get(entry_off::PAIR) == 0 || get(entry_off::PAIR_SECOND) == 0 {
            engine.view_pair_clear(pair);
            engine.buffer_release(get(entry_off::BUFFER) as *mut u8);
            put(entry_off::KEY, 0);
            ready(entry, 0);
            put(entry_off::BUFFER, 0);
            return false;
        }
        put(entry_off::KEY, key);
        ready(entry, 1);
        true
    }
}
