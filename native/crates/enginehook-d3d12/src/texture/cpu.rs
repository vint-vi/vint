//! The CPU-access sides of a texture, as a PC title does them:
//!
//! - **CPU-written** ([`CpuWrite`], `Purpose::Upload`): the texture itself is
//!   an ordinary DEFAULT texture. The CPU writes rows into the texture's
//!   content image ([`CpuImage`]): one copy of the D3D12 copyable footprint
//!   (256-byte row pitch) in normal RAM, owned by the texture for its whole
//!   life, the CPU atlas a PC title keeps for a texture it updates in parts.
//!   The engine's lock is a write lock on the texture's content (mode 2, no
//!   discard): a writer may fill only part of a level and relies on the rest
//!   (the UI glyph atlas adds the new glyphs only), so every lock hands the same rows back with
//!   everything written before. The end of the write copies that one
//!   subresource (one `memcpy`, counted in bytes and timed,
//!   `texture/cpu-write-bytes`, `texture/cpu-write-fill`) into a free slot of
//!   a persistently mapped GPU-upload (ReBAR) staging buffer and records one
//!   `CopyTextureRegion` for it into the uploader's open batch.
//!   Readiness is the batch fence, as for every other upload. The staging
//!   buffer has [`SLOTS`] copies of the footprint so a write never lands on
//!   bytes a recorded copy still reads. [`SLOTS`] is the frames the GPU may
//!   have queued plus the one the CPU writes, so the steady frame (one write
//!   per subresource per update) never waits: the light grid writes each of
//!   its two volumes every second swap, so a slot comes round after six
//!   swaps while the frame-latency wait keeps at most two frames queued.
//!   When every copy of a
//!   subresource is still in flight (an update tick that outruns the GPU,
//!   e.g. a loading screen whose updates run without engine submissions)
//!   the lock waits for the oldest copy's real fence, submitting the open
//!   batch first when it holds that copy, as a PC title's upload staging
//!   does; the wait is counted and timed (`texture/cpu-write-wait`) and
//!   ends: a card that stands still is `texture-cpu-write-stalled`.
//! - **Readback** ([`Readback`], `Purpose::Readback`): one READBACK buffer in
//!   the texture's host footprint, mapped for its whole life. The copy into
//!   it is recorded by the engine's own copy decision, which books the queue
//!   values that carry it ([`Readback::mark_produced`]); a lock answers only
//!   after every one of those values completed, and refuses by name before
//!   (no wait on the frame path, never stale bytes presented as new).
//!
//! Neither side reads an engine record: the engine's layout facts (the
//! console footprint a reader expects) are the adapter's.

use std::ffi::c_void;
use std::sync::{Arc, Mutex};

use enginehook_contract::proof::DIRECT_ROUTE;
use enginehook_contract::refusal::Refusal;
use enginehook_core::resources::QueueUse;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RANGE, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COMMON,
    ID3D12Device, ID3D12Resource,
};

use super::{HostTexture, TextureRefusal, copy_location, copyable, record_texture_barriers, upload_barriers};
use crate::fence::STALL_MS;
use crate::resource::alloc::{Allocator, HeapKind, PlacedResource};
use crate::resource::buffer::buffer_desc;
use crate::resource::upload::Uploader;

enginehook_telemetry::counters! {
    // A CPU write whose every staging copy was still read: the lock waited
    // for the oldest copy's fence (timed).
    pub CPU_WRITE_WAIT = "texture/cpu-write-wait";
    // Bytes of a written subresource copied from the content image into its
    // staging slot at the end of the write (one per unlock).
    pub CPU_WRITE_BYTES = "texture/cpu-write-bytes";
    // That copy (timed): the CPU cost of a CPU write's end.
    pub CPU_WRITE_FILL = "texture/cpu-write-fill";
    // The same ends: units = the bytes of every subresource of the texture
    // (one footprint copy), against `texture/cpu-write-bytes`. The engine's
    // lock names a whole subresource, no smaller range.
    pub CPU_WRITE_FULL_BYTES = "texture/cpu-write-full-bytes";
}

/// Footprint copies in a CPU-written texture's staging buffer: the frames the
/// swap chain lets the GPU queue plus the one the CPU is writing.
pub const SLOTS: usize = crate::present::swapchain::MAX_FRAME_LATENCY as usize + 1;

