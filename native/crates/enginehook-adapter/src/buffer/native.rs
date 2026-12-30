//! The native half of the buffer seams: create, lock and release against the
//! device owner's one `ResourceBook`.
//!
//! Every function here is the whole answer to one engine request. It takes the
//! owner and the engine memory as arguments (the hooks in `hooks.rs` supply
//! the process-wide ones), so the real path is testable on a real owner and a
//! fake record. Failure leaves the record untouched and the book as it was.

use enginehook_contract::plan::{Dst, Plan, Purpose};
use enginehook_contract::refusal::Refusal;
use enginehook_core::resources::{Key, QueueUse, ResourceBook};
use enginehook_d3d12::descriptor::write as cbv;
use enginehook_d3d12::machine::memory::target_log;
use enginehook_d3d12::resource::{D3d12Backend, HostResource, buffer_copy, readback_copy};
use enginehook_telemetry::count;
use windows::core::Interface;

use super::decode::{Entry, content, decode, kept_backing, view_record};
use super::lock::lock as decide_lock;
use super::record::{Record, Request, TAG_DIRECT_BACKING, TAG_TEXTURE, Writeback, lock_off, off};
use super::{
    FILL_END_SHAPE, HOST_NOT_BUFFER, LOCK_SUBRESOURCE, RECORD_NULL, RECORD_UNRELEASED_OWNED, SMALL_BUFFER,
    SOURCE_TOO_LARGE, STREAMED_SOURCE_MISMATCH, STREAMED_SOURCE_RANGE, STREAMED_SOURCE_UNKNOWN, UNKNOWN_KEY,
    VA_RECORD_POOL_EMPTY,
};
use crate::device::DeviceOwner;

/// A buffer whose content is in a GPU chunk at an entry that also needs it
/// on the CPU (the readback slots' initial bytes).
pub const GPU_CONTENT_ENTRY: Refusal = Refusal::new("buffer-gpu-chunk-content-entry");

/// Copies the content the engine stated at a GPU chunk's token address
/// (`chunk` at `offset`, `len` bytes) into the new buffer `key` on the GPU,
/// once at the create, booked as its content and a read of the chunk
/// (`ResourceBook::with_copied`). Used only where a view cannot serve: a
/// constant buffer whose chunk offset D3D12 cannot address as a CBV.
fn copy_from_chunk(book: &ResourceBook<D3d12Backend>, chunk: Key, offset: u64, key: Key, purpose: Purpose, len: u64) -> Result<(), Refusal> {
    let uploader = book.backend().uploader();
    let produced = book.with_copied(chunk, key, |source, dest| {
        let (HostResource::Buffer(s), HostResource::Buffer(d)) = (source, dest) else { return Err(HOST_NOT_BUFFER) };
        let value = buffer_copy::copy_from_buffer(uploader, s.resource(), offset, s.size(), d, purpose, len)?;
        Ok(std::num::NonZeroU64::new(value))
    })?;
    produced.map(|_| ())
}

/// The CBV address alignment D3D12 requires (`D3D12_CONSTANT_BUFFER_DATA_PLACEMENT_ALIGNMENT`).
const CBV_PLACEMENT: u64 = 256;

/// What a release did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Released {
    /// The key was removed and the book entry marked retiring.
    Booked,
    /// The release record named no resource: nothing of ours.
    Nothing,
}

fn buffer_resource(
    book: &ResourceBook<D3d12Backend>,
    key: Key,
) -> Result<windows::Win32::Graphics::Direct3D12::ID3D12Resource, Refusal> {
    book.with(key, |host, _| match host {
        HostResource::Buffer(buffer) => Some(buffer.resource().clone()),
        _ => None,
    })?
    .ok_or(HOST_NOT_BUFFER)
}

