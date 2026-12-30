//! The functions the patched sites call, and the process-wide state they read
//! (addresses the installer verified against the image). Every refusal is a `STRICT STOP`; nothing falls back.

use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::refusal::{Refusal, Value, hex, stop, stop_with};
use enginehook_seam::stack::{describe, title_callers};
use enginehook_telemetry::count;

use super::decode::Entry;
use super::holder::{
    Alloc, BufferArgs, CompactArgs, Engine, View, buffer_factory, compact_factory,
};
use super::native::{self, Released};
use super::streamed::{StreamedEngine, views_build};
use super::record::{Record, Request};
use super::{DEVICE_MISSING, NOT_INSTALLED, SEAM_CREATE, SEAM_RELEASE};
use crate::device;

/// Engine functions the holder entries (and the write-end detour:
/// `list_open`) call, named by the site rows' `callee` field. The order is the
/// index into [`CALLEES`].
pub const CALLEE_NAMES: [&str; 18] = [
    "pre",
    "request_alloc",
    "descriptor_write",
    "free_failed",
    "update_b",
    "alloc_a",
    "alloc_b",
    "alloc_c",
    "is_bind_block",
    "slot_assign",
    "view_a",
    "view_b",
    "view_c",
    "va_record_alloc",
    "list_open",
    "format_bit_size",
    "view_pair",
    "view_pair_clear",
];

/// Indices of the streamed-content body's callees (`super::streamed`).
const FORMAT_BIT_SIZE: usize = 15;
const VIEW_PAIR: usize = 16;
const VIEW_PAIR_CLEAR: usize = 17;

/// Index of `list_open` in [`CALLEE_NAMES`] (the write-end detour's call).
pub const LIST_OPEN: usize = 14;

/// Index of a callee name.
pub fn callee_index(name: &str) -> Option<usize> {
    CALLEE_NAMES.iter().position(|n| *n == name)
}

/// Addresses of the callees (image base + the row's RVA), set by the installer
/// after every row verified.
pub static CALLEES: [AtomicUsize; CALLEE_NAMES.len()] =
    [const { AtomicUsize::new(0) }; CALLEE_NAMES.len()];
/// Address of the engine's slot-capacity word.
pub static SLOT_CAPACITY: AtomicUsize = AtomicUsize::new(0);
/// The engine's own release, set by the detour.
pub static ORIGINAL_RELEASE: AtomicUsize = AtomicUsize::new(0);

fn callee(index: usize) -> usize {
    let address = CALLEES[index].load(Ordering::Relaxed);
    if address == 0 {
        stop(SEAM_CREATE, NOT_INSTALLED);
    }
    address
}

fn slot_capacity() -> Result<u16, Refusal> {
    let address = SLOT_CAPACITY.load(Ordering::Relaxed);
    if address == 0 {
        return Err(NOT_INSTALLED);
    }
    // SAFETY: the installer set this to the image's slot-capacity word after
    // verifying the site table against the image.
    Ok(unsafe { (address as *const u16).read_unaligned() })
}

/// One create request, counted: `requests = applied + refused`.
fn counted_create(rec: *mut u8, req: *const u8, entry: Entry) -> bool {
    counted(rec, req, entry, std::ptr::null())
}

/// [`counted_create`] at `Entry::StreamedContent` over the asset's buffer
/// record `source` (null: the plain-pointer arm, a copy).
fn counted(rec: *mut u8, req: *const u8, entry: Entry, source: *const u8) -> bool {
    count!(super::CREATE_REQUESTS);
    let outcome = (|| -> Result<(), Refusal> {
        let owner = device::owner().ok_or(DEVICE_MISSING)?;
        let capacity = slot_capacity()?;
        // SAFETY: the engine's create call: a record it just filled and its
        // request (or null); `source` is the asset's live buffer record.
        unsafe {
            if source.is_null() {
                native::create(owner, rec, req, entry, capacity, &va_record_alloc)
            } else {
                native::create_over(owner, rec, req, source, capacity, &va_record_alloc)
            }
        }
    })();
    match outcome {
        Ok(()) => {
            count!(super::CREATE_APPLIED);
            true
        }
        Err(refusal) => {
            count!(super::CREATE_REFUSED);
            stop_create(refusal, rec, req, entry)
        }
    }
}

