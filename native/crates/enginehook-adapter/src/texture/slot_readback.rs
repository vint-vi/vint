//! The GPU-written slot textures of an engine function that the CPU reads
//! through their CPU address.
//!
//! Three slot groups, three slots each (the slot written is the frame index,
//! the slot read is `(index + 1) % 3`): per slot entry the object `+0` (a
//! 128x128 DXGI 36 or a 64x64 DXGI 16 texture: per tile the two bounds), the
//! detail object `+0x18` (the 2048x128 R8, 4096x64 R8 or 4096x64 R16 texels of
//! each tile, packed tile after tile), the state dword `+0x30` and the reader
//! width `+0x34`. A compute Dispatch on the render context writes both objects
//! (it binds both views as UAVs), then the engine sets the state to 1. The CPU
//! reader samples object `+0`'s texels through its `+0x10` when the state is
//! 1, two frame advances after the write, and, for a tile whose two bounds
//! differ, the detail object's texel through the detail's `+0x10` (entry
//! `+0x28`).
//!
//! - **Create** ([`slot_readback_create`], the 24 calls of both objects): the
//!   engine's own function runs under the write-end statement, so its
//!   CPU-address request (row `cpu-address-readback`) books a
//!   `Purpose::Readback` child with packed rows copied at the write end, and
//!   the engine itself stores the mapped pointer at `obj+0x10`.
//! - **Write end** ([`slot_write_end`], the three state stores right after the
//!   Dispatch): the copies of both objects are recorded on the render
//!   context's current console list, then the engine's own store runs. The
//!   context is the engine's: the async compute context when async compute is
//!   on, so the list is a direct or a compute list. Its place in the device
//!   context depends on the context's kind byte ([`list_offset`]). Kind 0 is
//!   the async compute context; the context at `TLS+0x12A8` is kind 1 or 2. On
//!   a compute list the host layer records the same three commands (legal on a
//!   compute queue) and the list's compute submission stamps the copy with
//!   that queue's clock (`console::list::readback_write_end`).
//! - **Readiness** ([`slot_gate`]): after the engine's own advance, the copies
//!   of both objects of the slot the readers now take are waited on the fence
//!   of the queue their list was submitted to (direct or compute; bounded),
//!   before the reader can see them.

use std::cell::Cell;
use std::sync::OnceLock;

use enginehook_contract::refusal::{Refusal, Value};
use enginehook_telemetry::count;

use super::readback::{NOT_RECORDED, NotReady, UNREGISTERED, object_resource, ready};
use enginehook_d3d12::texture::readback as host;
use super::{DEVICE_MISSING, NOT_INSTALLED};
use crate::device;

enginehook_telemetry::counters! {
    // Read slot objects created with a write-end readback child.
    pub SLOT_CREATES = "create/texture/slot-readback-creates";
    // Copies recorded at the slot state stores.
    pub SLOT_COPIES = "create/texture/slot-readback-copies";
    // Slot copies the frame-advance gate waited for.
    pub SLOT_WAITS = "create/texture/slot-readback-waits";
}

/// The engine's function did not ask the CPU address under the statement (the
/// object's `+0x10` was set, or the request was skipped): the reader would
/// read no copy.
pub const NOT_ASKED: Refusal = Refusal::new("texture-slot-readback-not-asked");
/// A state store whose shape (`mov dword [mem], r32` / `mov dword [mem],
/// imm32`, no rip-relative or absolute operand) is not decoded, or whose
/// value (`ecx`) or context register (`rcx`, `rdx`) the stub's own argument
/// loads would overwrite before it is read.
pub const STORE_SHAPE: Refusal = Refusal::new("texture-slot-readback-store-shape");
/// The render context or its current console list is null at a state store.
pub const NO_LIST: Refusal = Refusal::new("texture-slot-readback-list");
/// The device context's kind byte names no context class with a current list.
pub const CONTEXT_KIND: Refusal = Refusal::new("texture-slot-readback-context-kind");
/// The frame index is outside the slot count.
pub const SLOT: Refusal = Refusal::new("texture-slot-readback-slot");

/// The most slot groups a gate row names.
pub(super) const MAX_GROUPS: usize = 4;

