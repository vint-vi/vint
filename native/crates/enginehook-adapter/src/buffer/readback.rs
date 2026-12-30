//! GPU-written slot buffers the engine reads on the CPU.
//!
//! - **Create** (row `readback_slots_236eeb0`, entry `ReadbackSlots`): the
//!   parent is a GPU-only UAV buffer in VRAM; [`attach_child`] books one
//!   `Purpose::Readback` buffer of the same size, writes the engine's initial
//!   content into it (the request source, the same bytes the parent gets) and
//!   ties it to the parent (`ResourceBook::readback`, console registry).
//! - **Write end** (row `readback_write_end_53f1950`): the engine's own step
//!   that marks the slot it just had a Dispatch write; after it, [`write_end`]
//!   records the copy of that slot's buffer into its child on the context's
//!   current list. When the context submitted between the Dispatch and this
//!   step (its list field null), the copy goes on the context's next list,
//!   opened by the engine's own open (row `callee_list_open`) exactly as any
//!   engine command recorded there would open it ([`current_list`]); same
//!   queue, so it runs after the submitted Dispatch.
//! - **Read** (the generic lock, read mode): [`lock_child`] waits (bounded)
//!   for the copy whose bytes the child holds and answers the child's mapping.
//! - **Retirement**: the parent's release releases the child
//!   ([`release_child`]).

use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::plan::{BufferFlags, BufferPlan, Plan, Purpose};
use enginehook_contract::refusal::{Refusal, Value, hex, stop_with};
use enginehook_core::resources::{Key, QueueUse, ReadbackChild};
use enginehook_core::resources::Backend;
use enginehook_d3d12::resource::HostResource;
use enginehook_d3d12::resource::readback_copy::{self, CopyState};
use enginehook_d3d12::texture::readback::{self as host, Settled};
use enginehook_seam::stack::{describe, title_callers};
use enginehook_telemetry::count;

use super::lock::{LockAnswer, LockMode};
use super::hooks::{CALLEES, LIST_OPEN};
use super::record::off;
use super::{HOST_NOT_BUFFER, LOCK_PURPOSE_UNPORTED, LOCK_RANGE_OVERFLOW, NOT_INSTALLED, SEAM_LOCK};
use crate::device::{self, DeviceOwner};

/// A write lock of a GPU-written slot buffer: the CPU never writes it.
pub const LOCK_WRITE: Refusal = Refusal::new("buffer-readback-lock-write");
/// The direct queue's wait for the child's copy failed or timed out.
pub const WAIT: Refusal = Refusal::new("buffer-readback-wait");
/// A slot object with the single-slot flag: the engine's write-end step then
/// submits the context itself, unported (no builder call passes it).
pub const SINGLE_SLOT: Refusal = Refusal::new("buffer-readback-slots-single");
/// The written slot's record or resource is null.
pub const SLOT_MISSING: Refusal = Refusal::new("buffer-readback-slot-missing");
/// The stamped slot index is not below the object's slot count: the engine
/// only stores `(slot + 1) % slots` there.
pub const SLOT_RANGE: Refusal = Refusal::new("buffer-readback-slot-range");
/// The context has no current list at the write end, even after the
/// engine's own open of its next list.
pub const NO_LIST: Refusal = Refusal::new("buffer-readback-write-end-list");
/// The written slot's buffer has no readback child.
pub const NO_CHILD: Refusal = Refusal::new("buffer-readback-no-child");

/// The latest copy's queue has no clock in the engine's clock set.
pub const COPY_QUEUE: Refusal = Refusal::new("buffer-readback-copy-queue");

/// Bound of one wait. The engine reads a slot two or three frames after its
/// write, so the copy has normally completed; past this it is a GPU hang or
/// a lost device: a named stop, never a stale answer.
const WAIT_MS: u32 = 2_000;

