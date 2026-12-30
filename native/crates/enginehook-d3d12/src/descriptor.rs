//! Descriptor heaps: where views live.
//!
//! A [`DescriptorPlan`] says which heap type a plan needs, how many
//! descriptors it holds and whether shaders see it. The backend creates the
//! heap before any view is written into it, so a view is never written into a
//! heap that failed to exist.
//!
//! # Contract
//!
//! - **Result**: the caller receives one host descriptor heap and its CPU (and,
//!   for a shader-visible heap, GPU) start handle; [`DescriptorHeap::create`]
//!   succeeding is observed by the heap existing, and [`DescriptorHeap::cpu`],
//!   [`DescriptorHeap::gpu`] and [`DescriptorHeap::copy_from`] answer the
//!   handle or named refusal for each request.
//! - **Decision**: the host call that knows the heap shape is
//!   `ID3D12Device::CreateDescriptorHeap`, called from the plan's heap type,
//!   count and visibility flags; the increment is read from the device's
//!   [`DeviceInfo`], never re-queried per heap.
//! - **Object**: a descriptor heap of one D3D12 heap type, `plan.count`
//!   descriptors, shader-visible when the plan says so; the destination is the
//!   single heap this value owns.
//! - **Allocation**: one `ID3D12DescriptorHeap` owned by [`DescriptorHeap`].
//!   There is no allocator, no growth, no second heap and no fallback heap
//!   type; placement policy belongs to the caller that owns the plan.
//! - **Completion**: the heap exists when [`DescriptorHeap::create`] returns;
//!   no asynchronous work is involved.
//! - **Retirement**: dropped with the [`DescriptorHeap`]; there is no reuse,
//!   no window close and no page retire.
//! - **Failure**: every refusal is [`Error::Unsupported`] at
//!   [`Step::DescriptorHeap`] with a lowercase-hyphen name:
//!   `descriptor-heap-type` for a heap type D3D12 does not define,
//!   `descriptor-heap-empty` for a zero-descriptor heap before the host call,
//!   `descriptor-heap-visibility` for a shader-visible RTV or DSV heap before
//!   the host call, `descriptor-index-out-of-range` for an index or copy range past the
//!   heap, `descriptor-heap-not-shader-visible` for a GPU handle request on a
//!   non-shader-visible heap, `descriptor-handle-overflow` for an offset that
//!   would wrap, `descriptor-copy-empty` for a zero-descriptor copy, and
//!   `descriptor-stride-missing` for a bind-handle offset whose increment is
//!   not a device fact. No stand-in heap or handle is ever returned.
//!
//! # Visibility
//!
//! D3D12 defines exactly one visibility flag for a descriptor heap,
//! `D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE`. A plan says whether it has it
//! ([`DescriptorPlan::shader_visible`]) and nothing else; there is no second
//! flag for a private heap, so the plan carries no field for one.
//!
//! A CPU descriptor heap (one without the flag) has no GPU handle at all, so
//! [`DescriptorHeap::gpu`] refuses it by name instead of fabricating one. A
//! plan whose heap type is not one of the four D3D12 defines is refused by
//! name in [`DeviceInfo::descriptor_increment`] and [`slot_of`], never indexed
//! into a fixed table.
//!
//! # Identity heap and the console handle model
//!
//! [`identity`] is the one native shader-visible CBV/SRV/UAV heap whose index
//! space is the engine's placed range, with its CPU-only staging heap indexed
//! the same way; [`heaps`] records the plain console heaps device slot `0x70`
//! created; [`resolve`] classifies an engine CPU descriptor address against
//! both; [`fill`] copies one engine table fill with one batched
//! `CopyDescriptors`; [`arena`] records the native GPU range node views may
//! point into; [`console_heap`] is the console heap object slot `0x70`
//! answers; [`targets`] is the RTV/DSV handle identity (engine RAM at the
//! CPU start, native heap at the same index); [`view`] creates the native
//! SRV/UAV/RTV/DSV at slots `0x90`..`0xa8`.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAGS,
    D3D12_DESCRIPTOR_HEAP_FLAG_NONE, D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
    D3D12_DESCRIPTOR_HEAP_TYPE, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
    D3D12_DESCRIPTOR_HEAP_TYPE_DSV, D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
    D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER, D3D12_GPU_DESCRIPTOR_HANDLE, ID3D12DescriptorHeap,
    ID3D12Device,
};