/// D3D12 placed-footprint offsets are multiples of 512
/// (`D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT`).
const PLACEMENT: u64 = 512;

/// Every footprint copy of the subresource is still read by a recorded copy
/// after the lock waited for the oldest one (another writer took it).
pub const CPU_WRITE_IN_FLIGHT: Refusal = Refusal::new("texture-cpu-write-in-flight");
/// The oldest copy that reads the subresource's staging did not complete: the
/// card stood still for [`STALL_MS`].
pub const CPU_WRITE_STALLED: Refusal = Refusal::new("texture-cpu-write-stalled");
/// A second lock of a subresource whose write has not ended.
pub const CPU_WRITE_RELOCKED: Refusal = Refusal::new("texture-cpu-write-relocked");
/// The end of a write that no lock started.
pub const CPU_WRITE_NOT_LOCKED: Refusal = Refusal::new("texture-cpu-write-not-locked");
/// The subresource is outside the texture.
pub const CPU_SUBRESOURCE: Refusal = Refusal::new("texture-cpu-subresource");
/// The staging or readback buffer could not be placed or mapped.
pub const CPU_STAGING: Refusal = Refusal::new("texture-cpu-staging");
/// The content image of a CPU-written texture could not be allocated.
pub const CPU_IMAGE: Refusal = Refusal::new("texture-cpu-image");
/// A readback lock with no copy into the buffer booked.
pub const READBACK_NO_PRODUCER: Refusal = Refusal::new("readback-no-producer");
/// A readback lock before the copy into the buffer completed.
pub const READBACK_NOT_READY: Refusal = Refusal::new("readback-not-ready");

/// One subresource of the host copyable footprint.
#[derive(Clone, Copy, Debug)]
pub struct Footprint {
    /// Byte offset of the subresource inside one footprint copy.
    pub offset: u64,
    /// Bytes between rows (a multiple of 256).
    pub row_pitch: u32,
    /// Rows per slice (block rows for a block format).
    pub rows: u32,
    /// Slices (3D depth; 1 otherwise).
    pub depth: u32,
    /// The bytes of one row that hold texels.
    pub row_bytes: u64,
    raw: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
}

impl Footprint {
    /// Bytes from the first row to the end of the last row's pitch.
    pub const fn size(&self) -> u64 {
        self.row_pitch as u64 * self.rows as u64 * self.depth as u64
    }

    /// Bytes between slices.
    pub const fn slice_pitch(&self) -> u64 {
        self.row_pitch as u64 * self.rows as u64
    }

    /// The D3D12 placed footprint (offset included).
    pub const fn raw(&self) -> D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
        self.raw
    }
}

/// Where the CPU reads or writes one locked subresource.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rows {
    /// The CPU pointer to the subresource's first row.
    pub ptr: usize,
    /// The subresource's offset inside its buffer (the adapter compares it
    /// with the layout the engine's reader expects).
    pub offset: u64,
    pub row_pitch: u32,
    pub slice_pitch: u64,
    pub size: u64,
}

/// The host copyable footprint of every subresource of `desc` and the bytes
/// one copy of it spans (rounded to whole rows and to [`PLACEMENT`]).
pub fn footprints(device: &ID3D12Device, desc: &D3D12_RESOURCE_DESC, count: u32) -> Result<(Vec<Footprint>, u64), TextureRefusal> {
    let (raw, rows, row_bytes, _) = copyable(device, desc, 0, count)?;
    let mut span = 0u64;
    let out: Vec<Footprint> = raw
        .iter()
        .zip(rows)
        .zip(row_bytes)
        .map(|((f, rows), row_bytes)| Footprint {
            offset: f.Offset,
            row_pitch: f.Footprint.RowPitch,
            rows,
            depth: f.Footprint.Depth.max(1),
            row_bytes,
            raw: *f,
        })
        .collect();
    for f in &out {
        span = span.max(f.offset + f.size());
    }
    Ok((out, span.next_multiple_of(PLACEMENT)))
}

/// A mapped placed buffer: unmapped and its range returned on drop.
pub(crate) struct Mapped {
    placed: Option<PlacedResource>,
    allocator: Arc<Allocator>,
    pub(crate) ptr: *mut u8,
}