/// The content of the request, once: `GpuUpload` is written straight into the
/// mapping (no fence: the GPU has not been given the address yet), `GpuOnly`
/// goes through the book's uploader, which records its fence.
fn put_content(
    book: &ResourceBook<D3d12Backend>,
    key: Key,
    purpose: Purpose,
    source: Option<&[u8]>,
) -> Result<(), Refusal> {
    let Some(bytes) = source.filter(|b| !b.is_empty()) else {
        return Ok(());
    };
    match purpose {
        // Mapped memory the GPU has not been given yet: written in place. The
        // readback arm's content is the engine's own initial value (the prebuild
        // passes 8 zero bytes).
        Purpose::Upload { .. } | Purpose::Readback => book.with(key, |host, _| match host {
            HostResource::Buffer(buffer) => buffer.copy_in(0, bytes),
            _ => Err(HOST_NOT_BUFFER),
        })?,
        _ => book.upload(key, bytes, Dst::Buffer { offset: 0 }).map(|_| ()),
    }
}

/// Bind `& 4` ([`view_record`]): pops the engine's descriptor record and
/// writes the buffer's constant buffer view into it. The desc is checked
/// before a record is taken. Returns the record, which the engine keeps at
/// `+0x38`.
fn write_view_record(
    owner: &DeviceOwner,
    gpu_va: u64,
    view_size: u64,
    va_record: &dyn Fn() -> usize,
) -> Result<u64, Refusal> {
    let size = u32::try_from(view_size).map_err(|_| Refusal::new(cbv::CBV_SHAPE))?;
    let desc = cbv::buffer_cbv_desc(gpu_va, size).map_err(Refusal::new)?;
    let slot = va_record();
    if slot == 0 {
        return Err(VA_RECORD_POOL_EMPTY);
    }
    // On a refusal the slot stays out of the engine's pool: the stop ends
    // the process.
    cbv::create_buffer_cbv(owner.backend().device(), &desc, slot).map_err(Refusal::new)?;
    Ok(slot as u64)
}

/// Handles one buffer create: decode, book, content, then publish the three outputs
/// into the record. `va_record` pops one engine descriptor record (bind `& 4`
/// only).
///
/// # Safety
/// `rec` is writable engine memory of at least `RECORD_WRITE_LEN` bytes;
/// `req` is null or readable for `REQUEST_READ_LEN` bytes, and its source
/// pointer (when non-null) is readable for its stated size during the call;
/// at `Entry::CallerContent` its `+0x10` block is readable for `elem_size * count`.
pub unsafe fn create(
    owner: &DeviceOwner,
    rec: *mut u8,
    req: *const u8,
    entry: Entry,
    slot_capacity: u16,
    va_record: &dyn Fn() -> usize,
) -> Result<(), Refusal> {
    // SAFETY: by this function's contract.
    unsafe { create_inner(owner, rec, req, entry, std::ptr::null(), slot_capacity, va_record) }
}

/// The streamed-content create whose content is the buffer of
/// `source_record` (`super::streamed`): the new buffer is a view of that
/// buffer's memory, no copy. Content at a GPU chunk's token stays a view
/// of the chunk, as at every entry.
///
/// # Safety
/// As [`create`]; `source_record` is a readable engine buffer record through
/// `+0x28`.
pub unsafe fn create_over(
    owner: &DeviceOwner,
    rec: *mut u8,
    req: *const u8,
    source_record: *const u8,
    slot_capacity: u16,
    va_record: &dyn Fn() -> usize,
) -> Result<(), Refusal> {
    if source_record.is_null() {
        return Err(STREAMED_SOURCE_UNKNOWN);
    }
    // SAFETY: by this function's contract.
    unsafe { create_inner(owner, rec, req, Entry::StreamedContent, source_record, slot_capacity, va_record) }
}

