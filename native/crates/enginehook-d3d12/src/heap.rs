//! Host heaps: where a resource's memory comes from.
//!
//! Where a heap's memory comes from is [`HeapKind`], and which resource kinds
//! may live in a heap is [`HeapContents`]. A committed resource create names
//! both, and the device's one capability fact ([`HeapFacts`]) decides whether
//! the GPU-upload heap is grantable at all.
//!
//! # One mapping
//!
//! There is one place a buffer role becomes a heap: the portable plan's
//! [`BufferAccess`](enginehook_contract::direct::BufferAccess) is mapped to a
//! `D3D12_HEAP_TYPE` in
//! [`crate::resource::backend::D3d12Backend::create`] (and the same text state in
//! [`ResourcePlan::buffer`](crate::resource::ResourcePlan::buffer)), with
//! [`HeapFacts::gpu_upload`] as the one device fact. This module carries the
//! vocabulary and the heap flags, never a second per-resource heap decision.
//!
//! The plan carries no optional heap flags. `D3D12_HEAP_FLAG_CREATE_NOT_RESIDENT`
//! is a heap-residency flag, not a tiled-resources grant, and the residency
//! model it implies is the console's page/tile ownership, which the native
//! design rejects. A shape no device fact proves and no native plan needs is
//! not expressed here: a plan that asks for one is a refusal at the plan above.
//!
//! # Current state
//!
//! Buffers and textures are placed resources in heaps the allocator owns
//! ([`crate::resource::alloc`]). A caller that reaches a missing operation
//! gets a named [`Error::Unsupported`], never a silently different allocation.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_FEATURE, D3D12_HEAP_FLAGS, D3D12_RESOURCE_FLAGS, D3D12_HEAP_TYPE, D3D12_HEAP_TYPE_DEFAULT, D3D12_HEAP_TYPE_GPU_UPLOAD,
    D3D12_HEAP_TYPE_READBACK, D3D12_HEAP_TYPE_UPLOAD,
};

/// Where a resource's memory must come from.
///
/// GPU-only memory, a CPU-written staging area and a CPU-read area are the
/// three destinations a native port needs. A resource that needs both CPU and
/// GPU access for its whole life is a question for the plan above, not a
/// fourth heap type.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HeapKind {
    /// GPU-only memory: render targets, depth, sampled and storage textures
    /// and buffers the CPU never touches.
    Default,
    /// CPU-written staging memory for one transfer to the GPU.
    Upload,
    /// CPU-read memory for one transfer from the GPU.
    Readback,
    /// Memory the CPU writes every frame and the GPU reads directly. A device
    /// capability: a device that does not grant it refuses this kind by name
    /// rather than receiving [`HeapKind::Upload`] in its place.
    GpuUpload,
}

impl HeapKind {
    /// The heap's stable name, lowercase with hyphens.
    pub const fn name(self) -> &'static str {
        match self {
            HeapKind::Default => "default",
            HeapKind::Upload => "upload",
            HeapKind::Readback => "readback",
            HeapKind::GpuUpload => "gpu-upload",
        }
    }

    /// The D3D12 heap type.
    pub const fn heap_type(self) -> D3D12_HEAP_TYPE {
        match self {
            HeapKind::Default => D3D12_HEAP_TYPE_DEFAULT,
            HeapKind::Upload => D3D12_HEAP_TYPE_UPLOAD,
            HeapKind::Readback => D3D12_HEAP_TYPE_READBACK,
            HeapKind::GpuUpload => D3D12_HEAP_TYPE_GPU_UPLOAD,
        }
    }
}

/// Which resource kinds a heap admits, when the heap is narrower than "any".
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HeapContents {
    /// Buffers and textures.
    Any,
    /// Buffers only.
    Buffers,
    /// Render-target and depth-stencil textures only.
    RenderTargets,
    /// Every texture except render targets and depth-stencil.
    Textures,
}

/// What the device grants for heap kinds, read once at
/// [`open`](crate::device::open).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeapFacts {
    /// Whether the device accepts `D3D12_HEAP_TYPE_GPU_UPLOAD`.
    pub gpu_upload: bool,
    /// Whether the device grants tight placement of buffers
    /// (`D3D12_TIGHT_ALIGNMENT_TIER_1`, Agility SDK 1.618.1 and later): a
    /// placed buffer with [`RESOURCE_FLAG_USE_TIGHT_ALIGNMENT`] takes the size
    /// the device answers (its own on some, rounded up on others)
    /// at an alignment of at most 256 B instead of 64 KiB, still one
    /// resource per buffer. An older runtime has no answer: not granted.
    pub tight_buffers: bool,
}

/// `D3D12_FEATURE_D3D12_TIGHT_ALIGNMENT` (Agility SDK 1.618.1 `d3d12.h`);
/// the 0.62 bindings crate does not declare it.
pub(crate) const FEATURE_TIGHT_ALIGNMENT: D3D12_FEATURE = D3D12_FEATURE(54);
/// `D3D12_RESOURCE_FLAG_USE_TIGHT_ALIGNMENT` (same header); valid only on a
/// device that reports tier 1, `E_INVALIDARG` elsewhere.
pub const RESOURCE_FLAG_USE_TIGHT_ALIGNMENT: D3D12_RESOURCE_FLAGS = D3D12_RESOURCE_FLAGS(0x400);
/// `D3D12_TIGHT_ALIGNMENT_TIER_1`.
pub(crate) const TIGHT_ALIGNMENT_TIER_1: i32 = 1;

/// `D3D12_FEATURE_DATA_TIGHT_ALIGNMENT`: one `D3D12_TIGHT_ALIGNMENT_TIER`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct FeatureDataTightAlignment {
    pub support_tier: i32,
}

/// The heap's D3D12 flags for `contents`.
///
/// The mapping is the one D3D12 defines, not a per-resource heuristic: a
/// narrower heap denies the kinds it excludes and admits the rest.
pub const fn heap_flags(contents: HeapContents) -> D3D12_HEAP_FLAGS {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_HEAP_FLAG_ALLOW_ALL_BUFFERS_AND_TEXTURES, D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
        D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES, D3D12_HEAP_FLAG_ALLOW_ONLY_RT_DS_TEXTURES,
    };
    match contents {
        HeapContents::Any => D3D12_HEAP_FLAG_ALLOW_ALL_BUFFERS_AND_TEXTURES,
        HeapContents::Buffers => D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
        HeapContents::RenderTargets => D3D12_HEAP_FLAG_ALLOW_ONLY_RT_DS_TEXTURES,
        HeapContents::Textures => D3D12_HEAP_FLAG_ALLOW_ONLY_NON_RT_DS_TEXTURES,
    }
}