/// The facts of the three rows (image RVAs and offsets, `sites/texture.toml`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct SlotFacts {
    /// The engine create the create rows run.
    pub create: usize,
    /// The frame advance the gate runs.
    pub advance: usize,
    /// The frame index dword (the slot written).
    pub index: usize,
    /// Slots per group and the read slot's distance from the written one.
    pub slots: usize,
    pub read_ahead: usize,
    /// The state dword's offset in a slot entry (the object is the entry's
    /// `+0`).
    pub state: usize,
    /// The detail object's offset in a slot entry (written by the same
    /// Dispatch, read through its own `+0x10`).
    pub detail: usize,
    /// Slot 0's entry and the stride of each group (`groups` used).
    pub objects: [usize; MAX_GROUPS],
    pub strides: [usize; MAX_GROUPS],
    pub groups: usize,
    /// Render context: device context at `ctx + context_device`, its kind
    /// byte at `+ context_kind`, its current console list at
    /// `+ context_list` (kinds 1 and 2) or `+ context_list_kind0` (kind 0).
    pub context_device: usize,
    pub context_kind: usize,
    pub context_list: usize,
    pub context_list_kind0: usize,
}

/// The two objects of the slot entry at `entry` (`+0`, `+detail`) the CPU
/// reads, both written by the entry's Dispatch. Pure.
pub(super) fn entry_objects(entry: usize, detail: usize) -> [usize; 2] {
    [entry, entry + detail]
}

/// Where a device context of kind byte `kind` holds its current console
/// list. Pure.
pub(super) fn list_offset(facts: &SlotFacts, kind: u8) -> Option<usize> {
    match kind {
        1 | 2 => Some(facts.context_list),
        0 => Some(facts.context_list_kind0),
        _ => None,
    }
}

/// The current console list of render context `context` (0: none yet).
///
/// # Safety
/// `context` is null or the engine's live render context wrapper.
pub(super) unsafe fn current_list(facts: &SlotFacts, context: usize) -> Result<usize, Refusal> {
    // SAFETY: the caller's live wrapper; each pointer is checked before it
    // is followed.
    unsafe {
        let device = if context == 0 { 0 } else { ((context + facts.context_device) as *const usize).read() };
        if device == 0 {
            return Ok(0);
        }
        let kind = ((device + facts.context_kind) as *const u8).read();
        let at = list_offset(facts, kind).ok_or(CONTEXT_KIND)?;
        Ok(((device + at) as *const usize).read())
    }
}

static FACTS: OnceLock<SlotFacts> = OnceLock::new();

/// The current console list of the render context `context`, by the slot rows'
/// context facts ([`current_list`]).
///
/// # Safety
/// `context` is null or the engine's live render context wrapper.
pub(super) unsafe fn render_list(context: usize) -> Result<usize, Refusal> {
    let facts = FACTS.get().ok_or(NOT_INSTALLED)?;
    // SAFETY: by this function's contract.
    unsafe { current_list(facts, context) }
}

/// Publishes the facts with absolute addresses before the rows are patched.
pub(super) fn set_facts(image_base: usize, facts: SlotFacts) {
    let mut objects = facts.objects;
    for object in objects.iter_mut().take(facts.groups) {
        *object += image_base;
    }
    let _ = FACTS.set(SlotFacts {
        create: image_base + facts.create,
        advance: image_base + facts.advance,
        index: image_base + facts.index,
        objects,
        ..facts
    });
}

thread_local! {
    /// 1: a slot create asked the write-end statement; 2: the engine's CPU
    /// address request under it took it.
    static STATEMENT: Cell<u8> = const { Cell::new(0) };
}

/// Called by the CPU-address request (`readback::cpu_address_readback`):
/// whether it runs under a slot create's statement (taken once).
pub(super) fn take_write_end_statement() -> bool {
    STATEMENT.with(|s| {
        let armed = s.get() == 1;
        if armed {
            s.set(2);
        }
        armed
    })
}

type Create = extern "system" fn(u64, u64, u64, u64, u64) -> u64;

