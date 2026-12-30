//! The lock and unlock of a CPU-written buffer (`Purpose::Upload {
//! persistent_map: false }`, the light grid's index list): the lock answers
//! a fenced staging slot of the booked buffer, the unlock records its copy.
//!
//! The engine's device-arm lock of the list (mode 2, offset 0) never reads
//! back and writes from the start; its unlock is the end of the write
//! (`texture::lock::unlock`, which replaces it, calls [`unlock`] for a buffer
//! record).
//!
//! Written extent: the writer (vtable slot 3) returns the count of `u32`
//! indices it appended from 0, and the engine stores it at `[object+0x24]`
//! before it unlocks the list (`rsi` = the grid object). Row
//! `cpu_write_end_light_grid_a05d80` (form `cpu-write-end`) turns that call
//! into [`light_grid_write_end`], which ends the write with the count as the
//! copy's extent: the copy carries just the indices the write stored.

use std::num::NonZeroU64;
use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::plan::Purpose;
use enginehook_contract::refusal::{Refusal, Value, stop_with};
use enginehook_core::resources::Key;
use enginehook_d3d12::resource::HostResource;
use enginehook_d3d12::resource::cpu_write::BufferWriteFault;
use enginehook_telemetry::count;

use super::lock::{LockAnswer, LockMode};
use super::{CPU_READ_OF_GPU_UPLOAD, HOST_NOT_BUFFER};
use crate::device::DeviceOwner;

enginehook_telemetry::counters! {
    // A CPU write of a buffer ended: one copy recorded.
    pub UNLOCK_BUFFER_COMMITTED = "unlock/buffer-committed";
    // The light grid's list unlock reached through its write-end row: the
    // copy carries the written extent.
    pub UNLOCK_WRITTEN_EXTENT = "unlock/buffer-written-extent";
}

/// The write-end row's facts (`sites/buffer.toml`, form `cpu-write-end`):
/// the object offset of the written element count, and an element's bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WriteEndFacts {
    pub written_offset: usize,
    pub element_bytes: usize,
}

static WRITTEN_OFFSET: AtomicUsize = AtomicUsize::new(0);
static ELEMENT_BYTES: AtomicUsize = AtomicUsize::new(0);

/// Publishes the row's facts (installer, before the patch).
pub(super) fn set_end_facts(facts: WriteEndFacts) {
    WRITTEN_OFFSET.store(facts.written_offset, Ordering::Relaxed);
    ELEMENT_BYTES.store(facts.element_bytes, Ordering::Relaxed);
}

/// The write-end row's call stub: `mov rdx, rsi` (the grid object, second
/// argument) and a far jump to `hook`; `rcx` already holds the lock record.
/// The hook's `ret` returns behind the replaced call.
pub(super) fn write_end_stub(hook: usize) -> [u8; 17] {
    let mut stub = [0u8; 17];
    stub[..3].copy_from_slice(&[0x48, 0x89, 0xF2]);
    stub[3..9].copy_from_slice(&[0xFF, 0x25, 0, 0, 0, 0]);
    stub[9..].copy_from_slice(&(hook as u64).to_le_bytes());
    stub
}

/// The bytes a write stored: `count` elements of `element_bytes`.
pub fn written_bytes(count: u32, element_bytes: usize) -> Result<u64, Refusal> {
    if element_bytes == 0 {
        return Err(super::NOT_INSTALLED);
    }
    u64::from(count).checked_mul(element_bytes as u64).ok_or(WRITE_END_EXTENT)
}

/// The written extent past the lock's range, or no grid object at the call.
pub const WRITE_END_EXTENT: Refusal = Refusal::new("buffer-cpu-write-end-extent");
/// The write-end row's lock record does not name a CPU-written buffer.
pub const WRITE_END_NOT_CPU_WRITTEN: Refusal = Refusal::new("buffer-cpu-write-end-not-cpu-written");


/// A lock of a CPU-written buffer that does not start at 0 or reaches past
/// the buffer: the unlock copies the whole buffer from the slot's start.
pub const CPU_WRITE_RANGE: Refusal = Refusal::new("buffer-cpu-write-range");
/// The uploader answered a buffer copy with fence 0 (it never does).
pub const CPU_WRITE_ZERO_FENCE: Refusal = Refusal::new("buffer-cpu-write-zero-fence");

/// Whether a lock of a CPU-written buffer is the shape its write takes:
/// no CPU read, from offset 0, inside the buffer.
pub fn check(mode_byte: u8, offset: u64, lock_size: u64, size: u64) -> Result<(), Refusal> {
    if LockMode::from_byte(mode_byte)?.reads() {
        return Err(CPU_READ_OF_GPU_UPLOAD);
    }
    if offset != 0 || lock_size == 0 || lock_size > size {
        return Err(CPU_WRITE_RANGE);
    }
    Ok(())
}