// SAFETY: one D3D12 resource and the one mapping D3D12 gave it; COM is
// free-threaded and the pointer is only handed out for ranges inside it.
unsafe impl Send for Mapped {}
unsafe impl Sync for Mapped {}

impl Mapped {
    pub(crate) fn new(allocator: &Arc<Allocator>, class: HeapKind, size: u64) -> Result<Self, Refusal> {
        let desc = buffer_desc(size, D3D12_RESOURCE_FLAG_NONE);
        let placed = allocator.create_placed_resource(class, &desc, D3D12_RESOURCE_STATE_COMMON, None)?;
        let mut mapped = Self { placed: Some(placed), allocator: Arc::clone(allocator), ptr: std::ptr::null_mut() };
        // Readback declares its whole range readable; GPU upload declares no
        // read (the CPU only writes it).
        let range = match class {
            HeapKind::Readback => D3D12_RANGE { Begin: 0, End: size as usize },
            _ => D3D12_RANGE { Begin: 0, End: 0 },
        };
        let mut ptr: *mut c_void = std::ptr::null_mut();
        // SAFETY: subresource 0 of a buffer on a CPU-visible heap; on failure
        // `mapped` drops and returns its range (null `ptr`: no Unmap).
        unsafe { mapped.resource().Map(0, Some(&range), Some(&mut ptr)) }.map_err(|_| CPU_STAGING)?;
        if ptr.is_null() {
            return Err(CPU_STAGING);
        }
        mapped.ptr = ptr.cast();
        Ok(mapped)
    }

    pub(crate) fn resource(&self) -> &ID3D12Resource {
        &self.placed.as_ref().expect("a live mapping holds its resource").resource
    }

    /// Bytes of the mapped allocation (0 once released).
    pub(crate) fn len(&self) -> u64 {
        self.placed.as_ref().map_or(0, |p| p.allocation.size())
    }

    pub(crate) fn take_placed(&mut self) -> Option<PlacedResource> {
        let placed = self.placed.take()?;
        if !self.ptr.is_null() {
            // SAFETY: the one mapping this value took.
            unsafe { placed.resource.Unmap(0, None) };
            self.ptr = std::ptr::null_mut();
        }
        Some(placed)
    }
}

impl Drop for Mapped {
    fn drop(&mut self) {
        if let Some(placed) = self.take_placed() {
            if let Err(why) = self.allocator.free_placed(placed) {
                tracing::error!(why = why.name(), "enginehook texture: CPU-side range not returned");
            }
        }
    }
}

/// The content of a CPU-written texture as the CPU writes it: one copy of
/// the copyable footprint in normal RAM, zeroed at create (the texture has
/// no content before its first write), owned by the [`CpuWrite`] and freed
/// with it. Not a second texture: the GPU never reads it, the CPU never reads
/// the texture; it is the writer's own image that the end of each write
/// copies into a staging slot, as a PC title keeps its glyph atlas.
pub(crate) struct CpuImage {
    ptr: *mut u8,
    len: usize,
}

// SAFETY: one heap allocation owned by this value; the pointer is only
// handed out for subresources a lock state serializes.
unsafe impl Send for CpuImage {}
unsafe impl Sync for CpuImage {}

impl CpuImage {
    /// `len` zeroed bytes; a failed allocation is [`CPU_IMAGE`].
    pub(crate) fn new(len: u64) -> Result<Self, Refusal> {
        let len = usize::try_from(len).map_err(|_| CPU_IMAGE)?;
        let mut bytes = Vec::new();
        bytes.try_reserve_exact(len).map_err(|_| CPU_IMAGE)?;
        enginehook_telemetry::zeroed!(CPU_IMAGE, len, bytes.resize(len, 0u8));
        let ptr = Box::into_raw(bytes.into_boxed_slice()).cast::<u8>();
        Ok(Self { ptr, len })
    }

    pub(crate) fn len(&self) -> usize {
        self.len
    }
}

impl Drop for CpuImage {
    fn drop(&mut self) {
        // SAFETY: the box `new` leaked, with its length, dropped once.
        drop(unsafe { Box::from_raw(std::ptr::slice_from_raw_parts_mut(self.ptr, self.len)) });
    }
}

