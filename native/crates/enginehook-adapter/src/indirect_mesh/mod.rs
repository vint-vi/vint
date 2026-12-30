//! Seam `list/indirect-mesh`: the title's mesh executes run on the title's
//! own argument buffer, with no copy and no barrier of ours.
//!
//! Decisions (each the engine call that knows the buffer):
//! - `x` is the culling programs' atomic count, `(y, z) = (1, 1)` is the
//!   title's `CS_BatchCullInitArgs` reset, and the ring is created with that
//!   value ([`ring_create`], approved exception: the console's frame 0
//!   executes a ring nothing has written). The pass holds the most groups the
//!   record can have (instances x meshlets) in `r15` at the call: the backend
//!   draws a small one directly with it (`console/list/mesh_limit.rs`);
//!
//! Each hook runs the engine's own function inside
//! `enginehook_d3d12::console::list::indirect_mesh::with_host_records`: the
//! `ExecuteIndirect` it issues on list slot `0x1E8` (same thread, inside the
//! call) reads the record where the title wrote it. Readiness is the title's
//! own barriers, passed through unchanged (`barrier_groups.rs`). The arena
//! execute runs inside `with_counted_records` instead: many of its records are
//! empty, and the record's `x` as the count argument then runs no command.

mod batch;
mod install;
mod ring;
#[cfg(test)]
mod tests;

use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::refusal::{Refusal, Value, stop, stop_with};

pub use install::{audit, install, install_table};
pub use ring::{RECORD_STRIDE, ring_records};

/// Seam of the host-record mesh executes.
pub const SEAM: &str = "list/indirect-mesh";

enginehook_telemetry::counters! {
    pub HOST_RECORD_EXECUTES = "indirect-mesh/host-record-executes";
    pub RING_EXECUTES = "indirect-mesh/ring-executes";
    pub ARENA_EXECUTES = "indirect-mesh/arena-executes";
    pub POOL_EXECUTES = "indirect-mesh/arena-pool-executes";
    pub BATCH_EXECUTES = "indirect-mesh/arena-batch-executes";
    pub BATCH_EMPTY = "indirect-mesh/arena-batch-empty";
    pub BATCH_UNORDERED = "indirect-mesh/arena-batch-unordered";
    pub RING_INITS = "indirect-mesh/ring-inits";
}

const EXECUTE_UNRESOLVED: Refusal = Refusal::new("indirect-mesh-execute-unresolved");
/// The call passed another buffer than the one its producer is proven for.
pub(super) const OTHER_BUFFER: Refusal = Refusal::new("indirect-mesh-host-records-buffer");
/// The batch-cull call passed a buffer that is none of the three rings.
pub(super) const OTHER_RING: Refusal = Refusal::new("indirect-mesh-ring-buffer");
/// An arena record whose `(y, z)` is not `(1, 1)`.
pub(super) const ARENA_RECORD: Refusal = Refusal::new("indirect-mesh-arena-record");
/// An arena record whose group count is over the D3D12 limit.
pub(super) const ARENA_GROUPS: Refusal = Refusal::new("indirect-mesh-arena-groups");
/// The D3D12 group limit per dimension.
const GROUPS_MOST: u32 = 65_535;
/// A null or unaligned arena record address.
pub(super) const ARENA_ADDRESS: Refusal = Refusal::new("indirect-mesh-arena-address");

/// The engine functions and slots (absolute), set by `install` from the
/// rows before any byte is patched.
static EXECUTE: AtomicUsize = AtomicUsize::new(0);
static BUFFER_SLOT: AtomicUsize = AtomicUsize::new(0);
static RING: AtomicUsize = AtomicUsize::new(0);
static ARENA: AtomicUsize = AtomicUsize::new(0);
static DIRECT: AtomicUsize = AtomicUsize::new(0);
static CREATE: AtomicUsize = AtomicUsize::new(0);

pub(super) fn set_execute(execute: usize, buffer_slot: usize) {
    BUFFER_SLOT.store(buffer_slot, Ordering::Relaxed);
    EXECUTE.store(execute, Ordering::Release);
}

pub(super) fn set_ring(ring: usize) {
    RING.store(ring, Ordering::Release);
}

pub(super) fn set_arena(execute: usize) {
    ARENA.store(execute, Ordering::Release);
}

