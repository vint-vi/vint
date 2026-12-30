//! The native half of the texture seams: create and release against the
//! device owner's one `ResourceBook`.
//!
//! Every function here is the whole answer to one engine request. It takes
//! the owner and the engine memory as arguments (the hooks in `hooks.rs`
//! supply the process-wide ones), so the real path is testable on a real
//! owner and a fake record. Failure leaves the record untouched and the book
//! as it was.

use enginehook_contract::plan::{Dst, Plan, TexturePlan};
use enginehook_contract::refusal::Refusal;
use enginehook_core::resources::{Key, ResourceBook};
use enginehook_d3d12::machine::memory::target_log;
use enginehook_d3d12::resource::{D3d12Backend, HostResource};
use enginehook_d3d12::texture::gpu_detile;
use enginehook_telemetry::count;
use enginehook_telemetry::reload::{self, Event, Op};
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::core::Interface;

use super::decode::{Content, decode_stated};
use super::record::{Record, Request, off};
use super::{HOST_NOT_TEXTURE, RECORD_NULL, RECORD_UNRELEASED_OWNED, UNKNOWN_KEY};
use crate::device::DeviceOwner;

/// A linear (tightly packed) texture source at a GPU chunk's token address:
/// only a console image (the resource-file window) is ported to the GPU
/// detile.
pub const GPU_CHUNK_LINEAR: Refusal = Refusal::new("texture-gpu-chunk-linear");

/// Where a create's content is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Source<'a> {
    /// No content (GPU-produced, or a stream fills it later).
    None,
    /// CPU bytes, uploaded once.
    Cpu(&'a [u8]),
    /// The console image in a GPU chunk (seam `create/streamed-chunks-gpu`):
    /// `len` bytes at `offset` of the chunk's VRAM buffer, detiled on the GPU.
    Gpu { chunk: Key, offset: u64, len: u64 },
}

/// What a release did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Released {
    /// The key was removed and the book entry marked retiring.
    Booked,
    /// The release record named no resource: nothing of ours.
    Nothing,
}

fn texture_resource(book: &ResourceBook<D3d12Backend>, key: Key) -> Result<ID3D12Resource, Refusal> {
    book.with(key, |host, _| match host {
        HostResource::Texture(texture) => Some(texture.resource().clone()),
        _ => None,
    })?
    .ok_or(HOST_NOT_TEXTURE)
}

/// Handles one texture create: decode, book, content once, then publish
/// `+0x18 = 0` and `+0x20 = resource` into the record.
///
/// # Safety
/// `rec` is writable engine memory of at least `RECORD_READ_LEN` bytes; `req`
/// is null or readable for `REQUEST_READ_LEN` bytes, and its source pointer
/// (when non-null) is readable for the tight size of the texture during the
/// call (the engine's own copy reads exactly that), and its window (when
/// non-null) is readable for the `+0x18` bytes the engine states.
pub unsafe fn create(owner: &DeviceOwner, rec: *mut u8, req: *const u8) -> Result<(), Refusal> {
    if rec.is_null() {
        return Err(RECORD_NULL);
    }
    // SAFETY: by this function's contract.
    let record = unsafe { Record::read(rec) };
    // SAFETY: as above. The window role is the caller seam's statement
    // (`backing::take`), never read from the request bytes.
    let request = (!req.is_null()).then(|| Request {
        window_role: super::backing::take(),
        ..unsafe { Request::read(req) }
    });
    // The caller's CPU-written statement (`cpu_written::take`) and the
    // whole-write one (`whole_write::take`), taken by every create so a stated call's one create always takes it.
    let cpu_written = super::cpu_written::take();
    let whole_write = super::whole_write::take();
    let mut decoded = decode_stated(&record, request.as_ref(), cpu_written)?;
    if let Some(statement) = whole_write {
        super::whole_write::state(&mut decoded.plan, statement)?;
    }
    // The target's optimized clear value, from the engine's state entry the
    // record names (`clear`).
    // SAFETY: the record of this create call, filled by the engine.
    unsafe { super::clear::attach(&record, &mut decoded.plan) };
    // The pairings' statement (`latest::take`): every create under it is a
    // latest-completed readback staging.
    let latest = super::latest::take();
    if latest {
        super::latest::staging_plan(&mut decoded.plan)?;
    }
    match decoded.content {
        Content::Linear { src, len } => crate::content_source::note(crate::content_source::Path::TextureLinear, src, len),
        Content::Window { src, len } => crate::content_source::note(crate::content_source::Path::TextureWindow, src, len),
        Content::None => {}
    }
    let source = match decoded.content {
        Content::None => Source::None,
        Content::Linear { src, len } | Content::Window { src, len } => match crate::streamed_chunks::gpu_range(src as usize, len)? {
            Some((chunk, offset)) if matches!(decoded.content, Content::Window { .. }) => Source::Gpu { chunk, offset, len },
            Some(_) => return Err(GPU_CHUNK_LINEAR),
            // SAFETY: the source is readable for its tight size, and the
            // window for the console image size (at most its stated
            // `+0x18`), during the call.
            None => Source::Cpu(unsafe { std::slice::from_raw_parts(src as *const u8, len as usize) }),
        },
    };
    // SAFETY: by this function's contract.
    unsafe { publish(owner, rec, decoded.plan, source) }?;
    // The window was the texture's own: with the copy made and `+0x18` = 0
    // nothing names its bytes any more.
    // The construct states the record's own size (`+8 * (+0xC & 0xFFF)`).
    if let (Content::Window { src, .. }, Source::Cpu(_), Some(request)) = (decoded.content, source, &request) {
        crate::streamed_chunks::texture_copied(src as usize, request.window_len);
    }
    if latest {
        // SAFETY: the record `publish` just wrote `+0x20` into.
        let resource = unsafe { rec.add(off::RESOURCE).cast::<usize>().read_unaligned() };
        let key = owner.keys().get(resource).ok_or(UNKNOWN_KEY)?;
        super::latest::register_staging(owner, key, resource)?;
    }
    Ok(())
}

