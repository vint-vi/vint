//! The persistent CPU plane of a texture the CPU rewrites in place for its
//! whole life (`Purpose::Upload { persistent_map: true }`): the Bink video
//! planes.
//!
//! The decoder keeps one pointer for the whole movie and writes each decoded
//! frame through it, reading its previous frames back for motion
//! compensation. So the plane is CPU-cached memory the GPU can read: one
//! committed buffer on a custom heap (`WRITE_BACK`, `L0`), laid out in the
//! texture's D3D12 copyable footprint (row pitch a multiple of 256) and
//! mapped once. Write-combined UPLOAD memory would make the decoder's reads
//! uncached; a CPU copy into a staging buffer would cost the frame a memcpy.
//!
//! The texture itself stays GPU-only (DEFAULT). At the engine's frame-ready
//! decision ([`CpuPlane::commit`]) one `CopyTextureRegion` from the plane
//! into the texture is recorded in the uploader's batch, which every engine
//! queue submission executes and GPU-waits before its own lists
//! (`resource::upload`, module doc): the draw that samples the texture is
//! submitted after the copy. Nothing waits on the CPU.

use std::ffi::c_void;
use std::sync::Mutex;

use enginehook_contract::refusal::Refusal;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_CPU_PAGE_PROPERTY_WRITE_BACK, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_TYPE_CUSTOM, D3D12_MEMORY_POOL_L0, D3D12_RANGE, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COMMON, ID3D12Device, ID3D12Resource,
};

use super::cpu::{Footprint, Rows, footprints};
use super::{HostTexture, copy_location, record_texture_barriers, upload_barriers};
use crate::resource::buffer::buffer_desc;
use crate::resource::upload::Uploader;

/// The plane texture is not one subresource (one mip, one slice).
pub const PLANE_SUBRESOURCES: Refusal = Refusal::new("texture-plane-subresources");
/// The plane buffer could not be created or mapped.
pub const PLANE_MEMORY: Refusal = Refusal::new("texture-plane-memory");
/// A frame-ready copy while the previous copy out of the same plane had not
/// completed: the decoder wrote bytes a submitted copy still reads.
pub const PLANE_OVERRUN: Refusal = Refusal::new("texture-plane-copy-overrun");
/// A lock or copy of a subresource other than 0.
pub const PLANE_SUBRESOURCE: Refusal = Refusal::new("texture-plane-subresource");

/// The heap of the plane: CPU write-back (cached) memory in the system pool,
/// readable by the GPU as a copy source.
pub const fn plane_heap() -> D3D12_HEAP_PROPERTIES {
    D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_CUSTOM,
        CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_WRITE_BACK,
        MemoryPoolPreference: D3D12_MEMORY_POOL_L0,
        CreationNodeMask: 1,
        VisibleNodeMask: 1,
    }
}

/// The persistent CPU plane of one single-subresource texture.
pub struct CpuPlane {
    buffer: ID3D12Resource,
    ptr: *mut u8,
    footprint: Footprint,
    /// Bytes of the buffer.
    span: u64,
    /// The batch value of the last copy out of the plane (0: none).
    last_copy: Mutex<u64>,
}

// SAFETY: one D3D12 buffer and the one mapping D3D12 gave it; COM is
// free-threaded and the pointer is only handed out for the buffer's range.
unsafe impl Send for CpuPlane {}
unsafe impl Sync for CpuPlane {}