/// The write-end row's build facts (`sites/buffer.toml`, form
/// `readback-write-end`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WriteEndFacts {
    /// Object: the written slot index in the low 4 bits (`[obj+0x50]`).
    pub state_offset: usize,
    /// Object: the flags word (`[obj+0x54]`).
    pub flags_offset: usize,
    /// The flag of a one-slot object.
    pub single_flag: u32,
    /// Slots of an object without it.
    pub slots: usize,
    /// The engine context's current console list (`[ctx+0x127C8]`; null after the
    /// context's submit closed it).
    pub list_offset: usize,
    /// The argument of the engine's open of the context's next list.
    pub list_open_offset: usize,
}

static FACTS: std::sync::OnceLock<WriteEndFacts> = std::sync::OnceLock::new();
pub static ORIGINAL_WRITE_END: AtomicUsize = AtomicUsize::new(0);

/// Publishes the facts before the row is patched.
pub(super) fn set_facts(facts: WriteEndFacts) {
    let _ = FACTS.set(facts);
}

/// The slot the engine's write-end step just stamped: its stored index
/// (`[obj+0x50] & 0xF`, the index of the stamp it wrote at `obj+0x40+4*i`),
/// refused when it is not one of the object's slots. Pure.
pub fn written_slot(facts: &WriteEndFacts, state: u32, flags: u32) -> Result<usize, Refusal> {
    if flags & facts.single_flag != 0 {
        return Err(SINGLE_SLOT);
    }
    let slot = (state & 0xF) as usize;
    if slot >= facts.slots {
        return Err(SLOT_RANGE);
    }
    Ok(slot)
}

/// The list the write-end copy is recorded on: the context's current list;
/// when the context submitted after the Dispatch (field null), `open` (the
/// engine's own open of the next list, as every engine command recorder
/// calls it on a null list) runs first on `context + list_open_offset`.
///
/// # Safety
/// `context` is null or the engine context, readable at `list_offset`;
/// `open` is the engine's list open (or a test's).
pub unsafe fn current_list(facts: &WriteEndFacts, context: usize, open: impl FnOnce(usize)) -> Result<usize, Refusal> {
    if context == 0 {
        return Err(NO_LIST);
    }
    // SAFETY: by this function's contract.
    let read = || unsafe { ((context + facts.list_offset) as *const usize).read_unaligned() };
    let list = read();
    if list != 0 {
        return Ok(list);
    }
    count!(super::WRITE_END_LIST_OPENS);
    open(context + facts.list_open_offset);
    match read() {
        0 => Err(NO_LIST),
        list => Ok(list),
    }
}

type ListOpen = extern "system" fn(usize);

/// Books `parent`'s readback child (`size` bytes) with the engine's initial
/// content and ties it. Rolls its own booking back on failure.
pub(super) fn attach_child(
    owner: &DeviceOwner,
    parent: Key,
    resource: usize,
    size: u64,
    content: Option<&[u8]>,
) -> Result<(), Refusal> {
    let width = u32::try_from(size).map_err(|_| HOST_NOT_BUFFER)?;
    let plan = Plan::Buffer(BufferPlan { size, stride: 0, flags: BufferFlags::default(), purpose: Purpose::Readback });
    let book = owner.book();
    let (key, published) = book.create(plan)?;
    let tie = ReadbackChild { parent, child: key, mapped: published.mapped, row_pitch: width, rows: 1, last_copy: 0 };
    let done = (|| {
        if let Some(bytes) = content.filter(|b| !b.is_empty()) {
            // Mapped memory the GPU has not been given: written in place.
            book.with(key, |host, _| match host {
                HostResource::Buffer(buffer) => buffer.copy_in(0, bytes),
                _ => Err(HOST_NOT_BUFFER),
            })??;
        }
        book.readback().attach(tie)?;
        host::register(resource as *mut _, host::buffer_child(published.resource as *mut _, width)).inspect_err(|_| {
            book.readback().detach(parent);
        })
    })();
    if let Err(refusal) = done {
        let _ = book.release(key, QueueUse::NONE);
        return Err(refusal);
    }
    count!(super::READBACK_CHILDREN);
    Ok(())
}

