//! The CPU-written side of a buffer (`Purpose::Upload { persistent_map:
//! false }`), as a PC title rewrites a buffer the GPU reads through a fixed
//! view: the buffer is an ordinary DEFAULT buffer; each CPU write lands in
//! one of [`SLOTS`] copies of a persistently mapped GPU-upload staging
//! buffer, and the end of the write records one `CopyBufferRegion` of the
//! whole buffer into the uploader's open batch (`record_live`: a copy over
//! content is an overwrite; a
//! buffer has no layout and is simultaneous-access by D3D12's definition,
//! and the engine queues wait on the batch before their next lists).
//! Readiness is the batch fence.
//!
//! A write never lands on staging a recorded copy still reads: the next slot
//! after the last one whose copy completed is taken, else the lock waits
//! (bounded, counted and timed `texture/cpu-write-wait`) for the oldest
//! copy's fence (`texture::cpu::take_slot`).
//!
//! The copy takes the range the engine says the write stored, from the buffer's start: the extent the
//! writer states at the end of its write (`commit_written`, the light grid's index count), else the
//! lock's range (`lock_range`). The slot holds bytes of an older write outside that range and the buffer
//! keeps older bytes past it. That is sound only for a writer whose readers read just what the same write
//! stored; the adapter admits this purpose only at such a row. Bytes copied against the buffer's size are
//! counted (`buffer/cpu-write-copy-bytes`, `buffer/cpu-write-full-bytes`).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use enginehook_contract::refusal::Refusal;
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

use super::alloc::Allocator;
use super::upload::Uploader;
use crate::heap::HeapKind;
use crate::texture::cpu::{Mapped, SLOTS, take_slot};

/// Every staging copy is still read by a recorded copy after the wait.
pub const WRITE_IN_FLIGHT: Refusal = Refusal::new("buffer-cpu-write-in-flight");
/// The oldest copy that reads the staging did not complete: the card stood
/// still for [`crate::fence::STALL_MS`].
pub const WRITE_STALLED: Refusal = Refusal::new("buffer-cpu-write-stalled");
/// A second lock whose write has not ended.
pub const WRITE_RELOCKED: Refusal = Refusal::new("buffer-cpu-write-relocked");
/// The end of a write that no lock started.
pub const WRITE_NOT_LOCKED: Refusal = Refusal::new("buffer-cpu-write-not-locked");
/// A lock range that is empty or reaches past the buffer.
pub const WRITE_RANGE: Refusal = Refusal::new("buffer-cpu-write-lock-range");
/// A written extent past the range the lock handed out.
pub const WRITE_EXTENT: Refusal = Refusal::new("buffer-cpu-write-extent");

enginehook_telemetry::counters! {
    // A CPU write of a buffer ended: units = bytes its copy carries.
    pub COPY_BYTES = "buffer/cpu-write-copy-bytes";
    // The same ends: units = the buffer's whole size (the copy before the
    // written extent was carried).
    pub FULL_BYTES = "buffer/cpu-write-full-bytes";
    // A write that stored nothing: no copy recorded.
    pub EMPTY = "buffer/cpu-write-empty";
}

/// The bytes the end of a write copies: the writer's stated extent, else the
/// lock's range; an extent past the lock's range is [`WRITE_EXTENT`].
pub fn copy_len(lock_len: u64, written: Option<u64>) -> Result<u64, Refusal> {
    match written {
        Some(bytes) if bytes > lock_len => Err(WRITE_EXTENT),
        Some(bytes) => Ok(bytes),
        None => Ok(lock_len),
    }
}

/// Bytes between staging slots (`D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT`,
/// more than any buffer copy needs).
const SLOT_ALIGN: u64 = 512;

struct Slots {
    /// Per slot: the batch value of the last copy that reads it.
    fences: [u64; SLOTS],
    /// The slot the last ended write used.
    last: usize,
    /// The slot of a write in progress and the bytes its lock handed out.
    locked: Option<(usize, u64)>,
}

/// A refused CPU write of a buffer: its slots and the copy clock.
#[derive(Clone, Copy, Debug)]
pub struct BufferWriteFault {
    pub refusal: Refusal,
    pub fences: [u64; SLOTS],
    pub last: usize,
    /// The copy value waited for (0: no wait).
    pub waited: u64,
    pub wait_us: u64,
    pub completed: u64,
}

/// The CPU-written side of a buffer.
pub struct BufferWrite {
    staging: Mapped,
    size: u64,
    slot_bytes: u64,
    /// A copy gave the buffer content (set while recording, under the batch
    /// lock): the next copy may race engine lists reading it.
    content: AtomicBool,
    slots: crate::locks::TimedMutex<Slots>,
}