/// Where a CPU write of one subresource lands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Slot {
    /// No recorded copy reads this footprint copy any more.
    Free(usize),
    /// Every copy is read: wait for this copy value (the oldest), then ask again.
    Wait(u64),
}

/// The slot of the next write: the first one after `last` (rotation) whose
/// copy completed (`fences[s] <= completed`), else the oldest copy's value.
pub fn choose(fences: &[u64; SLOTS], last: usize, completed: u64) -> Slot {
    match (1..=SLOTS).map(|k| (last + k) % SLOTS).find(|&s| fences[s] <= completed) {
        Some(slot) => Slot::Free(slot),
        None => Slot::Wait(fences.iter().copied().min().unwrap_or(0)),
    }
}

/// The slot a CPU write takes: a free one ([`choose`]), else after a bounded
/// wait (counted and timed, `texture/cpu-write-wait`) for the oldest copy's
/// fence. Refused as `stalled` when that copy does not complete and the card
/// stands still for [`STALL_MS`] (device loss keeps its own name), as `in_flight` when every
/// copy is still read after the wait; with the value waited for and the
/// microseconds waited. The clock is the copies' own ([`Uploader::executed`]):
/// a stored load in flight reads no slot, so a slow disk never holds a write.
/// The caller holds its slot state across the call.
pub(crate) fn take_slot(
    fences: &[u64; SLOTS],
    last: usize,
    uploader: &Uploader,
    stalled: Refusal,
    in_flight: Refusal,
) -> Result<usize, (Refusal, u64, u64)> {
    // One resource's copies all run on one route.
    let newest = fences.iter().copied().max().unwrap_or(0);
    let value = match choose(fences, last, uploader.executed(newest)) {
        Slot::Free(slot) => return Ok(slot),
        Slot::Wait(value) => value,
    };
    let started = std::time::Instant::now();
    let waited = enginehook_telemetry::timed!(CPU_WRITE_WAIT, uploader.wait_executed(value, STALL_MS));
    let wait_us = started.elapsed().as_micros() as u64;
    if let Err(why) = waited {
        let refusal = if why == crate::resource::upload::DEVICE_LOST { why } else { stalled };
        return Err((refusal, value, wait_us));
    }
    match choose(fences, last, uploader.executed(newest)) {
        Slot::Free(slot) => Ok(slot),
        Slot::Wait(_) => Err((in_flight, value, wait_us)),
    }
}

/// The facts of a refused CPU write: the subresource's slots and the copy
/// clock when it was refused (the adapter adds the engine's side).
#[derive(Clone, Copy, Debug)]
pub struct WriteFault {
    pub refusal: Refusal,
    pub sub: u32,
    /// Per slot: the copy value that reads it (0: never written).
    pub fences: [u64; SLOTS],
    /// The slot the last ended write used.
    pub last: usize,
    /// The copy value waited for (0: no wait).
    pub waited: u64,
    /// Microseconds the lock waited.
    pub wait_us: u64,
    /// Uploads: what both routes completed, the newest submitted, and the open
    /// batch (0: none).
    pub completed: u64,
    pub signalled: u64,
    pub open: u64,
}

impl WriteFault {
    fn new(refusal: Refusal, sub: u32, uploader: &Uploader) -> Self {
        Self {
            refusal,
            sub,
            fences: [0; SLOTS],
            last: 0,
            waited: 0,
            wait_us: 0,
            completed: uploader.timeline().queue_completed(),
            signalled: uploader.signalled(),
            open: uploader.open_value(),
        }
    }

    /// What the copy at `value` was when refused: `executed`, `submitted`
    /// (to the queue, not completed), `recorded` (in the open batch) or
    /// `none` (never written).
    pub const fn copy_state(&self, value: u64) -> &'static str {
        let value = value & !DIRECT_ROUTE;
        if value == 0 {
            "none"
        } else if value <= self.completed {
            "executed"
        } else if value <= self.signalled {
            "submitted"
        } else {
            "recorded"
        }
    }
}

struct WriteState {
    /// Per subresource, per slot: the batch value of the last copy that reads it.
    fences: Vec<[u64; SLOTS]>,
    /// Per subresource: the slot the last ended write used.
    last: Vec<usize>,
    /// Per subresource: the slot of a write in progress.
    locked: Vec<Option<usize>>,
}