/// Releases `parent`'s child, if it has one (the parent's final release).
pub(super) fn release_child(owner: &DeviceOwner, parent: Key, resource: usize) -> Result<(), Refusal> {
    if let Some(tie) = owner.book().readback().detach(parent) {
        host::unregister(resource as *mut _);
        owner.book().release(tie.child, QueueUse::NONE)?;
    }
    Ok(())
}

/// Answers a CPU lock of a GPU-written slot buffer: the child's mapping once
/// the copy it holds has completed. `None` when the buffer has no child.
pub(super) fn lock_child(
    owner: &DeviceOwner,
    parent: Key,
    resource: usize,
    mode: u8,
    offset: u64,
    size: u64,
) -> Option<Result<LockAnswer, Refusal>> {
    let tie = owner.book().readback().of(parent)?;
    Some((|| {
        if !matches!(LockMode::from_byte(mode)?, LockMode::Read) {
            return Err(LOCK_WRITE);
        }
        if offset.checked_add(size).is_none_or(|end| end > u64::from(tie.row_pitch)) {
            return Err(LOCK_RANGE_OVERFLOW);
        }
        match host::settled(resource as *mut _) {
            Settled::Unregistered => return Err(NO_CHILD),
            Settled::Initial => {}
            // Normally a no-op: the reader picks the newest slot stamped 2-3 frames ago,
            // whose copy has completed. Only a flag-2 reader in the first frames, before
            // any slot is that old, reads a slot written this frame: the child holds one
            // copy target, so the bytes of an earlier copy are gone and the copy in
            // flight is waited for rather than read torn. Counted as `fence/cpu-blocks`.
            Settled::Wait(value) => {
                if value > tie.last_copy {
                    let timeline = owner.frame().timeline();
                    timeline.wait_for(value, WAIT_MS).map_err(|why| why.wait_refusal(WAIT))?;
                    owner.book().readback().copied(parent, value);
                }
            }
        }
        count!(super::READBACK_READS);
        let ptr = tie.mapped.checked_add(offset as usize).ok_or(LOCK_RANGE_OVERFLOW)?;
        Ok(LockAnswer { ptr, pitch: 0, size, unmap: 0 })
    })())
}

/// The read decision of a readback buffer the title copies into
/// ([`readback_copy`]), from the copy's state and the queues' completed
/// clocks (the copy's own queue decides). `false`: the copy has not landed,
/// so the lock declines. Pure.
pub fn title_copy_readable(state: CopyState, completed: &QueueUse) -> Result<bool, Refusal> {
    match state {
        // The buffer was booked readback by a create that does not register
        // a title copy: no read decision is ported for it.
        CopyState::Unregistered => Err(LOCK_PURPOSE_UNPORTED),
        // No copy recorded: the bytes the create wrote (the engine's own
        // initial value), which no GPU work targets.
        CopyState::Initial => Ok(true),
        CopyState::Unsubmitted => Ok(false),
        CopyState::Queued { clock, value } => match completed.0.get(clock) {
            None => Err(COPY_QUEUE),
            Some(done) => Ok(value <= *done),
        },
    }
}

/// Answers a CPU lock of a readback buffer the title copies into (the BVH
/// compacted size, entry `Bvh`): its persistent mapping, once the copy's
/// submission completed on its queue. Never waits. `None` while the copy is in
/// flight: the engine's own lock failure. Nothing is allocated and the next
/// call reads again.
pub(super) fn lock_title_copy(
    owner: &DeviceOwner,
    resource: usize,
    mapped: usize,
    mode: u8,
    offset: u64,
    size: u64,
) -> Result<Option<LockAnswer>, Refusal> {
    if !matches!(LockMode::from_byte(mode)?, LockMode::Read) {
        return Err(LOCK_WRITE);
    }
    if mapped == 0 {
        return Err(LOCK_PURPOSE_UNPORTED);
    }
    let state = readback_copy::state(resource);
    let completed = match state {
        CopyState::Queued { .. } => owner.backend().queue_completed(),
        _ => QueueUse::default(),
    };
    if !title_copy_readable(state, &completed)? {
        count!(super::READBACK_COPY_PENDING);
        return Ok(None);
    }
    // Only the Initial read pays the registry lock; a recorded copy never does.
    if state == CopyState::Initial && readback_copy::note_initial_read(resource) > readback_copy::MANY_INITIAL_READS {
        count!(super::READBACK_COPY_NEVER);
        enginehook_telemetry::once! {
            tracing::warn!(resource, "a BVH compacted-size buffer was read many times with no copy recorded into it: the structure stays uncompacted until its build runs");
        }
    }
    count!(super::READBACK_COPY_READS);
    let ptr = usize::try_from(offset).ok().and_then(|o| mapped.checked_add(o)).ok_or(LOCK_RANGE_OVERFLOW)?;
    Ok(Some(LockAnswer { ptr, pitch: 0, size, unmap: 0 }))
}

