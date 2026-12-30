//! The blocks of the structure pools ([`HeapCategory::Accel`]): a heap with
//! one buffer over all of it, in the acceleration-structure state for life.
//! D3D12 names a structure by address and asks for that state of the whole
//! buffer and a multiple of 256 bytes, so any range of it may hold one.

#[cfg(feature = "diagnostics")]
use std::sync::Arc;

use enginehook_contract::refusal::Refusal;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE, ID3D12Heap,
    ID3D12Resource,
};

use super::heaps::{Allocation, Allocator, Backing, HeapCategory, PLACEMENT_ALIGN, Placement, STRUCTURE_ALIGN};
use super::{ALLOC_PLACED_CREATE, ALLOC_STRUCTURE_RANGE};
use crate::heap::HeapKind;

/// A heap, and for the structure pools the one buffer over all of it. The
/// buffer goes before the heap: fields drop in order.
#[derive(Clone)]
pub(super) struct Block {
    pub(super) whole: Option<Whole>,
    pub(super) heap: ID3D12Heap,
}

/// The buffer over a structure block, in the structure state for life.
#[derive(Clone)]
pub(super) struct Whole {
    resource: ID3D12Resource,
    gpu_va: u64,
    /// The address report's name of the block.
    #[cfg(feature = "diagnostics")]
    _named: Arc<crate::measure::va_check::NamedRange>,
}

/// The memory of one structure: a range of a block, and the block's buffer.
pub struct StructureRange {
    whole: Whole,
    range: Allocation,
}

impl StructureRange {
    /// The buffer the range lies in, shared with the block's other ranges.
    pub fn resource(&self) -> &ID3D12Resource {
        &self.whole.resource
    }

    /// The range's own address, a multiple of 256.
    pub fn gpu_va(&self) -> u64 {
        self.whole.gpu_va + self.range.offset()
    }

    pub fn allocation(&self) -> &Allocation {
        &self.range
    }
}

impl Allocator {
    /// Makes and accounts one block: its heap, and for structure memory the
    /// buffer over all of it.
    pub(super) fn create_block(
        &self,
        class: HeapKind,
        category: HeapCategory,
        bytes: u64,
        backing: Backing,
    ) -> Result<Block, Refusal> {
        let heap = self.create_heap(class, category, bytes, backing)?;
        if category != HeapCategory::Accel {
            return Ok(Block { whole: None, heap });
        }
        match self.create_whole(&heap, bytes) {
            Ok(whole) => Ok(Block { whole: Some(whole), heap }),
            Err(why) => {
                self.account_destroy(class, category, bytes);
                Err(why)
            }
        }
    }

    /// The buffer over the whole structure heap `heap`. A structure needs the
    /// structure state and a 256-byte aligned address, nothing of its own
    /// resource, so every range of the buffer may hold one.
    fn create_whole(&self, heap: &ID3D12Heap, bytes: u64) -> Result<Whole, Refusal> {
        let desc = crate::resource::buffer::buffer_desc(bytes, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
        let state = D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE;
        let mut resource: Option<ID3D12Resource> = None;
        // SAFETY: the heap holds buffers and is `bytes` long, a multiple of
        // 64 KiB; `desc` and the out slot outlive the call.
        let made = unsafe {
            self.device().CreatePlacedResource(heap, 0, &desc, state, None, &mut resource as *mut Option<ID3D12Resource>)
        };
        // SAFETY: the address of a live buffer.
        let gpu_va = resource.as_ref().map_or(0, |resource| unsafe { resource.GetGPUVirtualAddress() });
        match (made, resource) {
            (Ok(()), Some(resource)) if gpu_va != 0 => {
                #[cfg(feature = "shader-capture")]
                crate::measure::capture::note_resource(&resource, Some((heap, 0)), Default::default(), 0);
                #[cfg(feature = "diagnostics")]
                crate::measure::debug_name::set(&resource, format_args!("structure block {bytes:#x}"));
                Ok(Whole {
                    #[cfg(feature = "diagnostics")]
                    _named: Arc::new(crate::measure::va_check::named(&resource, "structure-block")),
                    resource,
                    gpu_va,
                })
            }
            (made, _) => {
                let hr = made.err().map_or(0, |e| e.code().0);
                self.refused(ALLOC_PLACED_CREATE, hr, HeapKind::Default, &desc, Placement::State(state), (0, PLACEMENT_ALIGN, bytes));
                Err(ALLOC_PLACED_CREATE)
            }
        }
    }

    /// Reserves the memory of one acceleration structure of `bytes`: a range
    /// of a structure block, at a multiple of 256 bytes, with its GPU address.
    /// Its content is undefined until a build or a copy writes it.
    pub fn create_structure(&self, bytes: u64) -> Result<StructureRange, Refusal> {
        let (range, whole) = enginehook_telemetry::timed!(
            super::RANGE_TIME,
            self.allocate_in_block(HeapKind::Default, HeapCategory::Accel, bytes, STRUCTURE_ALIGN)
        )?;
        match whole {
            Some(whole) => Ok(StructureRange { whole, range }),
            None => {
                let _ = self.free(range);
                Err(ALLOC_STRUCTURE_RANGE)
            }
        }
    }

    /// Returns a structure's range, under the promise of [`Allocator::free`]:
    /// the GPU is done with it. Here that also means that no top-level
    /// structure that can still be traced names it.
    pub fn free_structure(&self, structure: StructureRange) -> Result<(), Refusal> {
        let StructureRange { whole, range } = structure;
        drop(whole);
        self.free(range)
    }
}