/// Answers the lock: a staging slot of the booked buffer (may wait, bounded,
/// for its oldest copy; on a held host outside the book lock).
pub fn lock(owner: &DeviceOwner, key: Key, mode_byte: u8, offset: u64, lock_size: u64) -> Result<LockAnswer, Refusal> {
    let uploader = owner.backend().uploader();
    let mut answer = None;
    let mut fault = None;
    let outcome = owner.book().with_produced(key, |host, _| {
        let HostResource::Buffer(buffer) = host else { return Err(HOST_NOT_BUFFER) };
        let write = buffer.cpu().ok_or(HOST_NOT_BUFFER)?;
        check(mode_byte, offset, lock_size, buffer.size())?;
        match write.lock_range(uploader, lock_size) {
            Ok(ptr) => answer = Some(LockAnswer { ptr, pitch: 0, size: lock_size, unmap: 0 }),
            Err(why) => {
                fault = Some(why);
                return Err(why.refusal);
            }
        }
        Ok(None)
    });
    // A refused slot stops here with its slots and copy clock.
    if let Some(fault) = fault {
        stop_write(owner, key, &fault);
    }
    outcome??;
    answer.ok_or(HOST_NOT_BUFFER)
}

/// Ends the write of the buffer published as `resource` when it is a
/// CPU-written one: records the copy of `written` bytes (`None`: the lock's
/// range) and books its fence as the content's readiness. `None`: not a
/// CPU-written buffer, or a write that stored nothing (no copy).
pub fn unlock(owner: &DeviceOwner, resource: usize, written: Option<u64>) -> Result<Option<u64>, Refusal> {
    let entry = owner.keys().entry(resource);
    let Some(entry) = entry.filter(|e| e.purpose == Some(Purpose::Upload { persistent_map: false })) else {
        return if written.is_some() { Err(WRITE_END_NOT_CPU_WRITTEN) } else { Ok(None) };
    };
    let uploader = owner.backend().uploader();
    let produced = owner.book().with_produced(entry.key, |host, _| {
        let HostResource::Buffer(buffer) = host else { return Err(HOST_NOT_BUFFER) };
        let write = buffer.cpu().ok_or(HOST_NOT_BUFFER)?;
        match write.commit_written(uploader, buffer.resource(), written)? {
            Some(value) => NonZeroU64::new(value).ok_or(CPU_WRITE_ZERO_FENCE).map(Some),
            None => Ok(None),
        }
    })??;
    count!(UNLOCK_BUFFER_COMMITTED);
    Ok(produced.map(NonZeroU64::get))
}

/// Replaces the light grid's list unlock call (row form `cpu-write-end`):
/// `lockrec` is the call's `rcx`, `object` the grid object (`rsi`). Ends the
/// write with the element count the writer stored at the object as the
/// copy's extent.
pub extern "system" fn light_grid_write_end(lockrec: *const u8, object: usize) {
    count!(UNLOCK_WRITTEN_EXTENT);
    let outcome = (|| -> Result<(), Refusal> {
        let owner = crate::device::owner().ok_or(super::DEVICE_MISSING)?;
        if object == 0 {
            return Err(WRITE_END_EXTENT);
        }
        let offset = WRITTEN_OFFSET.load(Ordering::Relaxed);
        // SAFETY: the engine's grid object at this call, which stored the u32 count
        // at this offset right before the call.
        let count = unsafe { ((object + offset) as *const u32).read_unaligned() };
        let bytes = written_bytes(count, ELEMENT_BYTES.load(Ordering::Relaxed))?;
        // SAFETY: the engine's lock record of the list, filled by its lock.
        unsafe { crate::texture::lock::unlock_with(owner, lockrec, Some(bytes)) }.map(|_| ())
    })();
    if let Err(why) = outcome {
        enginehook_contract::refusal::stop(super::SEAM_LOCK, why);
    }
}

/// The stop of a refused buffer CPU write: the book key, every slot's copy
/// value, the wait and the copy clock.
#[cold]
#[inline(never)]
fn stop_write(owner: &DeviceOwner, key: Key, fault: &BufferWriteFault) -> ! {
    let slots = format!("{:?}", fault.fences);
    let frames = enginehook_seam::stack::title_chain_here(6);
    stop_with(
        super::SEAM_LOCK,
        fault.refusal,
        &[
            ("key", Value::U(u64::from(key.index))),
            ("generation", Value::U(u64::from(key.generation))),
            ("slots", Value::Show(&slots)),
            ("last_slot", Value::U(fault.last as u64)),
            ("waited_for", Value::U(fault.waited)),
            ("wait_us", Value::U(fault.wait_us)),
            ("copy_completed", Value::U(fault.completed)),
            ("frames_begun", Value::U(owner.frame().frames())),
            ("title_frames", Value::Show(&frames)),
        ],
    )
}