/// Replaces a call of an engine function for a read object: the engine's own
/// create and CPU address request, under the write-end statement.
pub extern "system" fn slot_readback_create(obj: u64, format: u64, width: u64, height: u64, a5: u64) -> u64 {
    let Some(facts) = FACTS.get() else { stop(NOT_INSTALLED, obj, 0) };
    STATEMENT.with(|s| s.set(1));
    // SAFETY: the engine's function, verified against the rows' rel32; its
    // five-argument signature (the fifth a byte on the stack).
    let engine: Create = unsafe { std::mem::transmute::<usize, Create>(facts.create) };
    let answer = engine(obj, format, width, height, a5);
    let asked = STATEMENT.with(|s| s.replace(0)) == 2;
    // SAFETY: the engine object the create just filled.
    let address = unsafe { ((obj as usize + 0x10) as *const usize).read() };
    if !asked || address == 0 {
        stop(NOT_ASKED, obj, address as u64);
    }
    count!(SLOT_CREATES);
    answer
}

#[cold]
#[inline(never)]
fn stop(refusal: Refusal, object: u64, value: u64) -> ! {
    super::call_sites::stop_located(refusal, &[("object", Value::Hex(object)), ("value", Value::Hex(value))])
}

/// The stub a state-store row writes: `lea rcx, [store's operand]`, the
/// stored value into `edx`, the context register into `r8`, then a jump to
/// `hook` (which stores the value itself). Pure.
pub(super) fn write_end_stub(store: &[u8], context: u8, hook: usize) -> Result<Vec<u8>, Refusal> {
    let (rex, at) = match store.first() {
        Some(b) if b & 0xF0 == 0x40 => (*b, 1),
        _ => (0, 0),
    };
    let (&op, &modrm) = (store.get(at).ok_or(STORE_SHAPE)?, store.get(at + 1).ok_or(STORE_SHAPE)?);
    let (mode, reg, rm) = (modrm >> 6, (modrm >> 3) & 7, modrm & 7);
    // The stub loads `rcx` (the address) and `edx` (the value) before it
    // reads the context register: a context in either would be passed as
    // the address or the value.
    if rex & 0x08 != 0 || mode == 3 || context > 15 || context == 1 || context == 2 {
        return Err(STORE_SHAPE);
    }
    let mut end = at + 2;
    if rm == 4 {
        let sib = *store.get(end).ok_or(STORE_SHAPE)?;
        if mode == 0 && sib & 7 == 5 {
            return Err(STORE_SHAPE);
        }
        // The stub is entered by a call, so `rsp` is 8 lower in it than at
        // the store: an operand based on `rsp` would name another address.
        if sib & 7 == 4 && rex & 0x01 == 0 {
            return Err(STORE_SHAPE);
        }
        end += 1;
    } else if mode == 0 && rm == 5 {
        return Err(STORE_SHAPE);
    }
    end += match mode {
        1 => 1,
        2 => 4,
        _ => 0,
    };
    let operand = store.get(at + 1..end).ok_or(STORE_SHAPE)?;
    let mut stub = vec![0x48 | (rex & 0x03), 0x8D, (modrm & 0xC7) | (1 << 3)];
    stub.extend_from_slice(&operand[1..]);
    match op {
        // A value in `ecx` is gone once the stub loaded the address there.
        0x89 if end == store.len() && (reg != 1 || rex & 0x04 != 0) => {
            if rex & 0x04 != 0 {
                stub.push(0x44);
            }
            stub.extend_from_slice(&[0x89, 0xC0 | (reg << 3) | 2]);
        }
        0xC7 if reg == 0 && end + 4 == store.len() => {
            stub.push(0xBA);
            stub.extend_from_slice(&store[end..]);
        }
        _ => return Err(STORE_SHAPE),
    }
    stub.extend_from_slice(&[0x49 | if context >= 8 { 0x04 } else { 0 }, 0x89, 0xC0 | ((context & 7) << 3)]);
    stub.extend_from_slice(&[0xFF, 0x25, 0, 0, 0, 0]);
    stub.extend_from_slice(&(hook as u64).to_le_bytes());
    Ok(stub)
}