use crate::device::DeviceInfo;
use crate::error::{hr, Error, Result, Step};

pub mod arena;
pub mod arena_census;
pub mod arena_heap;
pub mod compat;
pub mod console_heap;
pub mod fill;
pub mod heaps;
pub mod identity;
pub mod immediate;
mod live;
pub mod node_uav;
pub mod node_view;
pub mod resolve;
pub mod sampler;
#[cfg(feature = "telemetry")]
pub mod seen_buffers;
pub mod shape;
#[cfg(any(test, feature = "telemetry"))]
pub mod shared_census;
pub mod targets;
#[cfg(test)]
mod tests_views;
#[cfg(test)]
mod tests_compat;
#[cfg(test)]
mod tests_view_census;
pub mod view;
pub mod view_word;
pub mod write;
#[cfg(test)]
mod tests_identity;
#[cfg(test)]
mod tests_arena;
#[cfg(test)]
mod tests_arena_heap;
#[cfg(test)]
mod tests_node_uav;
#[cfg(test)]
mod tests_sampler;
#[cfg(test)]
mod tests_bench;
#[cfg(test)]
pub(crate) mod tests_bench_stub;
#[cfg(test)]
mod tests_bench_hot;

/// The engine's descriptor record width: the hard-coded 32 of the table fills
/// (`and ecx,7FE0h`), the node builders and the shader translator's
/// `heap_slot`. The native CBV/SRV/UAV increment must equal it
/// (`descriptor-increment`), so an engine index is a native index.
pub const ENGINE_DESCRIPTOR_BYTES: u32 = 32;

/// The device's descriptor-increment slot for `heap_type`.
///
/// Only the four types D3D12 defines have a slot; any other value is
/// [`Error::Unsupported`] named `descriptor-heap-type`, so no slot is ever
/// guessed from a raw numeric value.
pub(crate) fn slot_of(heap_type: D3D12_DESCRIPTOR_HEAP_TYPE) -> Result<usize> {
    if heap_type == D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV {
        Ok(0)
    } else if heap_type == D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER {
        Ok(1)
    } else if heap_type == D3D12_DESCRIPTOR_HEAP_TYPE_RTV {
        Ok(2)
    } else if heap_type == D3D12_DESCRIPTOR_HEAP_TYPE_DSV {
        Ok(3)
    } else {
        Err(Error::Unsupported {
            step: Step::DescriptorHeap,
            shape: "descriptor-heap-type",
        })
    }
}

/// One descriptor heap's plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DescriptorPlan {
    /// The heap type: CBV/SRV/UAV, sampler, RTV or DSV.
    pub heap_type: D3D12_DESCRIPTOR_HEAP_TYPE,
    /// How many descriptors it holds.
    pub count: u32,
    /// Whether shaders see it.
    pub shader_visible: bool,
}

impl DescriptorPlan {
    /// The plan's D3D12 heap flags: shader-visible or none.
    pub const fn flags(&self) -> D3D12_DESCRIPTOR_HEAP_FLAGS {
        if self.shader_visible {
            D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE
        } else {
            D3D12_DESCRIPTOR_HEAP_FLAG_NONE
        }
    }

    /// The heap type's slot in the device's descriptor-increment table, or the
    /// named refusal when the type has none.
    pub fn slot(&self) -> Result<usize> {
        slot_of(self.heap_type)
    }

    /// Refuses this plan by name: the descriptor operation that would execute
    /// it is not implemented in this increment.
    pub fn refuse(&self, operation: &'static str) -> Error {
        Error::Unsupported {
            step: Step::DescriptorHeap,
            shape: operation,
        }
    }
}

/// A named refusal at the descriptor-heap step.
fn refusal(shape: &'static str) -> Error {
    Error::Unsupported {
        step: Step::DescriptorHeap,
        shape,
    }
}

/// One host descriptor heap, created from a [`DescriptorPlan`].
///
/// The heap and the CPU start handle are always present; the GPU start handle
/// exists only for a shader-visible heap. Handles are computed from the
/// device's descriptor increment carried in [`DeviceInfo`], never by asking
/// the device again.
pub struct DescriptorHeap {
    heap: ID3D12DescriptorHeap,
    heap_type: D3D12_DESCRIPTOR_HEAP_TYPE,
    count: u32,
    increment: u32,
    cpu_start: D3D12_CPU_DESCRIPTOR_HANDLE,
    gpu_start: Option<D3D12_GPU_DESCRIPTOR_HANDLE>,
}