pub(super) fn set_direct(direct: usize) {
    DIRECT.store(direct, Ordering::Release);
}

pub(super) fn set_create(create: usize) {
    CREATE.store(create, Ordering::Release);
}

/// Whether `buffer` is the engine record the slot holds now: the buffer
/// the proven producer writes.
pub fn proven_buffer(buffer: usize, slot_value: usize) -> Result<(), Refusal> {
    if buffer != 0 && buffer == slot_value { Ok(()) } else { Err(OTHER_BUFFER) }
}

/// Whether `buffer` is one of the three ring buffers the slots hold now.
pub fn ring_buffer(buffer: usize, slots: [usize; install::RING_SLOTS]) -> Result<(), Refusal> {
    if buffer != 0 && slots.contains(&buffer) { Ok(()) } else { Err(OTHER_RING) }
}

/// A null or unaligned arena record is refused before it is read.
pub fn arena_address(address: usize) -> Result<(), Refusal> {
    if address != 0 && address.is_multiple_of(4) { Ok(()) } else { Err(ARENA_ADDRESS) }
}

/// The arena record's `(y, z)` must be the CPU default `(1, 1)`: the host
/// dispatch multiplies them, the console's reads `x` only. Anything else (an
/// unwritten record, a producer that stores other words) stops before the GPU
/// reads it. `x` is final here for the batches the CPU culls (with no limit of
/// its own); for a batch the GPU culls it is what the GPU has added so far: a
/// count over the limit is a real one in both cases, but there a count under
/// it proves nothing.
pub fn arena_record([x, y, z]: [u32; 3]) -> Result<(), Refusal> {
    if [y, z] != [1, 1] {
        Err(ARENA_RECORD)
    } else if x > GROUPS_MOST {
        Err(ARENA_GROUPS)
    } else {
        Ok(())
    }
}

fn resolved(target: &AtomicUsize) -> usize {
    let at = target.load(Ordering::Acquire);
    if at == 0 {
        stop(SEAM, EXECUTE_UNRESOLVED);
    }
    at
}

type Execute = extern "system" fn(usize, usize, u32, usize) -> u64;
type ArenaExecute = extern "system" fn(usize, usize) -> u64;

/// The hook at the tessellation draw pass's call.
pub extern "system" fn host_records_execute(ctx: usize, buffer: usize, offset: u32, extra: usize) -> u64 {
    let execute = resolved(&EXECUTE);
    // SAFETY: the engine slot the row's verified rip target, a pointer-sized
    // global of the loaded image.
    let slot_value = unsafe { (BUFFER_SLOT.load(Ordering::Relaxed) as *const usize).read_volatile() };
    if let Err(refusal) = proven_buffer(buffer, slot_value) {
        stop_with(SEAM, refusal, &[("buffer", Value::Hex(buffer as u64)), ("slot", Value::Hex(slot_value as u64))]);
    }
    enginehook_telemetry::count_hot!(HOST_RECORD_EXECUTES);
    // SAFETY: The arguments are the title's own, passed through.
    let original = unsafe { std::mem::transmute::<usize, Execute>(execute) };
    enginehook_d3d12::console::list::indirect_mesh::with_host_records(|| original(ctx, buffer, offset, extra))
}

/// The hook at the batch-cull pass's call: the batch's product (`r15d`, rows
/// `ring-product`) travels in the upper half of the third argument, a `u32`
/// offset the engine function reads as `r8d`.
#[unsafe(naked)]
pub(crate) extern "system" fn ring_entry() {
    core::arch::naked_asm!(
        "mov eax, r15d",
        "shl rax, 32",
        "mov r8d, r8d",
        "or r8, rax",
        "jmp {hook}",
        hook = sym ring_execute
    )
}

/// The offset and the product of [`ring_entry`]'s argument.
fn unpack(packed: u64) -> (u32, u32) {
    (packed as u32, (packed >> 32) as u32)
}