impl CpuPlane {
    pub(super) fn new(device: &ID3D12Device, desc: &D3D12_RESOURCE_DESC, count: u32) -> Result<Self, Refusal> {
        if count != 1 {
            return Err(PLANE_SUBRESOURCES);
        }
        let (prints, span) = footprints(device, desc, 1)?;
        let footprint = *prints.first().ok_or(PLANE_SUBRESOURCES)?;
        let buffer_desc = buffer_desc(span, D3D12_RESOURCE_FLAG_NONE);
        let _doing = enginehook_telemetry::doing::enter(enginehook_telemetry::doing::Doing::VideoPlanes);
        let mut buffer: Option<ID3D12Resource> = None;
        // SAFETY: initialised descriptors that outlive the call; `buffer` is
        // a valid out slot.
        enginehook_telemetry::zeroed!(COMMITTED_PLANES, span, unsafe {
            device.CreateCommittedResource(
                &plane_heap(),
                D3D12_HEAP_FLAG_NONE,
                &buffer_desc,
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &mut buffer,
            )
        })
        .map_err(|error| {
            tracing::error!(
                target: "enginehook::texture",
                hresult = format_args!("{:#010x}", error.code().0),
                "[texture] the driver refused a plane buffer"
            );
            PLANE_MEMORY
        })?;
        let buffer = buffer.ok_or(PLANE_MEMORY)?;
        let mut ptr: *mut c_void = std::ptr::null_mut();
        // The CPU reads the plane too (the decoder's reference frames).
        let range = D3D12_RANGE { Begin: 0, End: span as usize };
        // SAFETY: subresource 0 of a buffer on a CPU-visible heap.
        unsafe { buffer.Map(0, Some(&range), Some(&mut ptr)) }.map_err(|_| PLANE_MEMORY)?;
        if ptr.is_null() {
            return Err(PLANE_MEMORY);
        }
        #[cfg(feature = "diagnostics")]
        crate::measure::va_check::name_created(&buffer, "texture-plane");
        #[cfg(feature = "diagnostics")]
        crate::measure::debug_name::set(&buffer, format_args!("texture plane bytes={span}"));
        crate::machine::memory::shared_ledger::object(crate::machine::memory::shared_ledger::Item::Planes, &buffer, span);
        Ok(Self { buffer, ptr: ptr.cast(), footprint, span, last_copy: Mutex::new(0) })
    }

    /// The persistent mapping.
    pub fn mapped(&self) -> usize {
        self.ptr as usize
    }

    /// Bytes behind [`Self::mapped`].
    pub fn mapped_len(&self) -> u64 {
        self.span
    }

    pub fn footprint(&self) -> &Footprint {
        &self.footprint
    }

    /// The batch value of the last copy out of the plane (0: none yet).
    pub fn last_copy(&self) -> u64 {
        *self.last_copy.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The rows the engine's lock hands the writer: always the same pointer.
    pub fn lock(&self, sub: u32) -> Result<Rows, Refusal> {
        if sub != 0 {
            return Err(PLANE_SUBRESOURCE);
        }
        let f = self.footprint;
        Ok(Rows {
            ptr: self.ptr as usize + f.offset as usize,
            offset: f.offset,
            row_pitch: f.row_pitch,
            slice_pitch: f.slice_pitch(),
            size: f.size(),
        })
    }

    /// The engine said the plane holds a finished frame: records one copy of
    /// it into `host` in the uploader's open batch and answers the batch
    /// value that proves it. The previous copy out of the plane must have
    /// completed (else [`PLANE_OVERRUN`]). Never waits.
    pub fn commit(&self, uploader: &Uploader, host: &HostTexture) -> Result<u64, Refusal> {
        let mut last = self.last_copy.lock().unwrap_or_else(|p| p.into_inner());
        if *last > uploader.executed(*last) {
            return Err(PLANE_OVERRUN);
        }
        let destination = host.resource();
        let placed = self.footprint.raw();
        let source = &self.buffer;
        let record = |list: &crate::resource::upload::UploadList<'_>| {
            let start = host.upload_start()?;
            let (to_copy, to_read) = upload_barriers(destination, true, 0, 1, start, host.layout());
            // A copy-queue record takes no texture barrier (COMMON rest).
            let copy_queue = super::copy_queue_record(list);
            if !copy_queue {
                super::check_upload_barriers(list, &to_read)?;
                record_texture_barriers(list, &to_copy)?;
            }
            let to = copy_location(destination, None, 0);
            let from = copy_location(source, Some(placed), 0);
            // SAFETY: both resources outlive the recording (the book holds
            // the texture, and the plane with it, until the batch fence is
            // booked); the footprint was produced for this destination.
            unsafe { list.raw().CopyTextureRegion(&to, 0, 0, 0, &from, None) };
            if !copy_queue {
                record_texture_barriers(list, &to_read)?;
            }
            host.set_content();
            Ok(None)
        };
        // A later frame overwrites content engine lists may still sample:
        // an overwrite, decided
        // in the texture's upload order section.
        let lease = uploader.lease_for(host.resource(), host.region(0, 1), crate::resource::upload::Class::Visible).on(super::upload_route(host));
        let value = uploader.record_live(lease, || host.has_content(), record)?;
        *last = value;
        Ok(value)
    }
}

impl Drop for CpuPlane {
    fn drop(&mut self) {
        #[cfg(feature = "diagnostics")]
        crate::measure::va_check::name_destroyed(&self.buffer);
        // SAFETY: the one mapping `new` took.
        unsafe { self.buffer.Unmap(0, None) };
    }
}