impl DescriptorHeap {
    /// Creates the heap described by `plan` on `device`.
    ///
    /// A plan with zero descriptors is refused as `descriptor-heap-empty`
    /// before the host call, and shader visibility on an RTV or DSV heap is
    /// refused as `descriptor-heap-visibility` before the host call; a heap
    /// type D3D12 does not define is refused as `descriptor-heap-type` by
    /// [`DeviceInfo::descriptor_increment`]. The descriptor increment is taken
    /// from `info`, never re-queried from `device`.
    pub fn create(device: &ID3D12Device, info: &DeviceInfo, plan: DescriptorPlan) -> Result<Self> {
        check_plan(&plan)?;
        let increment = info.descriptor_increment(plan.heap_type)?;
        let desc = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: plan.heap_type,
            NumDescriptors: plan.count,
            Flags: plan.flags(),
            NodeMask: 0,
        };
        // SAFETY: `device` is a live D3D12 device and `desc` is a complete,
        // stack-owned description; the call creates one heap of that shape.
        let heap: ID3D12DescriptorHeap = hr(Step::DescriptorHeap, unsafe {
            device.CreateDescriptorHeap::<ID3D12DescriptorHeap>(&desc)
        })?;
        crate::machine::memory::shared_ledger::descriptors(device, &heap, plan.heap_type, plan.count, plan.shader_visible);
        // SAFETY: `heap` is a live descriptor heap; its start handle is valid
        // for the life of the heap.
        let cpu_start = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
        // A GPU handle exists only for a shader-visible heap; asking a CPU
        // heap for one would report a handle that addresses nothing.
        let gpu_start = if plan.shader_visible {
            // SAFETY: `heap` was created with the shader-visible flag, so its
            // GPU start handle is defined.
            Some(unsafe { heap.GetGPUDescriptorHandleForHeapStart() })
        } else {
            None
        };
        Ok(DescriptorHeap {
            heap,
            heap_type: plan.heap_type,
            count: plan.count,
            increment,
            cpu_start,
            gpu_start,
        })
    }

    /// The host descriptor heap handle, for a host API that takes one.
    pub fn heap(&self) -> &ID3D12DescriptorHeap {
        &self.heap
    }

    /// The heap's D3D12 heap type.
    pub fn heap_type(&self) -> D3D12_DESCRIPTOR_HEAP_TYPE {
        self.heap_type
    }

    /// How many descriptors the heap holds.
    pub fn count(&self) -> u32 {
        self.count
    }

    /// Whether shaders see this heap.
    pub fn shader_visible(&self) -> bool {
        self.gpu_start.is_some()
    }

    /// The device's descriptor increment in bytes for this heap's type, as
    /// read from [`DeviceInfo`] at creation.
    pub fn increment(&self) -> u32 {
        self.increment
    }

    /// Whether the heap holds no descriptors. A heap created here refuses a
    /// zero count, so a live [`DescriptorHeap`] is never empty.
    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// The CPU descriptor handle for descriptor `index`.
    ///
    /// An index at or past `count` is refused as `descriptor-index-out-of-range`;
    /// an offset that would wrap is refused as `descriptor-handle-overflow`.
    pub fn cpu(&self, index: u32) -> Result<D3D12_CPU_DESCRIPTOR_HANDLE> {
        check_index(index, self.count)?;
        cpu_handle_at(self.cpu_start, self.increment, index)
    }

    /// The GPU descriptor handle for descriptor `index`.
    ///
    /// A heap without the shader-visible flag is refused as
    /// `descriptor-heap-not-shader-visible`; an index at or past `count` is
    /// `descriptor-index-out-of-range`; an offset that would wrap is
    /// `descriptor-handle-overflow`.
    pub fn gpu(&self, index: u32) -> Result<D3D12_GPU_DESCRIPTOR_HANDLE> {
        let gpu_start = self
            .gpu_start
            .ok_or_else(|| refusal("descriptor-heap-not-shader-visible"))?;
        check_index(index, self.count)?;
        gpu_handle_at(gpu_start, self.increment, index)
    }

    /// Copies `count` descriptors from `source` into this heap starting at
    /// descriptor `first`, using `ID3D12Device::CopyDescriptorsSimple`.
    ///
    /// A zero count is refused as `descriptor-copy-empty`; a destination range
    /// that does not fit inside `count` descriptors is refused as
    /// `descriptor-index-out-of-range`.
    ///
    /// The caller guarantees that the GPU is not reading a shader-visible
    /// destination while the copy executes; the engine's frame retirement owns
    /// that proof.
    /// No host call reports it, so this layer cannot check it.
    pub fn copy_from(
        &self,
        device: &ID3D12Device,
        source: D3D12_CPU_DESCRIPTOR_HANDLE,
        first: u32,
        count: u32,
    ) -> Result<()> {
        check_copy_range(first, count, self.count)?;
        let destination = self.cpu(first)?;
        // SAFETY: `first..first + count` is inside this heap's descriptor
        // range and `destination` is the handle for `first`; `source` names
        // `count` descriptors of `self.heap_type` per the caller's contract.
        // For a shader-visible destination the caller's fence proves the GPU
        // is not reading it.
        unsafe {
            device.CopyDescriptorsSimple(count, destination, source, self.heap_type);
        }
        #[cfg(feature = "shader-capture")]
        crate::measure::capture::note_copy(device, count, destination.ptr, source.ptr, self.heap_type);
        Ok(())
    }
}