/// The CPU-written side of an `Upload` texture.
pub struct CpuWrite {
    /// The texture's content as the CPU wrote it ([`CpuImage`]): one
    /// footprint copy, the rows every lock hands out.
    image: CpuImage,
    staging: Mapped,
    footprints: Vec<Footprint>,
    /// Bytes of one footprint copy (a multiple of [`PLACEMENT`]).
    slot_bytes: u64,
    state: Mutex<WriteState>,
}

impl CpuWrite {
    pub(super) fn new(
        allocator: &Arc<Allocator>,
        desc: &D3D12_RESOURCE_DESC,
        count: u32,
    ) -> Result<Self, Refusal> {
        let (footprints, slot_bytes) = footprints(allocator.device(), desc, count)?;
        let staging = Mapped::new(allocator, HeapKind::GpuUpload, slot_bytes * SLOTS as u64)?;
        let image = CpuImage::new(slot_bytes)?;
        let n = footprints.len();
        Ok(Self {
            image,
            staging,
            footprints,
            slot_bytes,
            state: Mutex::new(WriteState { fences: vec![[0; SLOTS]; n], last: vec![SLOTS - 1; n], locked: vec![None; n] }),
        })
    }

    fn lock_state(&self) -> std::sync::MutexGuard<'_, WriteState> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The persistent mapping of the staging buffer.
    pub fn mapped(&self) -> usize {
        self.staging.ptr as usize
    }

    /// Bytes behind [`Self::mapped`].
    pub fn mapped_len(&self) -> u64 {
        self.staging.len()
    }

    pub fn footprints(&self) -> &[Footprint] {
        &self.footprints
    }

    /// Bytes of the content image in RAM ([`CpuImage`]).
    pub fn image_len(&self) -> u64 {
        self.image.len() as u64
    }

    /// Starts a CPU write of `sub`: the rows of the content image, holding
    /// everything written to `sub` before (module doc), and the staging slot
    /// the end of the write will fill, one no recorded copy still reads. When
    /// every slot is still read, waits (bounded) for the oldest one's fence,
    /// submitting the open batch first when it holds it. Call it outside the
    /// book lock: it may wait.
    pub fn lock(&self, sub: u32, uploader: &Uploader) -> Result<Rows, WriteFault> {
        let i = sub as usize;
        let f = *self.footprints.get(i).ok_or_else(|| WriteFault::new(CPU_SUBRESOURCE, sub, uploader))?;
        let mut st = self.lock_state();
        let fault = |st: &WriteState, refusal: Refusal, waited: u64, wait_us: u64| WriteFault {
            fences: st.fences[i],
            last: st.last[i],
            waited,
            wait_us,
            ..WriteFault::new(refusal, sub, uploader)
        };
        if st.locked[i].is_some() {
            return Err(fault(&st, CPU_WRITE_RELOCKED, 0, 0));
        }
        // The per-texture state stays held: no other write of this texture
        // can take the slot a wait frees.
        let slot = take_slot(&st.fences[i], st.last[i], uploader, CPU_WRITE_STALLED, CPU_WRITE_IN_FLIGHT)
            .map_err(|(refusal, value, wait_us)| fault(&st, refusal, value, wait_us))?;
        st.locked[i] = Some(slot);
        Ok(Rows {
            ptr: self.image.ptr as usize + f.offset as usize,
            offset: f.offset,
            row_pitch: f.row_pitch,
            slice_pitch: f.slice_pitch(),
            size: f.size(),
        })
    }