impl BufferWrite {
    pub(crate) fn new(allocator: &Arc<Allocator>, size: u64) -> Result<Self, Refusal> {
        let slot_bytes = size.next_multiple_of(SLOT_ALIGN);
        let staging = Mapped::new(allocator, HeapKind::GpuUpload, slot_bytes * SLOTS as u64)?;
        Ok(Self {
            staging,
            size,
            slot_bytes,
            content: AtomicBool::new(false),
            slots: crate::locks::TimedMutex::new(&crate::locks::CPU_WRITE_SLOTS, Slots { fences: [0; SLOTS], last: SLOTS - 1, locked: None }),
        })
    }

    fn state(&self) -> std::sync::MutexGuard<'_, Slots> {
        self.slots.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The persistent mapping of the staging (what the create publishes).
    pub fn mapped(&self) -> usize {
        self.staging.ptr as usize
    }

    /// Bytes behind [`Self::mapped`].
    pub fn mapped_len(&self) -> u64 {
        self.staging.len()
    }

    /// Starts a CPU write of the whole buffer ([`Self::lock_range`]).
    pub fn lock(&self, uploader: &Uploader) -> Result<usize, BufferWriteFault> {
        self.lock_range(uploader, self.size)
    }

    /// Starts a CPU write of the buffer's first `len` bytes (the engine's lock
    /// range): the CPU pointer of a staging slot no recorded copy still
    /// reads. May wait (bounded) for the oldest copy: call it outside the
    /// book lock.
    pub fn lock_range(&self, uploader: &Uploader, len: u64) -> Result<usize, BufferWriteFault> {
        let mut st = self.state();
        let fault = |st: &Slots, refusal, waited, wait_us| BufferWriteFault {
            refusal,
            fences: st.fences,
            last: st.last,
            waited,
            wait_us,
            completed: uploader.executed(waited),
        };
        if len == 0 || len > self.size {
            return Err(fault(&st, WRITE_RANGE, 0, 0));
        }
        if st.locked.is_some() {
            return Err(fault(&st, WRITE_RELOCKED, 0, 0));
        }
        let slot = take_slot(&st.fences, st.last, uploader, WRITE_STALLED, WRITE_IN_FLIGHT)
            .map_err(|(refusal, value, wait_us)| fault(&st, refusal, value, wait_us))?;
        st.locked = Some((slot, len));
        Ok(self.staging.ptr as usize + (slot as u64 * self.slot_bytes) as usize)
    }

    /// Ends the CPU write: records the copy of the lock's range of the slot
    /// into `destination` (the buffer) and answers the batch value that
    /// proves it. Never waits.
    pub fn commit(&self, uploader: &Uploader, destination: &ID3D12Resource) -> Result<u64, Refusal> {
        self.commit_written(uploader, destination, None)?.ok_or(WRITE_RANGE)
    }

    /// Ends the CPU write whose writer stated it stored the buffer's first
    /// `written` bytes (`None`: the lock's range, [`copy_len`]): records the
    /// copy of just those bytes and answers its batch value; `None` when the
    /// write stored nothing (no copy, the slot is free again). Never waits.
    pub fn commit_written(
        &self,
        uploader: &Uploader,
        destination: &ID3D12Resource,
        written: Option<u64>,
    ) -> Result<Option<u64>, Refusal> {
        let mut st = self.state();
        let (slot, lock_len) = st.locked.ok_or(WRITE_NOT_LOCKED)?;
        // A refused extent ends the write too: the slot holds no recorded copy.
        st.locked = None;
        let len = copy_len(lock_len, written)?;
        enginehook_telemetry::count!(COPY_BYTES, len);
        enginehook_telemetry::count!(FULL_BYTES, self.size);
        if len == 0 {
            enginehook_telemetry::count!(EMPTY);
            return Ok(None);
        }
        let source = self.staging.resource();
        let offset = slot as u64 * self.slot_bytes;
        let record = |list: &crate::resource::upload::UploadList<'_>| {
            // SAFETY: both buffers outlive the recording (the book holds the
            // buffer until the batch fence is booked; the staging is part of
            // it); `len` is at most the lock's range, inside the buffer and
            // the slot. A DEFAULT buffer in COMMON is promoted to COPY_DEST
            // and decays after the batch executes.
            unsafe { list.raw().CopyBufferRegion(destination, 0, source, offset, len) };
            self.content.store(true, Ordering::Release);
            Ok(None)
        };
        // The lease names the destination: the batch then GPU-waits only a
        // producer load into this buffer (none exists: a stored load takes a
        // GPU-only buffer). An unnamed overwrite would order the batch, and
        // every engine queue behind it, after every pending load's I/O.
        // A buffer copy, no barrier: the copy queue.
        let lease = uploader.lease_for(destination, super::upload::Region::bytes(0, len), crate::resource::upload::Class::Visible).on(super::upload::Engine::Copy);
        let value = uploader.record_live(lease, || self.content.load(Ordering::Acquire), record)?;
        st.fences[slot] = value;
        st.last = slot;
        Ok(Some(value))
    }
}