/// Refuses a plan D3D12 cannot create before any host call: an empty heap, or
/// shader visibility on an RTV or DSV heap, which D3D12 allows only on
/// CBV/SRV/UAV and sampler heaps.
fn check_plan(plan: &DescriptorPlan) -> Result<()> {
    if plan.count == 0 {
        return Err(refusal("descriptor-heap-empty"));
    }
    if plan.shader_visible
        && (plan.heap_type == D3D12_DESCRIPTOR_HEAP_TYPE_RTV
            || plan.heap_type == D3D12_DESCRIPTOR_HEAP_TYPE_DSV)
    {
        return Err(refusal("descriptor-heap-visibility"));
    }
    Ok(())
}

/// Refuses `index` when it is at or past the heap's descriptor count.
fn check_index(index: u32, count: u32) -> Result<()> {
    if index >= count {
        return Err(refusal("descriptor-index-out-of-range"));
    }
    Ok(())
}

/// Refuses a copy destination range that is empty, overflows `u32` or does
/// not fit inside `len` descriptors.
fn check_copy_range(first: u32, count: u32, len: u32) -> Result<()> {
    if count == 0 {
        return Err(refusal("descriptor-copy-empty"));
    }
    let end = first
        .checked_add(count)
        .ok_or_else(|| refusal("descriptor-index-out-of-range"))?;
    if end > len {
        return Err(refusal("descriptor-index-out-of-range"));
    }
    Ok(())
}

/// The CPU handle for descriptor `index`, with checked offset arithmetic.
fn cpu_handle_at(
    start: D3D12_CPU_DESCRIPTOR_HANDLE,
    increment: u32,
    index: u32,
) -> Result<D3D12_CPU_DESCRIPTOR_HANDLE> {
    let offset = (increment as usize)
        .checked_mul(index as usize)
        .ok_or_else(|| refusal("descriptor-handle-overflow"))?;
    let ptr = start
        .ptr
        .checked_add(offset)
        .ok_or_else(|| refusal("descriptor-handle-overflow"))?;
    Ok(D3D12_CPU_DESCRIPTOR_HANDLE { ptr })
}