    /// Ends the CPU write of `sub`: copies its rows from the content image
    /// into the slot the lock took (one `memcpy` of the subresource), records
    /// the copy of that slot into the texture in the uploader's open batch
    /// and answers the batch value that
    /// proves it. Never waits.
    pub fn commit(&self, sub: u32, uploader: &Uploader, host: &HostTexture) -> Result<u64, Refusal> {
        let i = sub as usize;
        let f = *self.footprints.get(i).ok_or(CPU_SUBRESOURCE)?;
        let mut st = self.lock_state();
        let slot = st.locked.get_mut(i).and_then(Option::take).ok_or(CPU_WRITE_NOT_LOCKED)?;
        let mut placed = f.raw;
        placed.Offset = slot as u64 * self.slot_bytes + f.offset;
        {
            enginehook_telemetry::timed!(CPU_WRITE_FILL);
            enginehook_telemetry::count!(CPU_WRITE_BYTES, f.size());
            enginehook_telemetry::count!(CPU_WRITE_FULL_BYTES, self.slot_bytes);
            // SAFETY: both ranges lie inside their one-footprint-copy
            // allocations (`footprints` placed `f` inside `slot_bytes`); the
            // slot is free (the lock took it after its last copy completed)
            // and the image rows of `sub` are no longer written (the lock
            // state held `sub` until here).
            unsafe {
                std::ptr::copy_nonoverlapping(
                    self.image.ptr.add(f.offset as usize),
                    self.staging.ptr.add(placed.Offset as usize),
                    f.size() as usize,
                );
            }
        }
        let destination = host.resource();
        let source = self.staging.resource();
        let whole_texture = self.footprints.len() == 1;
        let record = |list: &crate::resource::upload::UploadList<'_>| {
            // Read and set under the batch lock, as every texture upload;
            // every check runs before the first list call.
            let start = host.cpu_write_start()?;
            let (to_copy, to_read) = upload_barriers(destination, whole_texture, sub, 1, start, host.layout());
            // A copy-queue record (COMMON rest, no engine queue writes it)
            // takes no texture barrier.
            let copy_queue = super::copy_queue_record(list);
            if !copy_queue {
                super::check_upload_barriers(list, &to_read)?;
                record_texture_barriers(list, &to_copy)?;
            }
            let to = copy_location(destination, None, sub);
            let from = copy_location(source, Some(placed), 0);
            // SAFETY: both resources outlive the recording (the book holds the
            // texture until the batch fence is booked; the staging is part of
            // it); the footprint was produced for this destination.
            unsafe { list.raw().CopyTextureRegion(&to, 0, 0, 0, &from, None) };
            if !copy_queue {
                record_texture_barriers(list, &to_read)?;
            }
            host.set_content();
            Ok(None)
        };
        // A frame's CPU write after the first lands on content engine lists
        // may still read: an overwrite, decided under
        // the batch lock, where `record` gives the texture content.
        let lease = uploader.lease_for(host.resource(), host.region(sub, 1), crate::resource::upload::Class::Visible).on(super::upload_route(host));
        let value = uploader.record_live(lease, || host.has_content(), record)?;
        st.fences[i][slot] = value;
        st.last[i] = slot;
        Ok(value)
    }

    pub(super) fn take_staging(&mut self) -> Option<PlacedResource> {
        self.staging.take_placed()
    }
}

/// The readback side of a `Readback` texture: the READBACK buffer is the
/// texture's published resource.
pub struct Readback {
    buffer: Mapped,
    footprints: Vec<Footprint>,
    span: u64,
    /// Copy targets in the buffer, `span` bytes apart (1, or
    /// `readback::TARGETS` for a latest-completed readback,
    /// `TextureFlags::latest_readback`).
    targets: u32,
    /// The queue values of the submission that carries the copy into the
    /// buffer, booked by the copy decision; `None` until a copy exists.
    produced: Mutex<Option<QueueUse>>,
}

impl Readback {
    pub(super) fn new(allocator: &Arc<Allocator>, desc: &D3D12_RESOURCE_DESC, count: u32, targets: u32) -> Result<Self, Refusal> {
        let (footprints, span) = footprints(allocator.device(), desc, count)?;
        let buffer = Mapped::new(allocator, HeapKind::Readback, span * u64::from(targets.max(1)))?;
        Ok(Self { buffer, footprints, span, targets: targets.max(1), produced: Mutex::new(None) })
    }

    /// Copy targets in the buffer, [`Self::span`] bytes apart.
    pub fn targets(&self) -> u32 {
        self.targets
    }

    /// The READBACK buffer (the texture record's resource).
    pub fn resource(&self) -> &ID3D12Resource {
        self.buffer.resource()
    }

    pub fn mapped(&self) -> usize {
        self.buffer.ptr as usize
    }

    /// Bytes behind [`Self::mapped`].
    pub fn mapped_len(&self) -> u64 {
        self.buffer.len()
    }