/// A state store after a slot's Dispatch (its stub passes the store's
/// address, value and the render context): the copies of both objects of
/// the slot entry on the context's current list, then the engine's own
/// store.
pub extern "system" fn slot_write_end(state: usize, value: u32, context: usize) {
    let Some(facts) = FACTS.get() else { stop(NOT_INSTALLED, state as u64, 0) };
    let entry = state.wrapping_sub(facts.state);
    // SAFETY: the live render context of the Dispatch just recorded.
    let list = unsafe { current_list(facts, context) }.unwrap_or_else(|refusal| stop(refusal, entry as u64, context as u64));
    if list == 0 {
        stop(NO_LIST, entry as u64, context as u64);
    }
    for object in entry_objects(entry, facts.detail) {
        // SAFETY: a slot entry's object (engine statics), checked inside.
        let resource = unsafe { object_resource(object) }.unwrap_or_else(|refusal| stop(refusal, object as u64, 0));
        // SAFETY: the context's current list (checked against the console
        // table inside) and the object's live texture.
        if let Err(refusal) = unsafe { enginehook_d3d12::console::list::record_write_end_copy(list as *mut _, resource as *mut _) } {
            stop(refusal, object as u64, list as u64);
        }
        count!(SLOT_COPIES);
    }
    // SAFETY: the engine's state dword the replaced store writes.
    unsafe { (state as *mut u32).write_volatile(value) };
}

/// The slot the readers take after an advance to `index`. Pure.
pub(super) fn read_slot(index: u32, ahead: usize, slots: usize) -> Option<usize> {
    let index = index as usize;
    (slots != 0 && index < slots).then(|| (index + ahead) % slots)
}

/// A slot object whose copy the gate does not wait for: no copy since the
/// last take is accepted when the reader does not read it (state not 1) or
/// the gate took a copy before (`taken`: it waited that copy's queue fence,
/// direct or compute, or stopped). Pure.
pub(super) fn not_recorded_ok(state: u32, taken: bool) -> bool {
    state != 1 || taken
}

type Advance = extern "system" fn(u64, u64, u64) -> u64;

/// Replaces the engine's call: the engine's own advance, then every read
/// object of the slot the readers now take is complete.
pub extern "system" fn slot_gate(a1: u64, a2: u64, a3: u64) -> u64 {
    let Some(facts) = FACTS.get() else { stop(NOT_INSTALLED, 0, 0) };
    // SAFETY: the engine's function, verified against the row's rel32.
    let engine: Advance = unsafe { std::mem::transmute::<usize, Advance>(facts.advance) };
    let answer = engine(a1, a2, a3);
    // SAFETY: the engine's frame index dword at the row's address.
    let index = unsafe { (facts.index as *const u32).read_volatile() };
    let Some(slot) = read_slot(index, facts.read_ahead, facts.slots) else { stop(SLOT, facts.index as u64, u64::from(index)) };
    for group in 0..facts.groups {
        let entry = facts.objects[group] + slot * facts.strides[group];
        // SAFETY: a slot entry of the engine statics.
        let state = unsafe { ((entry + facts.state) as *const u32).read_volatile() };
        for object in entry_objects(entry, facts.detail) {
            gate_object(object, state, slot);
        }
    }
    answer
}

/// The gate for one object of a read slot entry whose state is `state`.
fn gate_object(object: usize, state: u32, slot: usize) {
    // SAFETY: a slot entry's object (engine statics); each pointer checked
    // inside.
    let resource = match unsafe { object_resource(object) } {
        Ok(resource) => resource,
        Err(_) if state != 1 => return,
        Err(refusal) => stop(refusal, object as u64, u64::from(state)),
    };
    // A live slot texture exists only after the device seam published it.
    let Some(owner) = device::owner() else { stop(DEVICE_MISSING, object as u64, 0) };
    match ready(owner, resource) {
        Ok(_) => count!(SLOT_WAITS),
        Err(NotReady { refusal, .. }) if refusal == NOT_RECORDED => {
            match host::taken_before(resource as *mut _) {
                Some(taken) if not_recorded_ok(state, taken) => {}
                Some(_) => stop(NOT_RECORDED, object as u64, u64::from(state)),
                None => stop(UNREGISTERED, object as u64, resource as u64),
            }
        }
        Err(not_ready) => not_ready.stop(&[
            ("object", Value::Hex(object as u64)),
            ("slot", Value::U(slot as u64)),
            ("state", Value::U(u64::from(state))),
        ]),
    }
}