/// The source buffer of a streamed-content view: the record's `+0x18` must
/// be the request's block (the body built the request from it), its `+0x20`
/// one of our buffers, at least as long as the view.
pub fn streamed_source(
    owner: &DeviceOwner,
    request: Option<&Request>,
    backing: u64,
    resource: u64,
    size: u64,
) -> Result<Key, Refusal> {
    if request.map(|r| r.block) != Some(backing) || backing == 0 {
        return Err(STREAMED_SOURCE_MISMATCH);
    }
    let key = owner.keys().get(resource as usize).ok_or(STREAMED_SOURCE_UNKNOWN)?;
    let room = owner.book().with(key, |host, _| match host {
        HostResource::Buffer(buffer) => Some(buffer.size()),
        _ => None,
    })?;
    match room {
        Some(room) if size <= room => Ok(key),
        Some(_) => Err(STREAMED_SOURCE_RANGE),
        None => Err(HOST_NOT_BUFFER),
    }
}

/// [`create`] with an optional streamed-content source record (null: none).
///
/// # Safety
/// As [`create_over`] when `source_record` is not null, else as [`create`].
unsafe fn create_inner(
    owner: &DeviceOwner,
    rec: *mut u8,
    req: *const u8,
    entry: Entry,
    source_record: *const u8,
    slot_capacity: u16,
    va_record: &dyn Fn() -> usize,
) -> Result<(), Refusal> {
    if rec.is_null() {
        return Err(RECORD_NULL);
    }
    // SAFETY: by this function's contract.
    let record = unsafe { Record::read(rec) };
    // SAFETY: as above.
    let request = (!req.is_null()).then(|| unsafe { Request::read(req) });
    let plan = decode(&record, request.as_ref(), entry, slot_capacity)?;
    // The stated length is checked against the buffer before any slice is
    // made over it (a slice longer than the content would already be invalid).
    let stated = content(&record, request.as_ref(), entry);
    if stated.is_some_and(|(_, len)| len > plan.size) {
        return Err(SOURCE_TOO_LARGE);
    }
    if let (Some((at, len)), Some(path)) = (stated, crate::content_source::Path::of_buffer(entry)) {
        crate::content_source::note(path, at, len);
    }
    // Content at a GPU chunk's token address is never a CPU slice: the
    // buffer is a view of the chunk's memory at that offset, the bytes the
    // load already put there (seam `create/streamed-chunks-gpu`, "Buffer
    // views"). An asset's own record is released before its chunk's give-back,
    // a streamed-content record up to 4 frames after it: the book keeps the
    // chunk's memory until its last view went.
    let gpu_source = match stated {
        Some((at, len)) if len > 0 => crate::streamed_chunks::gpu_range(at as usize, len)?,
        _ => None,
    };
    if gpu_source.is_some() && entry == Entry::ReadbackSlots {
        return Err(GPU_CONTENT_ENTRY);
    }
    // Content in RAM that the asset's own buffer already holds on the GPU:
    // a view of that buffer at offset 0 (the request's block is its `+0x18`).
    let over = match (gpu_source, source_record.is_null()) {
        (None, false) => {
            // SAFETY: a readable engine buffer record (contract).
            let (backing, resource) = unsafe {
                (
                    source_record.add(off::BACKING).cast::<u64>().read_unaligned(),
                    source_record.add(off::RESOURCE).cast::<u64>().read_unaligned(),
                )
            };
            Some(streamed_source(owner, request.as_ref(), backing, resource, plan.size)?)
        }
        _ => None,
    };
    // SAFETY: the content (request source, or the `+0x10` block at the
    // caller-content entry) is readable for its length during the call.
    let source = stated
        .filter(|_| gpu_source.is_none() && over.is_none())
        .map(|(at, len)| unsafe { std::slice::from_raw_parts(at as *const u8, len as usize) });
    if plan.size <= SMALL_BUFFER {
        count!(super::CREATED_SMALL);
    }
    let book = owner.book();
    // A buffer bound as constants (record bind bit 2) must start on a
    // 256-byte address; the console packs its constants at 16 bytes, so such
    // a chunk range at an unaligned offset gets its own buffer, filled once on
    // the GPU from the chunk. Every other chunk range is a view, no copy.
    let copied = gpu_source.filter(|&(_, offset)| view_record(&record).is_some() && offset % CBV_PLACEMENT != 0);
    if copied.is_some() {
        count!(super::CHUNK_CBV_COPIES);
    }
    let (key, published) = match (gpu_source, over) {
        (Some((chunk, offset)), _) if copied.is_none() => book.create_view(chunk, Plan::Buffer(plan), offset)?,
        (Some(_), _) => book.create_tagged(Plan::Buffer(plan), entry.name())?,
        (None, Some(asset_buffer)) => book.create_view(asset_buffer, Plan::Buffer(plan), 0)?,
        (None, None) => book.create_tagged(Plan::Buffer(plan), entry.name())?,
    };
    if plan.size >= target_log::LARGE {
        target_log::note(published.resource, crate::title_counts::asked);
    }
    // Everything after the book holds the entry rolls back on failure: the
    // entry retires (nothing used it yet) and the map keeps no pointer.
    let publish = || -> Result<Writeback, Refusal> {
        match (gpu_source, copied, over) {
            (None, _, None) => put_content(book, key, plan.purpose, source)?,
            (Some(_), Some((chunk, offset)), _) => copy_from_chunk(book, chunk, offset, key, plan.purpose, stated.map_or(0, |(_, len)| len))?,
            _ => {}
        }
        let gpu_address = match view_record(&record) {
            Some(view_size) => write_view_record(owner, published.gpu_va, view_size, va_record)?,
            None => published.gpu_va,
        };
        let writeback = Writeback::new(
            plan.purpose,
            published.resource as u64,
            gpu_address,
            published.mapped as u64,
        )?;
        owner.keys().insert_buffer(
            published.resource,
            key,
            plan.purpose,
            published.mapped as usize,
        )?;
        if entry == Entry::Bvh {
            // The title fills it with its own copy and reads it on the CPU:
            // the lock's proof is the copy's submission
            // (`enginehook_d3d12::resource::readback_copy`).
            readback_copy::register(published.resource as usize)?;
        }
        if entry == Entry::ReadbackSlots {
            // The child the write-end copies land in; its initial bytes are
            // the parent's (the engine's request source).
            super::readback::attach_child(owner, key, published.resource, plan.size, source)?;
        }
        Ok(writeback)
    };
    let writeback = match publish() {
        Ok(writeback) => Writeback {
            backing: kept_backing(request.as_ref(), entry).unwrap_or(writeback.backing),
            ..writeback
        },
        Err(refusal) => {
            // Rolled back even when the insert was the failing step: remove
            // only a pointer this call put in (a duplicate keeps its owner).
            if owner.keys().get(published.resource) == Some(key) {
                owner.keys().remove(published.resource);
            }
            if entry == Entry::Bvh {
                readback_copy::unregister(published.resource as usize);
            }
            let _ = book.release(key, 0);
            return Err(refusal);
        }
    };
    // The engine owns one COM reference on +0x20; the book keeps its own.
    let engine_reference = match buffer_resource(book, key) {
        Ok(resource) => resource.into_raw() as u64,
        Err(refusal) => {
            owner.keys().remove(published.resource);
            let _ = super::readback::release_child(owner, key, published.resource);
            readback_copy::unregister(published.resource as usize);
            let _ = book.release(key, 0);
            return Err(refusal);
        }
    };
    debug_assert_eq!(engine_reference, writeback.resource);
    // SAFETY: `rec` is writable for RECORD_WRITE_LEN bytes (contract).
    unsafe {
        rec.add(off::BACKING)
            .cast::<u64>()
            .write_unaligned(writeback.backing);
        rec.add(off::RESOURCE)
            .cast::<u64>()
            .write_unaligned(engine_reference);
        rec.add(off::GPU_ADDRESS)
            .cast::<u64>()
            .write_unaligned(writeback.gpu_address);
    }
    Ok(())
}

