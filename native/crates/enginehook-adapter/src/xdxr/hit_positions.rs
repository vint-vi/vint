//! What a ray-tracing program needs to read a hit's triangle and the title's
//! geometry record does not say.
//!
//! - **Decision**: two places of the title, both before any ray is traced. The
//!   engine creates the two float3 position buffers geometries share, once:
//!   the deformed positions and the strand positions. Its calls of the view
//!   creation, right after each buffer is stored, come here.
//! - **Object**: the two buffers' slots in the identity heap, and the first
//!   vertex of a strand geometry.
//! - **Allocation**: none. The slots are two words behind the view words
//!   (`enginehook_d3d12::descriptor::view_word::PositionBuffer`); the first
//!   vertex goes to the strand record's `+28`, which the title leaves 0 there
//!   and no program reads for a strand.
//! - **Completion**: the words are written before the title can record a
//!   trace; the record is the title's own, copied to the GPU after the arm.
//! - **Failure**: [`POSITION_SLOT`], [`STRAND_FLAGS`], [`PRIMITIVE_FLAGS`]:
//!   each a `STRICT STOP`. The programs read a record by its flag word, so a
//!   word the title was not seen writing stops here, on the CPU, instead of
//!   being read as something else on the GPU.

use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::refusal::{Refusal, hex, stop_with};
use enginehook_d3d12::descriptor::identity;
use enginehook_d3d12::descriptor::view_word::PositionBuffer;
use enginehook_d3d12::acceleration::hit_record as record;
use enginehook_telemetry::count;

use super::SEAM;

enginehook_telemetry::counters! {
    // Strand records given their first vertex, and records of primitives,
    // whose hits keep no normal (written records, not hits).
    pub STRAND_RECORDS = "xdxr/strand-records";
    pub PRIMITIVE_RECORDS = "xdxr/primitive-records";
}

/// A shared position buffer without a descriptor in the identity heap.
pub const POSITION_SLOT: Refusal = Refusal::new("xdxr-hit-position-slot");
/// A strand record of another flag word than the engine's.
pub const STRAND_FLAGS: Refusal = Refusal::new("xdxr-hit-strand-flags");
/// A primitive record of another flag word than the engine's three.
pub const PRIMITIVE_FLAGS: Refusal = Refusal::new("xdxr-hit-primitive-flags");

/// The writer ORs this into a record's flags for a two-sided object.
const OBJECT_BIT: u32 = 4;
/// A buffer record's view, and the view's descriptor address.
const BUFFER_VIEW: usize = 0x28;
const VIEW_DESCRIPTOR: usize = 0x18;

/// The title addresses the hooks need, set by the install before any patch.
static VIEW_CREATE: AtomicUsize = AtomicUsize::new(0);
static RECORD_WORD: AtomicUsize = AtomicUsize::new(0);
static STRAND_FIRST_VERTEX: AtomicUsize = AtomicUsize::new(0);

/// The functions the redirected calls named, and the strands' first vertex.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Title {
    pub view_create: usize,
    pub record_word: usize,
    pub strand_first_vertex: usize,
}

pub(super) fn set_title(title: Title) {
    VIEW_CREATE.store(title.view_create, Ordering::Release);
    RECORD_WORD.store(title.record_word, Ordering::Release);
    STRAND_FIRST_VERTEX.store(title.strand_first_vertex, Ordering::Release);
}

/// Whether `flags` is a strand record's word.
pub fn strand_flags(flags: u32) -> Result<(), Refusal> {
    if flags & !OBJECT_BIT == record::flag::STRANDS { Ok(()) } else { Err(STRAND_FLAGS) }
}

/// Whether `flags` is one of the primitive records' words.
pub fn primitive_flags(flags: u32) -> Result<(), Refusal> {
    if record::flag::PRIMITIVE_WORDS.contains(&flags) { Ok(()) } else { Err(PRIMITIVE_FLAGS) }
}