/// Books `plan`, lands `source` once (when there is one) and publishes `+0x18 = 0`
/// and `+0x20 = resource` into the record. Shared by the create seam and the
/// streamed slot texture (`dstorage::textures::slot`), which books the empty
/// full-chain texture its stream reads fill later.
///
/// # Safety
/// `rec` is writable engine memory through `+0x28`.
pub(crate) unsafe fn publish(
    owner: &DeviceOwner,
    rec: *mut u8,
    plan: TexturePlan,
    source: Source<'_>,
) -> Result<(), Refusal> {
    let book = owner.book();
    let (key, published) = book.create(Plan::Texture(plan))?;
    if plan.flags.render_target || plan.flags.depth_stencil || plan.flags.unordered_access {
        target_log::note(published.resource, crate::title_counts::asked);
    }
    // Everything after the book holds the entry rolls back on failure: the
    // entry retires (nothing used it yet) and the map keeps no pointer.
    let publish = || -> Result<ID3D12Resource, Refusal> {
        if let Source::Gpu { chunk, offset, len } = source {
            let uploader = owner.backend().uploader();
            let allocator = owner.backend().allocator();
            let produced = book.with_copied(chunk, key, |from, to| {
                let (HostResource::Buffer(from), HostResource::Texture(to)) = (from, to) else { return Err(HOST_NOT_TEXTURE) };
                let value = gpu_detile::upload_texture_from_buffer(uploader, allocator, to, &plan, from.resource(), offset, len)?;
                Ok(std::num::NonZeroU64::new(value))
            })?;
            produced?;
            count!(super::CREATE_UPLOADED, len);
        }
        if let Source::Cpu(bytes) = source {
            let slices = if plan.shape.dimension == enginehook_contract::plan::Dimension::Texture3D {
                1
            } else {
                u32::from(plan.shape.depth_or_array)
            };
            let count = u32::from(plan.shape.mips) * slices;
            book.upload(key, bytes, Dst::Texture { first: 0, count, top: 0 })?;
            count!(super::CREATE_UPLOADED, bytes.len());
        }
        let resource = texture_resource(book, key)?;
        // A placed RT/DS needs a Clear, Copy or discard before first use
        // (D3D12); the title has none at create, so its discard is recorded
        // now on the upload queue, which every engine submission on any
        // queue GPU-waits before it executes (`enginehook_d3d12::texture::discard`). The
        // release waits it on the copy clock; it is no content. A target
        // with content was initialised by its whole-texture copy above.
        if source == Source::None {
            let uploader = owner.backend().uploader();
            if let Some(value) = enginehook_d3d12::texture::discard::record(uploader, &resource, &plan)? {
                book.copy_access(key, value)?;
            }
        }
        owner.keys().insert(published.resource, key)?;
        Ok(resource)
    };
    let resource = match publish() {
        Ok(resource) => resource,
        Err(refusal) => {
            if owner.keys().get(published.resource) == Some(key) {
                owner.keys().remove(published.resource);
            }
            let _ = book.release(key, 0);
            return Err(refusal);
        }
    };
    // The engine owns one COM reference on +0x20; the book keeps its own.
    let engine_reference = resource.into_raw() as u64;
    debug_assert_eq!(engine_reference, published.resource as u64);
    // SAFETY: `rec` is writable through `+0x28` (contract). The owned bit
    // `+0x10 & 4` is left as the engine wrote it (clear: only the original
    // create sets it), so its release frees no engine backing.
    unsafe {
        rec.add(off::BACKING).cast::<u64>().write_unaligned(0);
        rec.add(off::RESOURCE).cast::<u64>().write_unaligned(engine_reference);
    }
    Ok(())
}

/// Handles the engine's final texture release (`[1]` owned backing, byte
/// `+0x14` kind). Books the retirement behind every engine queue's newest
/// value (the book reads them at release), or keeps a streamed texture for the
/// next ask of its content; the engine then drops its own COM reference by
/// running its own code.
///
/// # Safety
/// `release_rec` is readable for two `u64`s.
pub unsafe fn release(
    owner: &DeviceOwner,
    release_rec: *const u64,
) -> Result<Released, Refusal> {
    if release_rec.is_null() {
        return Err(RECORD_NULL);
    }
    // SAFETY: by this function's contract.
    let (resource, owned_backing) =
        unsafe { (release_rec.read_unaligned(), release_rec.add(1).read_unaligned()) };
    if resource == 0 {
        return Ok(Released::Nothing);
    }
    if owned_backing != 0 {
        return Err(RECORD_UNRELEASED_OWNED);
    }
    let key = owner.keys().remove(resource as usize).ok_or(UNKNOWN_KEY)?;
    super::readback::release_child(owner, key, resource as usize)?;
    super::latest::release_staging(resource as usize);
    crate::dstorage::textures::residency::retire(owner, key)?;
    reload::record(Event { what: resource, ..Event::new(Op::Released) });
    Ok(Released::Booked)
}