/// The fill end of a triangle batch (`super::fill_end`): copies the engine's
/// block, which the filled-content create left at the record's `+0x18`, once
/// into the record's booked GPU-only buffer. The book's upload records the
/// copy's fence; every engine submission after this waits it.
///
/// # Safety
/// `rec` is null or a readable engine record through `+0x28`, whose `+0x18`
/// (when not 0) is the engine's block, readable for `elem_size * count`.
pub unsafe fn fill_complete(owner: &DeviceOwner, rec: *const u8) -> Result<(), Refusal> {
    if rec.is_null() {
        return Err(RECORD_NULL);
    }
    // SAFETY: by this function's contract.
    let (record, block, resource) = unsafe {
        (
            Record::read(rec),
            rec.add(off::BACKING).cast::<usize>().read_unaligned(),
            rec.add(off::RESOURCE).cast::<usize>().read_unaligned(),
        )
    };
    let entry = owner.keys().entry(resource).ok_or(UNKNOWN_KEY)?;
    if entry.purpose != Some(Purpose::GpuOnly) || block == 0 {
        return Err(FILL_END_SHAPE);
    }
    let len = record.lock_size() as usize;
    if len == 0 {
        return Err(FILL_END_SHAPE);
    }
    crate::content_source::note(crate::content_source::Path::BufferFillEnd, block as u64, len as u64);
    // SAFETY: the engine's block, readable for its record's size (contract).
    let bytes = unsafe { std::slice::from_raw_parts(block as *const u8, len) };
    owner.book().upload(entry.key, bytes, Dst::Buffer { offset: 0 }).map(|_| ())
}