/// Request `+0x18`: the length the factories state for the `+0x10` block. Read for the stop only; the decode never
/// uses it.
const REQUEST_BLOCK_LEN: usize = 0x18;

/// The create stop with the record, the request, the decoded fields, the
/// request's `+0x10` block and its stated length (the memory report looks the
/// block up), and the two title frames above the factory funnels
/// (`returns_to`, then `caller`): the code that asked for the buffer.
#[cold]
#[inline(never)]
fn stop_create(refusal: Refusal, rec: *mut u8, req: *const u8, entry: Entry) -> ! {
    let [call, above] = title_callers();
    let frame = |pc: usize| if pc == 0 { "-".to_owned() } else { describe(pc) };
    let (call, above) = (frame(call), frame(above));
    // SAFETY: the engine's record (when not null) is readable for the decode's bytes.
    let record = (!rec.is_null()).then(|| unsafe { Record::read(rec) });
    let field = |f: fn(&Record) -> u64| hex(record.as_ref().map_or(0, f));
    // SAFETY: the engine's request (when not null) is readable for the decode's
    // bytes; every factory that fills `+0x10` also fills the qword after it.
    let (block, block_len) = if req.is_null() {
        (0, 0)
    } else {
        // SAFETY: `req` is not null here, and is readable as the comment above states.
        unsafe {
            let request = Request::read(req);
            let len = if request.block == 0 {
                0
            } else {
                req.add(REQUEST_BLOCK_LEN).cast::<u64>().read_unaligned()
            };
            (request.block, len)
        }
    };
    stop_with(
        SEAM_CREATE,
        refusal,
        &[
            ("rec", hex(rec as u64)),
            ("req", hex(req as u64)),
            ("entry", Value::Name(entry.name())),
            ("elem", field(|r| u64::from(r.elem_size))),
            ("count", field(|r| u64::from(r.count_word))),
            ("bind", field(|r| u64::from(r.bind))),
            ("flags", field(|r| u64::from(r.flags))),
            ("slot", field(|r| u64::from(r.slot))),
            ("block", hex(block)),
            ("block_len", hex(block_len)),
            ("returns_to", Value::Show(&call)),
            ("caller", Value::Show(&above)),
        ],
    )
}

pub extern "system" fn buffer_create(rec: *mut u8, req: *const u8) -> u8 {
    u8::from(counted_create(rec, req, Entry::Funnel))
}

/// The funnel call of the acceleration-structure allocator: the compacted-size
/// readback buffer.
pub extern "system" fn bvh_create(rec: *mut u8, req: *const u8) -> u8 {
    u8::from(counted_create(rec, req, Entry::Bvh))
}

/// A resource placement whose `+0x10` block is the loaded content.
pub extern "system" fn resource_content_create(rec: *mut u8, req: *const u8) -> u8 {
    u8::from(counted_create(rec, req, Entry::ResourceContent))
}

/// Replaces the generic CPU lock at its entry.
pub extern "system" fn buffer_lock(lockrec: *mut u8) -> u8 {
    count!(super::LOCK_REQUESTS);
    let outcome = (|| -> Result<crate::texture::lock::Locked, Refusal> {
        let owner = device::owner().ok_or(DEVICE_MISSING)?;
        // SAFETY: the engine's lock call passes its lock record.
        unsafe { native::lock(owner, lockrec) }
    })();
    match outcome {
        Ok(crate::texture::lock::Locked::Answered) => {
            count!(super::LOCK_APPLIED);
            1
        }
        // The engine's own lock failure: a readback staging before its first
        // copy completed (`texture::latest`), or a title copy still in flight
        // (`super::readback::lock_title_copy`).
        Ok(crate::texture::lock::Locked::Declined) => {
            count!(super::LOCK_DECLINED);
            0
        }
        Err(refusal) => {
            count!(super::LOCK_REFUSED);
            // SAFETY: the engine's lock record, as the lock itself read it.
            unsafe { super::lock_stop::stop_lock(device::owner(), refusal, lockrec) }
        }
    }
}

