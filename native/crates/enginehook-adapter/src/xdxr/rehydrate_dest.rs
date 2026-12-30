//! The native destination of a streamed BLAS: the title's rehydrate target
//! becomes a booked acceleration-structure buffer sized by the native
//! prebuild.
//!
//! - The slot is known, its flags are final (`0x200` streamed, `0x400` = the
//!   packed header asks for a rehydrate) and its prebuild record is at
//!   `[r12+28h]`: inputs at record `+0x28`, the 56-byte geometry records at
//!   record `+0x40`.
//! - **Object**: one GPU-only BLAS per slot: a default-heap buffer in
//!   `RAYTRACING_ACCELERATION_STRUCTURE` state of
//!   `align256(native prebuild ResultDataMaxSizeInBytes)` of the slot's
//!   inputs, booked in the one `ResourceBook` through `create/bvh-memory`'s
//!   published nodes. Its GPU VA is what the title stores at slot `+0x38`: the
//!   rehydrate, the TLAS instance writer and the slot copies read it as a
//!   value.
//! - **Completion**: storage only; the rehydrate export builds it on the
//!   title's list ([`super::rehydrate`]), which reads the prebuild's answer
//!   back from the booked destination.
//! - **Retirement**: the title's own. Both ownership queries (rows
//!   `rt_rehydrate_dest_owned_*`) come to [`dest_owned`], which answers yes
//!   for a booked destination; the free then reaches `create/bvh-memory`'s
//!   bank-jump row, which retires the buffer behind every engine queue's
//!   issued value.
//! - **Failure**: [`dest_record`]'s refusals, the decode and prebuild ones,
//!   `bvh-node-*`, and [`DEST_UNBOOKED`] / [`DEST_CAPACITY`] at the rehydrate.

use std::hash::{DefaultHasher, Hash, Hasher};

use super::*;
use crate::bvh_memory::{Answer, Needs};

enginehook_telemetry::counters! {
    pub DEST_REQUESTS = "xdxr/rehydrate-dest-requests";
    pub DEST_APPLIED = "xdxr/rehydrate-dest-applied";
    // The whole destination store: decode, prebuild and booking.
    pub DEST_TIME = "xdxr/rehydrate-dest-time";
    pub OWNED_REQUESTS = "xdxr/rehydrate-owned-requests";
    pub OWNED_APPLIED = "xdxr/rehydrate-owned-applied";
}

/// A destination store for a slot without `0x200` (the store runs only on
/// the streamed branch, which sets it).
pub const DEST_FLAGS: Refusal = Refusal::new("xdxr-rehydrate-dest-flags");
/// A streamed slot without `0x400`: the title neither writes a prebuild
/// record nor rehydrates it, and the TLAS reads the packed console structure
/// at its destination directly. No PC structure exists for it.
pub const DEST_PREBAKED: Refusal = Refusal::new("xdxr-rehydrate-prebaked");
/// A rehydrated slot whose prebuild record is null.
pub const DEST_RECORD: Refusal = Refusal::new("xdxr-rehydrate-record-null");
/// A destination that is not a booked native BLAS (detail: the node refusal).
pub const DEST_UNBOOKED: Refusal = Refusal::new("xdxr-rehydrate-dest-unbooked");
/// A booked destination smaller than the native prebuild of its inputs.
pub const DEST_CAPACITY: Refusal = Refusal::new("xdxr-rehydrate-dest-capacity");

/// Slot flag: a streamed structure (set).
pub const SLOT_STREAMED: u32 = 0x200;
/// Slot flag: its packed header asks for a rehydrate.
pub const SLOT_REHYDRATE: u32 = 0x400;
/// The prebuild record, from the slot flags (`[r12+28h]`, slot `+0x40`).
const SLOT_RECORD: usize = 0x28;
/// The PC inputs inside the prebuild record (`+0x30` count, `+0x38` = record
/// `+0x40`).
const RECORD_INPUTS: u64 = 0x28;

/// The prebuild record of a slot whose destination the title is storing,
/// refused by name unless the slot is streamed (`0x200`) and rehydrated
/// (`0x400`) with a record.
pub fn dest_record(flags: u32, record: u64) -> Result<u64, Refusal> {
    if flags & SLOT_STREAMED == 0 {
        return Err(DEST_FLAGS);
    }
    if flags & SLOT_REHYDRATE == 0 {
        return Err(DEST_PREBAKED);
    }
    if record == 0 {
        return Err(DEST_RECORD);
    }
    Ok(record)
}

/// The bytes the destination is booked with: the native result size,
/// 256-aligned (the DXR alignment of a structure's start and size).
pub fn dest_bytes(result: u64) -> u64 {
    result.next_multiple_of(enginehook_d3d12::acceleration::AS_ALIGNMENT)
}

/// What a prebuild's answer depends on, in one word: the flags and, of each
/// geometry, everything but its addresses and the values of its transform
/// (DXR spec, `GetRaytracingAccelerationStructurePrebuildInfo`). Taken from the
/// geometries as the record gives them, before a decode places its outputs.
pub fn question(geometries: &[AccelGeometry], flags: u32) -> u64 {
    let mut hasher = DefaultHasher::new();
    (flags, geometries.len()).hash(&mut hasher);
    for geometry in geometries {
        match geometry {
            AccelGeometry::Triangles(t) => {
                let decode = (t.decode.positions.is_some(), t.decode.indices.is_some());
                let index = t.index.map(|index| (index.format, index.count));
                let vertices = (t.vertex_format, t.vertex_count, t.vertex_stride);
                let geometry = (t.flags.opaque, t.flags.no_duplicate_any_hit, t.transform.is_some());
                (0u8, vertices, index, geometry, decode).hash(&mut hasher);
            }
            AccelGeometry::Aabbs(a) => {
                (1u8, a.count, a.stride, a.flags.opaque, a.flags.no_duplicate_any_hit).hash(&mut hasher);
            }
        }
    }
    hasher.finish()
}