type WriteEnd = extern "system" fn(usize, usize) -> u64;

/// The detour of an engine function: the engine's own step first, then the
/// copy of the slot it stamped into that buffer's child.
pub extern "system" fn write_end(object: usize, context: usize) -> u64 {
    count!(super::WRITE_END_REQUESTS);
    let fields = |refusal: Refusal, slot: usize, resource: usize| -> ! {
        count!(super::WRITE_END_REFUSED);
        let [call, above] = title_callers();
        let frame = |pc: usize| if pc == 0 { "-".to_owned() } else { describe(pc) };
        let (call, above) = (frame(call), frame(above));
        stop_with(
            SEAM_LOCK,
            refusal,
            &[
                ("object", hex(object as u64)),
                ("context", hex(context as u64)),
                ("slot", hex(slot as u64)),
                ("resource", hex(resource as u64)),
                ("returns_to", Value::Show(&call)),
                ("caller", Value::Show(&above)),
            ],
        )
    };
    let original = ORIGINAL_WRITE_END.load(Ordering::Acquire);
    let list_open = CALLEES[LIST_OPEN].load(Ordering::Relaxed);
    let Some(facts) = FACTS.get().filter(|_| original != 0 && list_open != 0) else { fields(NOT_INSTALLED, 0, 0) };
    // SAFETY: the engine's slot object, as its own step reads it.
    let flags = unsafe { ((object + facts.flags_offset) as *const u32).read_unaligned() };
    if flags & facts.single_flag != 0 {
        fields(SINGLE_SLOT, 0, 0);
    }
    // SAFETY: the detour stored the engine's own entry: same signature.
    let engine: WriteEnd = unsafe { std::mem::transmute::<usize, WriteEnd>(original) };
    let answer = engine(object, context);
    // SAFETY: as above; the step just stored the slot index.
    let state = unsafe { ((object + facts.state_offset) as *const u32).read_unaligned() };
    let slot = written_slot(facts, state, flags).unwrap_or_else(|refusal| fields(refusal, 0, 0));
    // SAFETY: the object's records at `obj + 8*i` and their `+0x20`; each
    // pointer is checked before it is followed.
    let resource = unsafe {
        let record = ((object + 8 * slot) as *const usize).read_unaligned();
        if record == 0 { 0 } else { ((record + off::RESOURCE) as *const usize).read_unaligned() }
    };
    if resource == 0 {
        fields(SLOT_MISSING, slot, 0);
    }
    // SAFETY: the engine context the caller passed (`[TLS+0x12A8]`, on its
    // recording thread); the installer stored the verified entry of the
    // engine's list open (`fn(ctx + 0x12780)`).
    let list = unsafe {
        let open: ListOpen = std::mem::transmute::<usize, ListOpen>(list_open);
        current_list(facts, context, |at| open(at))
    }
    .unwrap_or_else(|refusal| fields(refusal, slot, resource));
    if device::owner().is_none() {
        fields(super::DEVICE_MISSING, slot, resource);
    }
    // SAFETY: the context's current list (checked against the console table
    // inside) and the slot's live native buffer.
    if let Err(refusal) = unsafe { enginehook_d3d12::console::list::record_write_end_buffer_copy(list as *mut _, resource as *mut _) } {
        fields(refusal, slot, resource);
    }
    count!(super::WRITE_END_APPLIED);
    answer
}