/// The GPU handle for descriptor `index`, with checked offset arithmetic.
fn gpu_handle_at(
    start: D3D12_GPU_DESCRIPTOR_HANDLE,
    increment: u32,
    index: u32,
) -> Result<D3D12_GPU_DESCRIPTOR_HANDLE> {
    let offset = u64::from(increment)
        .checked_mul(u64::from(index))
        .ok_or_else(|| refusal("descriptor-handle-overflow"))?;
    let ptr = start
        .ptr
        .checked_add(offset)
        .ok_or_else(|| refusal("descriptor-handle-overflow"))?;
    Ok(D3D12_GPU_DESCRIPTOR_HANDLE { ptr })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shape(error: Error) -> &'static str {
        match error {
            Error::Unsupported { step, shape } => {
                assert_eq!(step, Step::DescriptorHeap);
                shape
            }
            other => panic!("expected Unsupported, got {other:?}"),
        }
    }

    #[test]
    fn plan_flags_are_visibility_only() {
        let visible = DescriptorPlan {
            heap_type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            count: 4,
            shader_visible: true,
        };
        let private = DescriptorPlan {
            shader_visible: false,
            ..visible
        };
        assert_eq!(visible.flags(), D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE);
        assert_eq!(private.flags(), D3D12_DESCRIPTOR_HEAP_FLAG_NONE);
    }

    #[test]
    fn slots_match_the_four_defined_types() {
        assert_eq!(slot_of(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV).unwrap(), 0);
        assert_eq!(slot_of(D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER).unwrap(), 1);
        assert_eq!(slot_of(D3D12_DESCRIPTOR_HEAP_TYPE_RTV).unwrap(), 2);
        assert_eq!(slot_of(D3D12_DESCRIPTOR_HEAP_TYPE_DSV).unwrap(), 3);
        let unknown = D3D12_DESCRIPTOR_HEAP_TYPE(9);
        assert_eq!(shape(slot_of(unknown).unwrap_err()), "descriptor-heap-type");
    }

    #[test]
    fn shader_visible_rtv_and_dsv_are_refused_by_name() {
        for heap_type in [D3D12_DESCRIPTOR_HEAP_TYPE_RTV, D3D12_DESCRIPTOR_HEAP_TYPE_DSV] {
            let plan = DescriptorPlan {
                heap_type,
                count: 4,
                shader_visible: true,
            };
            assert_eq!(shape(check_plan(&plan).unwrap_err()), "descriptor-heap-visibility");
            let private = DescriptorPlan {
                shader_visible: false,
                ..plan
            };
            assert!(check_plan(&private).is_ok());
        }
        let empty = DescriptorPlan {
            heap_type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            count: 0,
            shader_visible: true,
        };
        assert_eq!(shape(check_plan(&empty).unwrap_err()), "descriptor-heap-empty");
        let visible = DescriptorPlan {
            count: 4,
            ..empty
        };
        assert!(check_plan(&visible).is_ok());
    }

    #[test]
    fn cpu_handle_advances_by_increment() {
        let start = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: 0x1000 };
        let at = cpu_handle_at(start, 32, 3).unwrap();
        assert_eq!(at.ptr, 0x1000 + 3 * 32);
        let zero = cpu_handle_at(start, 32, 0).unwrap();
        assert_eq!(zero.ptr, 0x1000);
    }

    #[test]
    fn gpu_handle_advances_by_increment() {
        let start = D3D12_GPU_DESCRIPTOR_HANDLE { ptr: 0x2000 };
        let at = gpu_handle_at(start, 64, 5).unwrap();
        assert_eq!(at.ptr, 0x2000 + 5 * 64);
        let zero = gpu_handle_at(start, 64, 0).unwrap();
        assert_eq!(zero.ptr, 0x2000);
    }

    #[test]
    fn cpu_handle_overflow_is_named() {
        let start = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: usize::MAX - 8 };
        let error = cpu_handle_at(start, 16, 1).unwrap_err();
        assert_eq!(shape(error), "descriptor-handle-overflow");
    }

    #[test]
    fn gpu_handle_overflow_is_named() {
        let start = D3D12_GPU_DESCRIPTOR_HANDLE { ptr: u64::MAX - 8 };
        let error = gpu_handle_at(start, 16, 1).unwrap_err();
        assert_eq!(shape(error), "descriptor-handle-overflow");
    }

    #[test]
    fn index_bounds_are_checked() {
        assert!(check_index(0, 4).is_ok());
        assert!(check_index(3, 4).is_ok());
        let error = check_index(4, 4).unwrap_err();
        assert_eq!(shape(error), "descriptor-index-out-of-range");
        let error = check_index(u32::MAX, 4).unwrap_err();
        assert_eq!(shape(error), "descriptor-index-out-of-range");
    }

    #[test]
    fn copy_range_bounds_and_overflow_are_checked() {
        assert!(check_copy_range(1, 2, 4).is_ok());
        let error = check_copy_range(0, 0, 4).unwrap_err();
        assert_eq!(shape(error), "descriptor-copy-empty");
        let error = check_copy_range(3, 2, 4).unwrap_err();
        assert_eq!(shape(error), "descriptor-index-out-of-range");
        let error = check_copy_range(u32::MAX, 1, 4).unwrap_err();
        assert_eq!(shape(error), "descriptor-index-out-of-range");
    }
}