/// The ring execute of one batch, from [`ring_entry`].
extern "system" fn ring_execute(ctx: usize, buffer: usize, packed: u64, extra: usize) -> u64 {
    let (offset, bound) = unpack(packed);
    #[cfg(any(feature = "telemetry", feature = "diagnostics"))]
    crate::mesh_bounds::ring(bound);
    let execute = resolved(&EXECUTE);
    let ring = resolved(&RING) as *const usize;
    // SAFETY: the three pointer-sized ring slots at the row's verified rip
    // target, globals of the loaded image.
    let slots = std::array::from_fn(|i| unsafe { ring.add(i).read_volatile() });
    if let Err(refusal) = ring_buffer(buffer, slots) {
        stop_with(SEAM, refusal, &[("buffer", Value::Hex(buffer as u64)), ("ring0", Value::Hex(slots[0] as u64))]);
    }
    enginehook_telemetry::count_hot!(RING_EXECUTES);
    // SAFETY: as in `host_records_execute`, the same engine function.
    let original = unsafe { std::mem::transmute::<usize, Execute>(execute) };
    enginehook_d3d12::console::list::indirect_mesh::with_ring_record(bound, || original(ctx, buffer, offset, extra))
}

/// Checks a record the GPU writes. It lies in card memory (pool 5,
/// `descriptors/frame_pools.rs`), where a CPU read crosses the bus, and its
/// count is not final here: only a diagnostics build reads it.
fn card_record(address: usize) {
    if cfg!(feature = "diagnostics") {
        arena_groups(address);
    } else if let Err(refusal) = arena_address(address) {
        stop_with(SEAM, refusal, &[("record", Value::Hex(address as u64))]);
    }
}

/// The hook at the per-drawable call that does not name its batch: always a
/// record of the shared pool the GPU writes.
pub extern "system" fn arena_execute(ctx: usize, address: usize) -> u64 {
    card_record(address);
    #[cfg(any(feature = "telemetry", feature = "diagnostics"))]
    crate::mesh_bounds::card(address);
    enginehook_telemetry::count_hot!(ARENA_EXECUTES);
    enginehook_telemetry::count_hot!(POOL_EXECUTES);
    arena_indirect(ctx, address)
}

/// The group count of the record at `address` now, or the stop of a record
/// that is not `(x, 1, 1)` with a count a host dispatch takes.
fn arena_groups(address: usize) -> u32 {
    if let Err(refusal) = arena_address(address) {
        stop_with(SEAM, refusal, &[("record", Value::Hex(address as u64))]);
    }
    // SAFETY: the record's address in the R3 arena, CPU-mapped title memory (the
    // CPU wrote its defaults there); words 0 to 2.
    let words: [u32; 3] = unsafe { std::array::from_fn(|i| (address as *const u32).add(i).read_volatile()) };
    if let Err(refusal) = arena_record(words) {
        stop_with(
            SEAM,
            refusal,
            &[
                ("record", Value::Hex(address as u64)),
                ("x", Value::U(u64::from(words[0]))),
                ("y", Value::Hex(u64::from(words[1]))),
                ("z", Value::Hex(u64::from(words[2]))),
            ],
        );
    }
    words[0]
}

/// The engine's own arena execute (always on the R3 arena), with the record's
/// `x` as the count argument.
fn arena_indirect(ctx: usize, address: usize) -> u64 {
    let execute = resolved(&ARENA);
    // SAFETY: the site table names this place, and its bytes were checked at
    // install.
    let original = unsafe { std::mem::transmute::<usize, ArenaExecute>(execute) };
    enginehook_d3d12::console::list::indirect_mesh::with_counted_records(|| original(ctx, address))
}

type Create = extern "system" fn(u64, u64, u64, u64, u64, u64, u64, u64, u64) -> usize;

/// The hook at the three ring creates in an engine function: the engine's own
/// create, then the ring's records set once to the title's reset value.
#[allow(clippy::too_many_arguments)]
pub extern "system" fn ring_create(a1: u64, a2: u64, a3: u64, a4: u64, a5: u64, a6: u64, a7: u64, a8: u64, a9: u64) -> usize {
    let create = resolved(&CREATE);
    // SAFETY: the site table names this place, and its bytes were checked at
    // install.
    let original = unsafe { std::mem::transmute::<usize, Create>(create) };
    let record = original(a1, a2, a3, a4, a5, a6, a7, a8, a9);
    if let Err((refusal, resource)) = ring::init(record) {
        stop_with(SEAM, refusal, &[("record", Value::Hex(record as u64)), ("resource", Value::Hex(resource as u64))]);
    }
    enginehook_telemetry::count!(RING_INITS);
    record
}