/// Books the retirement, then runs the engine's own release.
pub extern "system" fn buffer_release(release_rec: *const u64) {
    count!(super::RELEASE_REQUESTS);
    let outcome = (|| -> Result<Released, Refusal> {
        let owner = device::owner().ok_or(DEVICE_MISSING)?;
        // The book reads every engine queue's newest value itself.
        // SAFETY: the engine's release call passes its four-word record.
        unsafe { native::release(owner, release_rec) }
    })();
    match outcome {
        Ok(Released::Booked) => count!(super::RELEASE_APPLIED),
        Ok(Released::Nothing) => count!(super::RELEASE_SKIPPED),
        Err(refusal) => {
            count!(super::RELEASE_REFUSED);
            stop_release(refusal, release_rec)
        }
    }
    let original = ORIGINAL_RELEASE.load(Ordering::Acquire);
    if original == 0 {
        stop_release(NOT_INSTALLED, release_rec);
    }
    // SAFETY: the detour stored the address of the displaced entry plus the
    // rest of the function: the engine's own release, same signature.
    unsafe {
        let engine_release: extern "system" fn(*const u64) = std::mem::transmute(original);
        engine_release(release_rec);
    }
}

/// The release stop with the engine's record address, the two title frames
/// above the release funnel and the title chain from here.
#[cold]
#[inline(never)]
fn stop_release(refusal: Refusal, release_rec: *const u64) -> ! {
    let [call, above] = title_callers();
    let frame = |pc: usize| if pc == 0 { "-".to_owned() } else { describe(pc) };
    let (call, above) = (frame(call), frame(above));
    let chain = enginehook_seam::stack::title_chain_here(8);
    stop_with(
        SEAM_RELEASE,
        refusal,
        &[
            ("release_rec", hex(release_rec as u64)),
            ("returns_to", Value::Show(&call)),
            ("caller", Value::Show(&above)),
            ("title_frames", Value::Show(&chain)),
        ],
    )
}

/// The engine functions at their verified addresses.
pub(super) struct ImageEngine;

macro_rules! call {
    ($index:expr, fn($($ty:ty),*) $(-> $ret:ty)?, $($arg:expr),*) => {{
        let f: extern "system" fn($($ty),*) $(-> $ret)? =
            // SAFETY: the address is a verified row of the site table whose
            // signature is read from the engine's own call sites.
            unsafe { std::mem::transmute(callee($index)) };
        f($($arg),*)
    }};
}

/// Pops one record of the engine's placed descriptor range, 0 when the pool is
/// empty.
fn va_record_alloc() -> usize {
    let mut out: *mut u8 = std::ptr::null_mut();
    call!(13, fn(*mut *mut u8), &mut out);
    out as usize
}

impl Engine for ImageEngine {
    unsafe fn pre(&self, opt: *const u8) {
        call!(0, fn(*const u8), opt);
    }

    unsafe fn request_alloc(&self, out: *mut *mut u8, flags: u32) {
        call!(1, fn(*mut *mut u8, u32), out, flags);
    }

    unsafe fn descriptor_write(&self, rec: *mut u8, a1: u32, a2: u32, a3: u32, s: [u32; 4]) {
        call!(
            2,
            fn(*mut u8, u32, u32, u32, u32, u32, u32, u32),
            rec,
            a1,
            a2,
            a3,
            s[0],
            s[1],
            s[2],
            s[3]
        );
    }

