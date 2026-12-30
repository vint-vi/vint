use super::Acceleration;
use crate::error::{Error, Result, Step, hr};
use crate::machine::memory::memory_detail::{Origin, made};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_BARRIER,
    D3D12_RESOURCE_BARRIER_0, D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
    D3D12_RESOURCE_BARRIER_FLAG_NONE, D3D12_RESOURCE_BARRIER_TYPE_TRANSITION, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_FLAGS, D3D12_RESOURCE_STATES,
    D3D12_MEMORY_POOL_UNKNOWN, D3D12_RESOURCE_TRANSITION_BARRIER, D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
    ID3D12Device, ID3D12Pageable, ID3D12Resource,
};
use windows::core::Interface;
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use std::sync::Arc;
use crate::resource::alloc::{Allocation, Allocator, StructureRange};

/// The range of a structure block a structure lives in
/// ([`Acceleration::create_destination`]); the drop returns it
/// ([`Allocator::free_structure`]). Held after the structure's reference to the block's
/// buffer, so that goes first. The book drops it only after the GPU is done.
pub(crate) struct StructureMemory {
    range: Option<StructureRange>,
    allocator: Arc<Allocator>,
}

impl StructureMemory {
    pub(super) fn new(range: StructureRange, allocator: &Arc<Allocator>) -> Self {
        Self { range: Some(range), allocator: Arc::clone(allocator) }
    }

    fn allocation(&self) -> Option<&Allocation> {
        self.range.as_ref().map(StructureRange::allocation)
    }
}

impl Drop for StructureMemory {
    fn drop(&mut self) {
        let Some(range) = self.range.take() else { return };
        if let Err(refusal) = self.allocator.free_structure(range) {
            // The range came from this allocator and is freed once: a
            // refusal here is a bookkeeping defect, never a GPU hazard.
            tracing::error!(why = refusal.name(), "acceleration structure: range not returned");
        }
    }
}

/// Creates one committed buffer resource with the exact `bytes` width.
pub(super) fn create_buffer(
    device: &ID3D12Device,
    heap: D3D12_HEAP_TYPE,
    state: D3D12_RESOURCE_STATES,
    flags: D3D12_RESOURCE_FLAGS,
    bytes: u64,
) -> Result<ID3D12Resource> {
    let _doing = enginehook_telemetry::doing::otherwise(enginehook_telemetry::doing::Doing::Buffer);
    let mut resource: Option<ID3D12Resource> = None;
    hr(Step::AccelerationStructure, enginehook_telemetry::zeroed!(COMMITTED_ACCELERATION, bytes, unsafe {
        device.CreateCommittedResource(
            &D3D12_HEAP_PROPERTIES {
                Type: heap,
                ..Default::default()
            },
            D3D12_HEAP_FLAG_NONE,
            &D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: bytes,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                Flags: flags,
                ..Default::default()
            },
            state,
            None,
            &mut resource,
        )
    }))?;
    let resource = resource.ok_or(Error::Hr {
        step: Step::AccelerationStructure,
        code: windows::core::HRESULT(0),
    })?;
    #[cfg(feature = "diagnostics")]
    crate::measure::debug_name::set(&resource, format_args!("acceleration heap={} bytes={bytes}", heap.0));
    if heap == D3D12_HEAP_TYPE_UPLOAD {
        crate::machine::memory::shared_ledger::object(crate::machine::memory::shared_ledger::Item::OtherUpload, &resource, bytes);
    }
    made(if heap == D3D12_HEAP_TYPE_UPLOAD { Origin::AccelUpload } else { Origin::AccelDefault }, bytes);
    // Acceleration structures and their scratch are GPU-written card memory:
    // they stay resident before streamed content (`residency::written_priority`).
    if let Some(priority) = crate::residency::written_priority(flags, heap, D3D12_MEMORY_POOL_UNKNOWN) {
        let pageable: ID3D12Pageable = resource
            .cast()
            .map_err(|e| Error::Hr { step: Step::ResidencyPriority, code: e.code() })?;
        crate::residency::set_priority(device, &pageable, priority)?;
    }
    Ok(resource)
}

/// Writes `bytes` into a committed upload-heap buffer and unmaps it.
pub(super) fn upload_bytes(resource: &ID3D12Resource, bytes: &[u8]) -> Result<()> {
    let mut mapped: *mut core::ffi::c_void = std::ptr::null_mut();
    hr(Step::AccelerationStructure, unsafe {
        resource.Map(0, None, Some(&mut mapped))
    })?;
    if mapped.is_null() {
        return Err(Error::Hr {
            step: Step::AccelerationStructure,
            code: windows::core::HRESULT(0),
        });
    }
    // SAFETY: `Map` returned a writable pointer for this upload buffer whose
    // committed width is `bytes.len()`, and the copy stays inside it. The
    // buffer is unmapped once, before the build is ever recorded.
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), mapped.cast::<u8>(), bytes.len());
        resource.Unmap(0, None);
    }
    Ok(())
}

/// A transition of every subresource of `resource` from `before` to `after`.
///
/// The barrier borrows the resource for the duration of the returned value;
/// every call site records it inside the same statement.
pub(super) fn transition(
    resource: &'_ ID3D12Resource,
    before: D3D12_RESOURCE_STATES,
    after: D3D12_RESOURCE_STATES,
) -> D3D12_RESOURCE_BARRIER {
    // SAFETY: `pResource` is `ManuallyDrop<Option<ID3D12Resource>>`, which has
    // the layout of the interface pointer. Copying the pointer bits without
    // `clone()` takes no COM reference, so neither the barrier struct nor the
    // union field needs to (or will) release one. The reference is sound
    // because the caller owns `resource` for the whole synchronous
    // `ResourceBarrier` call, which copies the barrier before returning.
    let held: std::mem::ManuallyDrop<Option<ID3D12Resource>> =
        unsafe { std::mem::transmute_copy::<ID3D12Resource, _>(resource) };
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: held,
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    }
}

impl Acceleration {
    /// The allocator's range a structure lives in; `None` for a
    /// committed one. Read by the measuring build's breakdown only.
    pub fn allocation(&self) -> Option<&Allocation> {
        self._memory.as_ref().and_then(StructureMemory::allocation)
    }

    /// The committed bytes this structure holds: the result and scratch
    /// buffers (card memory), and the staging buffer (system memory). Read
    /// by the measuring build's breakdown only.
    pub fn committed_bytes(&self) -> (u64, u64) {
        // SAFETY: `GetDesc` on a live resource this value owns.
        let width = |r: &ID3D12Resource| unsafe { r.GetDesc() }.Width;
        let scratch = self.scratch.as_ref().map_or(0, width);
        let upload = self.upload.as_ref().map_or(0, width);
        (self.size + scratch, upload)
    }
}