/// Handles one CPU lock of a booked buffer. Writes `+0x00 ptr`, `+0x08 0`,
/// `+0x10 0`, `+0x18 size`; on refusal nothing.
///
/// The `+0x38` word is read the way the engine's own lock reads it: a byte
/// offset added to `+0x18` for a tag-44 record whose backing `+0x18` is not 0,
/// the `Map` subresource (so it must be 0 for a buffer) for every other
/// record, a tag-44 record without backing included, whose lock adds `+0x14`
/// when `flags & 0x2040` instead.
///
/// # Safety
/// `lockrec` is readable and writable for `lock_off::LEN` bytes and its
/// `+0x30` is a readable engine buffer record of `RECORD_READ_LEN + 0x10`
/// bytes (through `+0x20`).
pub unsafe fn lock(owner: &DeviceOwner, lockrec: *mut u8) -> Result<crate::texture::lock::Locked, Refusal> {
    if lockrec.is_null() {
        return Err(RECORD_NULL);
    }
    // SAFETY: by this function's contract.
    let (rec_ptr, word, mode) = unsafe {
        (
            lockrec
                .add(lock_off::RECORD)
                .cast::<usize>()
                .read_unaligned() as *const u8,
            lockrec.add(lock_off::OFFSET).cast::<u32>().read_unaligned(),
            lockrec.add(lock_off::MODE).read(),
        )
    };
    if rec_ptr.is_null() {
        return Err(RECORD_NULL);
    }
    // SAFETY: the engine record is readable through `+0x20` (contract).
    let (record, record_offset, backing, resource) = unsafe {
        (
            Record::read(rec_ptr),
            rec_ptr
                .add(off::RECORD_OFFSET)
                .cast::<u32>()
                .read_unaligned(),
            rec_ptr.add(off::BACKING).cast::<usize>().read_unaligned(),
            rec_ptr.add(off::RESOURCE).cast::<usize>().read_unaligned(),
        )
    };
    if record.tag() == TAG_TEXTURE {
        // The texture arm (tag 0x980).
        // SAFETY: a texture record is read through its compact descriptor
        // (`+0x45`), inside the engine record the lock was given.
        return unsafe { crate::texture::lock::lock(owner, lockrec, rec_ptr) };
    }
    // Lock-free: purpose and mapping are fixed at create and stored with the
    // pointer; the book is not touched.
    let entry = owner.keys().entry(resource).ok_or(UNKNOWN_KEY)?;
    let purpose = entry.purpose.ok_or(HOST_NOT_BUFFER)?;
    let mapped = entry.mapped;
    let offset = if record.tag() == TAG_DIRECT_BACKING && backing != 0 {
        u64::from(word)
    } else {
        if word != 0 {
            return Err(LOCK_SUBRESOURCE);
        }
        if record.has_record_offset() {
            u64::from(record_offset)
        } else {
            0
        }
    };
    let readback = (purpose == Purpose::GpuOnly)
        .then(|| super::readback::lock_child(owner, entry.key, resource, mode, offset, u64::from(record.lock_size())))
        .flatten();
    let answer = if let Some(answer) = readback {
        // A GPU-written slot buffer: its readback child (`super::readback`).
        answer?
    } else if purpose == Purpose::Readback {
        // A buffer the title copies into and reads (`super::readback`).
        match super::readback::lock_title_copy(owner, resource, mapped, mode, offset, u64::from(record.lock_size()))? {
            Some(answer) => answer,
            // The copy is in flight: nothing written, the lock fails.
            None => return Ok(crate::texture::lock::Locked::Declined),
        }
    } else if purpose == (Purpose::Upload { persistent_map: false }) {
        // A CPU-written buffer: a fenced staging slot (`super::cpu_write`).
        super::cpu_write::lock(owner, entry.key, mode, offset, u64::from(record.lock_size()))?
    } else {
        decide_lock(mode, purpose, mapped, offset, u64::from(record.lock_size()))?
    };
    // SAFETY: `lockrec` is writable for `lock_off::LEN` bytes (contract).
    unsafe {
        lockrec
            .add(lock_off::PTR)
            .cast::<u64>()
            .write_unaligned(answer.ptr as u64);
        lockrec
            .add(lock_off::PITCH)
            .cast::<u64>()
            .write_unaligned(u64::from(answer.pitch));
        lockrec
            .add(lock_off::UNMAP)
            .cast::<u64>()
            .write_unaligned(answer.unmap as u64);
        lockrec
            .add(lock_off::SIZE)
            .cast::<u32>()
            .write_unaligned(answer.size as u32);
    }
    Ok(crate::texture::lock::Locked::Answered)
}