    /// Bytes of one copy target (the whole buffer for one target).
    pub fn span(&self) -> u64 {
        self.span
    }

    pub fn footprints(&self) -> &[Footprint] {
        &self.footprints
    }

    /// The copy decision booked a copy into the buffer carried by the
    /// engine queue submission with these values. A later copy replaces the
    /// earlier one (its values are newer on every queue it used).
    pub fn mark_produced(&self, carried_by: QueueUse) {
        let mut produced = self.produced.lock().unwrap_or_else(|p| p.into_inner());
        let mut values = produced.unwrap_or(QueueUse::NONE);
        for (booked, new) in values.0.iter_mut().zip(carried_by.0) {
            *booked = (*booked).max(new);
        }
        *produced = Some(values);
    }

    /// The rows of `sub` for a CPU read, once every queue value of the copy
    /// completed (`completed` is every engine queue's completed value).
    pub fn lock(&self, sub: u32, completed: &QueueUse) -> Result<Rows, Refusal> {
        let f = *self.footprints.get(sub as usize).ok_or(CPU_SUBRESOURCE)?;
        let produced = *self.produced.lock().unwrap_or_else(|p| p.into_inner());
        let produced = produced.ok_or(READBACK_NO_PRODUCER)?;
        if !produced.passed(completed) {
            return Err(READBACK_NOT_READY);
        }
        Ok(Rows {
            ptr: self.buffer.ptr as usize + f.offset as usize,
            offset: f.offset,
            row_pitch: f.row_pitch,
            slice_pitch: f.slice_pitch(),
            size: f.size(),
        })
    }

    pub(super) fn take_buffer(&mut self) -> Option<PlacedResource> {
        self.buffer.take_placed()
    }
}

/// The engine's linear upload source (`TextureFlags::copy_source`): one
/// GPU-upload buffer in the texture's host footprint is the texture's
/// published resource; no GPU texture exists. The engine writes rows through
/// its lock and records its own placed-footprint copy out of it, ordered by
/// its own list and fences, so the lock hands out the rows at once and the
/// unlock ends nothing.
pub struct CopySource {
    buffer: Mapped,
    footprints: Vec<Footprint>,
}

impl CopySource {
    pub(super) fn new(allocator: &Arc<Allocator>, desc: &D3D12_RESOURCE_DESC, count: u32) -> Result<Self, Refusal> {
        let (footprints, span) = footprints(allocator.device(), desc, count)?;
        let buffer = Mapped::new(allocator, HeapKind::GpuUpload, span)?;
        Ok(Self { buffer, footprints })
    }

    /// The upload buffer (the texture record's resource).
    pub fn resource(&self) -> &ID3D12Resource {
        self.buffer.resource()
    }

    pub fn mapped(&self) -> usize {
        self.buffer.ptr as usize
    }

    /// Bytes behind [`Self::mapped`].
    pub fn mapped_len(&self) -> u64 {
        self.buffer.len()
    }

    pub fn footprints(&self) -> &[Footprint] {
        &self.footprints
    }

    /// The rows of `sub` for the engine's CPU write.
    pub fn lock(&self, sub: u32) -> Result<Rows, Refusal> {
        let f = *self.footprints.get(sub as usize).ok_or(CPU_SUBRESOURCE)?;
        Ok(Rows {
            ptr: self.buffer.ptr as usize + f.offset as usize,
            offset: f.offset,
            row_pitch: f.row_pitch,
            slice_pitch: f.slice_pitch(),
            size: f.size(),
        })
    }

    pub(super) fn take_buffer(&mut self) -> Option<PlacedResource> {
        self.buffer.take_placed()
    }
}

/// What a texture has besides its GPU resource. Each side is a box: few
/// textures have one, and the book holds a host for every resource.
pub enum CpuSide {
    /// A GPU-only texture.
    None,
    Write(Box<CpuWrite>),
    /// A persistent CPU plane copied at the engine's frame-ready decision
    /// ([`super::plane::CpuPlane`]).
    Plane(Box<super::plane::CpuPlane>),
    Readback(Box<Readback>),
    /// The engine's linear upload source ([`CopySource`]): no GPU texture.
    Source(Box<CopySource>),
}