/// The identity-heap slot of `buffer`'s own view.
///
/// # Safety
/// `buffer` is null or a readable engine buffer record, whose view at `+0x28`
/// is null or readable through `+0x20`.
unsafe fn slot_of(buffer: *const u8, index_of: impl FnOnce(usize) -> Option<u32>) -> Result<u32, Refusal> {
    if buffer.is_null() {
        return Err(POSITION_SLOT);
    }
    // SAFETY: by this function's contract.
    let descriptor = unsafe {
        let view = buffer.add(BUFFER_VIEW).cast::<*const u8>().read_unaligned();
        if view.is_null() {
            return Err(POSITION_SLOT);
        }
        view.add(VIEW_DESCRIPTOR).cast::<usize>().read_unaligned()
    };
    index_of(descriptor).ok_or(POSITION_SLOT)
}

/// Publishes `buffer`'s slot, then makes the title's own call.
fn publish(which: PositionBuffer, buffer: *const u8, desc: u64, old: u64) -> u64 {
    let heap = identity::get();
    // SAFETY: the title's freshly created buffer record (`rax` of its create,
    // stored just before the call), or null when the create failed.
    match unsafe { slot_of(buffer, |at| heap?.plan().index_of(at)) } {
        Ok(slot) => {
            if let Some(heap) = heap {
                heap.set_position_slot(which, slot);
            }
        }
        Err(refusal) => stop_with(SEAM, refusal, &[("buffer", hex(buffer as u64))]),
    }
    // SAFETY: the function the redirected call named (`set_title`), with the
    // title's own arguments.
    unsafe {
        let original: extern "system" fn(*const u8, u64, u64) -> u64 = std::mem::transmute(VIEW_CREATE.load(Ordering::Acquire));
        original(buffer, desc, old)
    }
}

/// The view creation of the deformed positions.
pub extern "system" fn deformed_positions_view(buffer: *const u8, desc: u64, old: u64) -> u64 {
    publish(PositionBuffer::Deformed, buffer, desc, old)
}

/// The view creation of the strand positions.
pub extern "system" fn strand_positions_view(buffer: *const u8, desc: u64, old: u64) -> u64 {
    publish(PositionBuffer::Strands, buffer, desc, old)
}

/// The answer of the call both arms make.
fn record_word() -> u32 {
    // SAFETY: the function the redirected call named; it takes no argument.
    unsafe {
        let original: extern "system" fn() -> u32 = std::mem::transmute(RECORD_WORD.load(Ordering::Acquire));
        original()
    }
}

/// The flag word the writer already stored in `rec`.
///
/// # Safety
/// `rec` is the record the engine is writing.
unsafe fn flags_of(rec: *const u8) -> u32 {
    // SAFETY: by this function's contract.
    unsafe { rec.add(record::FLAGS as usize).cast::<u32>().read_unaligned() }
}

/// The strand arm: gives the record its first vertex.
extern "system" fn strand_record(rec: *mut u8) -> u32 {
    // SAFETY: the stub passes the writer's record (`rsi`), 116 bytes; the
    // first vertex is the title's own dword.
    unsafe {
        let flags = flags_of(rec);
        if let Err(refusal) = strand_flags(flags) {
            stop_with(SEAM, refusal, &[("flags", hex(u64::from(flags)))]);
        }
        let first = (STRAND_FIRST_VERTEX.load(Ordering::Acquire) as *const u32).read_volatile();
        rec.add(record::POSITION_START as usize).cast::<u32>().write_unaligned(first);
    }
    count!(STRAND_RECORDS);
    record_word()
}

/// The primitive arm: only the flag words the programs' exception names.
extern "system" fn primitive_record(rec: *const u8) -> u32 {
    // SAFETY: the stub passes the writer's record (`rsi`).
    let flags = unsafe { flags_of(rec) };
    if let Err(refusal) = primitive_flags(flags) {
        stop_with(SEAM, refusal, &[("flags", hex(u64::from(flags)))]);
    }
    count!(PRIMITIVE_RECORDS);
    record_word()
}

/// The strand arm's call: an ordinary call without arguments, with the record
/// in `rsi`.
#[unsafe(naked)]
pub extern "system" fn strand_record_entry() {
    core::arch::naked_asm!("mov rcx, rsi", "jmp {host}", host = sym strand_record)
}

/// The primitive arm's call, as [`strand_record_entry`].
#[unsafe(naked)]
pub extern "system" fn primitive_record_entry() {
    core::arch::naked_asm!("mov rcx, rsi", "jmp {host}", host = sym primitive_record)
}

#[cfg(test)]
#[path = "hit_positions_tests.rs"]
mod tests;