/// Handles the engine's final buffer release (`[1]` VA record, `[2]` kind,
/// `[3]` owned backing). Books the retirement; the engine then drops its own
/// COM reference by running its own code.
///
/// The book reads every engine queue's newest allocated value at release
/// ([`ResourceBook::release`] over `Backend::queue_issued`): every list the
/// engine submitted that could read this buffer is ordered at or below it, so
/// the buffer is destroyed only after each queue's fence passes it. The book's
/// own upload (a copy on the uploader's queue) is tracked separately on the
/// copy clock by the book itself.
///
/// # Safety
/// `release_rec` is readable for four `u64`s.
pub unsafe fn release(
    owner: &DeviceOwner,
    release_rec: *const u64,
) -> Result<Released, Refusal> {
    if release_rec.is_null() {
        return Err(RECORD_NULL);
    }
    // SAFETY: by this function's contract.
    let (resource, owned_backing) = unsafe {
        (
            release_rec.read_unaligned(),
            release_rec.add(3).read_unaligned(),
        )
    };
    if resource == 0 {
        return Ok(Released::Nothing);
    }
    if owned_backing != 0 {
        return Err(RECORD_UNRELEASED_OWNED);
    }
    let key = owner.keys().remove(resource as usize).ok_or(UNKNOWN_KEY)?;
    super::readback::release_child(owner, key, resource as usize)?;
    owner.first_words().release(key);
    readback_copy::unregister(resource as usize);
    owner.book().release(key, QueueUse::NONE)?;
    Ok(Released::Booked)
}