    unsafe fn create(&self, rec: *mut u8, req: *const u8, entry: Entry) -> bool {
        counted_create(rec, req, entry)
    }

    unsafe fn create_over(&self, rec: *mut u8, req: *const u8, source_record: *const u8) -> bool {
        counted(rec, req, Entry::StreamedContent, source_record)
    }

    unsafe fn free_failed(&self, rec: *mut u8) {
        call!(3, fn(*mut u8), rec);
    }

    unsafe fn update_b(&self, view: *mut u8, rec: *mut u8, locals: *mut u32) {
        call!(4, fn(*mut u8, *mut u8, *mut u32), view, rec, locals);
    }

    unsafe fn alloc(&self, which: Alloc, out: *mut *mut u8, flags: u32) {
        let index = match which {
            Alloc::A => 5,
            Alloc::B => 6,
            Alloc::C => 7,
        };
        call!(index, fn(*mut *mut u8, u32), out, flags);
    }

    unsafe fn is_bind_block(&self, bind: u32) -> bool {
        call!(8, fn(u32) -> u8, bind) != 0
    }

    unsafe fn slot_assign(&self, rec: *mut u8, bind: u32) {
        call!(9, fn(*mut u8, u32, u32, u32), rec, 1, 1, bind);
    }

    unsafe fn view(&self, which: View, rec: *mut u8, locals: *mut u32) -> *mut u8 {
        match which {
            View::A => call!(10, fn(*mut u8, *mut u32, u32) -> *mut u8, rec, locals, 0),
            View::B => call!(11, fn(*mut u8, *mut u32) -> *mut u8, rec, locals),
            View::C => call!(12, fn(*mut u8, *mut u32) -> *mut u8, rec, locals),
        }
    }

    unsafe fn destroy(&self, obj: *mut u8) {
        // SAFETY: a live engine object whose first word is its vtable; slot 0
        // is the deleting destructor the engine's own failure path calls
        // (`mov rax,[r15]; mov edx,1; call [rax]`).
        unsafe {
            let vtable = obj.cast::<*const usize>().read();
            let destructor: extern "system" fn(*mut u8, u32) = std::mem::transmute(vtable.read());
            destructor(obj, 1);
        }
    }