/// The capacity rule the rehydrate applies to a booked destination.
pub fn dest_fits(booked: u64, result: u64) -> Result<(), Refusal> {
    if booked < result {
        return Err(DEST_CAPACITY);
    }
    Ok(())
}

/// Books the native BLAS of the slot whose flags are at `slot` and answers
/// its GPU VA.
///
/// # Safety
/// `slot` is the title's slot `+0x18` (`r12`): flags at `+0`, the prebuild
/// record pointer at `+0x28`, a record the engine wrote.
unsafe fn try_dest(slot: *const u8) -> Result<u64, Refusal> {
    // SAFETY: the slot's own fields (caller's contract), read once.
    let (flags, record) = unsafe {
        (
            (slot as *const u32).read_unaligned(),
            (slot.add(SLOT_RECORD) as *const u64).read_unaligned(),
        )
    };
    let record = dest_record(flags, record)?;
    let inputs_at = record + RECORD_INPUTS;
    // SAFETY: the record's 24-byte PC inputs.
    let inputs = unsafe { &*(inputs_at as usize as *const [u8; INPUTS_BYTES]) };
    let (level, build_flags) = rehydrate_level(inputs)?;
    let device = device()?;
    SCRATCH.with_borrow_mut(|scratch| {
        scratch.geometries.clear();
        if let Level::Bottom { records, count } = level {
            // SAFETY: the record's own geometry records and transform area.
            unsafe { read_geometries(records, count, &mut scratch.geometries, Export::Build, inputs_at)? };
        }
        let question = question(&scratch.geometries, build_flags);
        // The decode outputs are placed at the rehydrate; the size needs
        // only their formats and counts.
        enginehook_d3d12::acceleration::decode::prebuild_shape(&mut scratch.geometries).map_err(backend)?;
        let plan = plan_inputs(level, &scratch.geometries, 0);
        let answer = scratch.descs.prebuild(device, &plan, build_flags).map_err(backend)?;
        let needs = Needs { result: answer.result, scratch: answer.scratch };
        crate::bvh_memory::rehydrated_alloc(dest_bytes(answer.result), Answer { needs, question })
    })
}

/// The host side of the destination store: books the slot's native BLAS and
/// answers its GPU VA, which the stub stores at slot `+0x38` in place of
/// `console_dest` (the in-place address, stop detail only).
extern "system" fn dest_store(slot: *const u8, console_dest: u64) -> u64 {
    count!(DEST_REQUESTS);
    enginehook_telemetry::timed!(DEST_TIME);
    // SAFETY: the stub passes the title's `r12`.
    match unsafe { try_dest(slot) } {
        Ok(va) => {
            count!(DEST_APPLIED);
            va
        }
        Err(refusal) => stop_with(
            SEAM,
            refusal,
            &[("slot", hex(slot as u64)), ("console-dest", hex(console_dest))],
        ),
    }
}

/// The stub the destination store row calls (through a far jump; entered
/// with the return address at `[rsp]` on the title's 16-byte aligned stack).
/// It keeps every register the title may still read (the volatile ones and
/// `xmm0`-`xmm5`; the host keeps the others), passes `r12` (slot `+0x18`) and
/// `r14` (the title's destination) to [`dest_store`] and stores its answer at
/// `[r12+20h]`, which is what the displaced instruction did with `r14`.
#[unsafe(naked)]
pub extern "system" fn dest_store_entry() {
    core::arch::naked_asm!(
        "push rax",
        "push rcx",
        "push rdx",
        "push r8",
        "push r9",
        "push r10",
        "push r11",
        "sub rsp, 0x80",
        "movdqu [rsp+0x20], xmm0",
        "movdqu [rsp+0x30], xmm1",
        "movdqu [rsp+0x40], xmm2",
        "movdqu [rsp+0x50], xmm3",
        "movdqu [rsp+0x60], xmm4",
        "movdqu [rsp+0x70], xmm5",
        "mov rcx, r12",
        "mov rdx, r14",
        "call {host}",
        "mov [r12+0x20], rax",
        "movdqu xmm0, [rsp+0x20]",
        "movdqu xmm1, [rsp+0x30]",
        "movdqu xmm2, [rsp+0x40]",
        "movdqu xmm3, [rsp+0x50]",
        "movdqu xmm4, [rsp+0x60]",
        "movdqu xmm5, [rsp+0x70]",
        "add rsp, 0x80",
        "pop r11",
        "pop r10",
        "pop r9",
        "pop r8",
        "pop rdx",
        "pop rcx",
        "pop rax",
        "ret",
        host = sym dest_store,
    )
}

/// The ownership query on a streamed slot's destination at retirement
/// (`allocator->vtable[0xC0](allocator, dest)`, `al` = owned): yes for a
/// booked native BLAS, which the slot owns; any other address stops by name.
pub extern "system" fn dest_owned(_allocator: u64, dest: u64) -> u64 {
    count!(OWNED_REQUESTS);
    match crate::bvh_memory::rehydrated_bytes(dest) {
        Ok(_) => {
            count!(OWNED_APPLIED);
            1
        }
        Err(refusal) => stop_with(
            SEAM,
            DEST_UNBOOKED,
            &[("dest", hex(dest)), ("detail", Value::Name(refusal.name()))],
        ),
    }
}