    unsafe fn slot_capacity(&self) -> u16 {
        match slot_capacity() {
            Ok(capacity) => capacity,
            Err(refusal) => stop(SEAM_CREATE, refusal),
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub extern "system" fn holder_buffer_or(
    a1: u32,
    a2: u32,
    a3: u32,
    req: *const u8,
    flags: u32,
    s6: u32,
    s7: u32,
    s8: u32,
    opt: *const u8,
) -> *mut u8 {
    let args = BufferArgs {
        a1,
        a2,
        a3,
        req,
        flags,
        s6,
        s7,
        s8,
        opt,
    };
    // SAFETY: the engine's factory call, same arguments.
    unsafe { buffer_factory(&ImageEngine, &args, 0x80, Entry::Holder) }
}

#[allow(clippy::too_many_arguments)]
pub extern "system" fn holder_buffer(
    a1: u32,
    a2: u32,
    a3: u32,
    req: *const u8,
    flags: u32,
    s6: u32,
    s7: u32,
    s8: u32,
    opt: *const u8,
) -> *mut u8 {
    let args = BufferArgs {
        a1,
        a2,
        a3,
        req,
        flags,
        s6,
        s7,
        s8,
        opt,
    };
    // SAFETY: the engine's factory call, same arguments.
    unsafe { buffer_factory(&ImageEngine, &args, 0, Entry::Holder) }
}

/// Request `+0x10` is the table the caller just computed, copied once into a
/// GPU-only buffer.
#[allow(clippy::too_many_arguments)]
pub extern "system" fn caller_content_buffer(
    a1: u32,
    a2: u32,
    a3: u32,
    req: *const u8,
    flags: u32,
    s6: u32,
    s7: u32,
    s8: u32,
    opt: *const u8,
) -> *mut u8 {
    let args = BufferArgs {
        a1,
        a2,
        a3,
        req,
        flags,
        s6,
        s7,
        s8,
        opt,
    };
    // SAFETY: the engine's factory call, same arguments.
    unsafe { buffer_factory(&ImageEngine, &args, 0, Entry::CallerContent) }
}

/// Request `+0x10` is loaded content inside the resource, copied once into a
/// GPU-only buffer; the record keeps the block at `+0x18`.
#[allow(clippy::too_many_arguments)]
pub extern "system" fn resource_content_buffer(
    a1: u32,
    a2: u32,
    a3: u32,
    req: *const u8,
    flags: u32,
    s6: u32,
    s7: u32,
    s8: u32,
    opt: *const u8,
) -> *mut u8 {
    let args = BufferArgs { a1, a2, a3, req, flags, s6, s7, s8, opt };
    // SAFETY: the engine's factory call, same arguments.
    unsafe { buffer_factory(&ImageEngine, &args, 0, Entry::ResourceContent) }
}

impl StreamedEngine for ImageEngine {
    unsafe fn format_bit_size(&self, format: u8) -> u32 {
        call!(FORMAT_BIT_SIZE, fn(u8) -> u32, format)
    }

    unsafe fn view_pair(&self, pair: *mut u8, buffer: *mut u8) {
        call!(VIEW_PAIR, fn(*mut u8, *mut u8), pair, buffer);
    }

    unsafe fn view_pair_clear(&self, pair: *mut u8) {
        call!(VIEW_PAIR_CLEAR, fn(*mut u8), pair);
    }

    unsafe fn buffer_release(&self, buffer: *mut u8) {
        call!(0, fn(*mut u8), buffer);
    }
}

/// The body runs natively with the asset in hand (`super::streamed`).
pub extern "system" fn streamed_views_build(entry: *mut u8, key: u64, asset: *const u8) -> u8 {
    // SAFETY: the engine's call, same arguments.
    u8::from(unsafe { views_build(&ImageEngine, entry, key, asset) })
}

/// The light grid's cell index list, which the CPU writes every frame through
/// its lock: one persistently mapped GPU-upload buffer. The factory ORs `0x80`
/// into the flags.
#[allow(clippy::too_many_arguments)]
pub extern "system" fn cpu_written_buffer(
    a1: u32,
    a2: u32,
    a3: u32,
    req: *const u8,
    flags: u32,
    s6: u32,
    s7: u32,
    s8: u32,
    opt: *const u8,
) -> *mut u8 {
    let args = BufferArgs { a1, a2, a3, req, flags, s6, s7, s8, opt };
    // SAFETY: the engine's factory call, same arguments.
    unsafe { buffer_factory(&ImageEngine, &args, 0x80, Entry::CpuWritten) }
}

/// A GPU-only UAV buffer with a readback child (`super::readback`).
#[allow(clippy::too_many_arguments)]
pub extern "system" fn readback_slots_buffer(
    a1: u32,
    a2: u32,
    a3: u32,
    req: *const u8,
    flags: u32,
    s6: u32,
    s7: u32,
    s8: u32,
    opt: *const u8,
) -> *mut u8 {
    let args = BufferArgs { a1, a2, a3, req, flags, s6, s7, s8, opt };
    // SAFETY: the engine's factory call, same arguments.
    unsafe { buffer_factory(&ImageEngine, &args, 0x80, Entry::ReadbackSlots) }
}

pub extern "system" fn holder_compact(
    a1: u32,
    a2: u32,
    a3: u32,
    req: *const u8,
    flags: u32,
    s6: u32,
) -> *mut u8 {
    let args = CompactArgs {
        a1,
        a2,
        a3,
        req,
        flags,
        s6,
    };
    // SAFETY: the engine's factory call, same arguments.
    unsafe { compact_factory(&ImageEngine, &args) }
}
