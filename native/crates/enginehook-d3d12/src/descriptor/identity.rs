//! The identity heap: one native shader-visible CBV/SRV/UAV heap whose index
//! space is the engine's placed descriptor range, and its CPU-only staging
//! heap with the same indexing.
//!
//! # Contract
//!
//! - The engine passes the requested CPU start and the byte span in the two
//!   qwords after the 16-byte desc (`rdx = rsp+0x30`), then traps unless the
//!   heap's CPU start equals it and stores `bias = GPU start - CPU start`.
//! - **Object**: `count` descriptors. Engine CPU address `base + 32*i` is
//!   native visible `gpu_start + 32*i` once the engine adds its bias, so a
//!   table bind passes the engine's handle through unchanged.
//! - **Allocation**: one shader-visible heap (the GPU reads tables from it)
//!   and one non-shader-visible heap (D3D12 copies only *from* a CPU heap).
//!   The staging heap is written only at a descriptor-create decision
//!   (slots `0x88`/`0xc0`): it holds no title bytes and is never scanned.
//! - **Completion**: a descriptor is valid when the create/copy returns (CPU
//!   timeline); slot reuse after the GPU read is the engine's frame
//!   retirement.
//! - **Retirement**: process lifetime (the engine tears the heap down with
//!   the device).
//! - **Failure**: `descriptor-increment` (native increment not 32),
//!   `descriptor-heap-base`, `descriptor-heap-span`, `descriptor-heap-size`,
//!   `descriptor-heap-create`, `descriptor-identity-second`,
//!   `view-heap-limit` (a flavour whose GPU takes fewer views than the title
//!   asks for, [`crate::gpu_build::VIEW_SLOTS`]).

use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING, D3D12_DESCRIPTOR_HEAP_DESC,
    D3D12_DESCRIPTOR_HEAP_FLAG_NONE, D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
    D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, D3D12_SHADER_RESOURCE_VIEW_DESC, D3D12_SHADER_RESOURCE_VIEW_DESC_0,
    D3D12_SRV_DIMENSION_TEXTURE2D, D3D12_TEX2D_SRV, ID3D12DescriptorHeap, ID3D12Device, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM;

use super::ENGINE_DESCRIPTOR_BYTES;
use crate::gpu_build::VIEW_SLOTS;
use super::view_word::{PositionBuffer, VisibleWords, WordTable};

/// The native CBV/SRV/UAV increment is not the engine's 32.
pub const INCREMENT: &str = "descriptor-increment";
/// The requested CPU start is null or not 32-byte aligned.
pub const HEAP_BASE: &str = "descriptor-heap-base";
/// The byte span is not `count * 32` or wraps the address space.
pub const HEAP_SPAN: &str = "descriptor-heap-span";
/// A zero count.
pub const HEAP_SIZE: &str = "descriptor-heap-size";
/// The device refused one of the two heaps.
pub const HEAP_CREATE: &str = "descriptor-heap-create";
/// A second placed heap: the run has one index space.
pub const IDENTITY_SECOND: &str = "descriptor-identity-second";

/// A slot the title asked for past the most views the build's GPU takes
/// ([`VIEW_SLOTS`]): the native heaps do not have it.
pub const VIEW_LIMIT: &str = "view-heap-limit";

/// The decoded placed-heap request: the engine's CPU start and count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct IdentityPlan {
    engine_base: usize,
    count: u32,
}

impl IdentityPlan {
    /// Decodes the request, refusing by name. `increment` is the native
    /// CBV/SRV/UAV increment the device reports.
    pub fn new(engine_base: u64, bytes: u64, count: u32, increment: u32) -> Result<Self, &'static str> {
        if increment != ENGINE_DESCRIPTOR_BYTES {
            return Err(INCREMENT);
        }
        if engine_base == 0 || engine_base % u64::from(ENGINE_DESCRIPTOR_BYTES) != 0 {
            return Err(HEAP_BASE);
        }
        if count == 0 {
            return Err(HEAP_SIZE);
        }
        if bytes != u64::from(count) * u64::from(ENGINE_DESCRIPTOR_BYTES) {
            return Err(HEAP_SPAN);
        }
        let end = engine_base.checked_add(bytes).ok_or(HEAP_SPAN)?;
        let engine_base = usize::try_from(engine_base).map_err(|_| HEAP_BASE)?;
        usize::try_from(end).map_err(|_| HEAP_SPAN)?;
        Ok(IdentityPlan { engine_base, count })
    }

    /// The engine's CPU start (the placed range base).
    pub const fn engine_base(&self) -> usize {
        self.engine_base
    }

    /// The descriptor count.
    pub const fn count(&self) -> u32 {
        self.count
    }

    /// The title's slots in the native heaps: the engine's count, or one less
    /// than the most the build's GPU takes. Every AMD flavour has the engine's
    /// count.
    #[inline]
    pub const fn slots(&self) -> u32 {
        if VIEW_SLOTS <= self.count { VIEW_SLOTS - 1 } else { self.count }
    }

    /// The length of the native heaps: the engine's count (planned below the
    /// open device's limit, [`crate::gpu_build::view_slots`]), or the most the
    /// build's GPU takes. Never shorter there: the shaders hold every index to
    /// `VIEW_SLOTS - 1` whatever the engine asked (`set_view_heap_limit`).
    pub const fn made(&self) -> u32 {
        if VIEW_SLOTS == u32::MAX { self.count } else { VIEW_SLOTS }
    }

    /// The last slot of a heap with a limit: the null view a shader reads for
    /// an index at or past it.
    pub const fn null_slot(&self) -> Option<u32> {
        if VIEW_SLOTS == u32::MAX { None } else { Some(VIEW_SLOTS - 1) }
    }

    /// The engine range's span in bytes.
    pub const fn span(&self) -> usize {
        self.count as usize * ENGINE_DESCRIPTOR_BYTES as usize
    }

    /// Why slots [`Self::fits`] refused are not there: [`VIEW_LIMIT`] when the
    /// engine's own range holds them, else `outside`.
    #[cold]
    pub fn refusal(&self, index: u32, count: u32, outside: &'static str) -> &'static str {
        if u64::from(index) + u64::from(count) <= u64::from(self.count) { VIEW_LIMIT } else { outside }
    }

    /// The engine base address and descriptor count (stop fields).
    pub fn range(&self) -> (usize, u32) {
        (self.engine_base, self.count)
    }

    /// The index of a 32-byte-aligned engine CPU address inside the range.
    #[inline]
    pub fn index_of(&self, address: usize) -> Option<u32> {
        let offset = address.wrapping_sub(self.engine_base);
        if offset < self.span() && offset % ENGINE_DESCRIPTOR_BYTES as usize == 0 {
            Some((offset / ENGINE_DESCRIPTOR_BYTES as usize) as u32)
        } else {
            None
        }
    }

    /// Whether the native heaps hold `count` descriptors from `index`.
    #[inline]
    pub fn fits(&self, index: u32, count: u32) -> bool {
        u64::from(index) + u64::from(count) <= u64::from(self.slots())
    }
}

/// Writes the null view at `at`: a texture of no resource, which reads 0.
pub(crate) fn write_null_view(device: &ID3D12Device, at: usize) {
    let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() },
        },
    };
    #[cfg(feature = "shader-capture")]
    crate::measure::capture::note_srv(at, None, &desc);
    // SAFETY: a live device, a complete description of no resource and a slot
    // of the heap the caller just made.
    unsafe { device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&desc), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: at }) };
}

/// The two native heaps of the placed range, published once.
pub struct IdentityHeap {
    plan: IdentityPlan,
    private_slots: u32,
    device: ID3D12Device,
    visible: ID3D12DescriptorHeap,
    staging: ID3D12DescriptorHeap,
    visible_cpu: usize,
    visible_gpu: u64,
    staging_cpu: usize,
    /// The staging heap's view words (normal RAM, the copy sources).
    staging_words: WordTable,
    /// The visible heap's view words (upload buffer, root SRV `t255 space1`).
    visible_words: VisibleWords,
}

static IDENTITY: OnceLock<IdentityHeap> = OnceLock::new();

/// The published identity heap, or `None` before slot `0x70` created it.
#[inline]
pub fn get() -> Option<&'static IdentityHeap> {
    IDENTITY.get()
}

pub(super) fn create_heap(device: &ID3D12Device, count: u32, visible: bool) -> Result<ID3D12DescriptorHeap, &'static str> {
    let desc = D3D12_DESCRIPTOR_HEAP_DESC {
        Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
        NumDescriptors: count,
        Flags: if visible {
            D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE
        } else {
            D3D12_DESCRIPTOR_HEAP_FLAG_NONE
        },
        NodeMask: 0,
    };
    // SAFETY: a live device and a complete stack description.
    let heap = unsafe { device.CreateDescriptorHeap::<ID3D12DescriptorHeap>(&desc) }.map_err(|error| {
        tracing::error!(seam = "create/descriptors", %error, count, visible, "identity heap create refused");
        HEAP_CREATE
    })?;
    crate::machine::memory::shared_ledger::descriptors(device, &heap, desc.Type, count, visible);
    Ok(heap)
}

/// Creates and publishes the identity heap for the engine's placed request
/// `{engine_base, bytes, count}`. The native increment is asked once here.
pub fn create(
    device: &ID3D12Device,
    engine_base: u64,
    bytes: u64,
    count: u32,
) -> Result<&'static IdentityHeap, &'static str> {
    if IDENTITY.get().is_some() {
        return Err(IDENTITY_SECOND);
    }
    // SAFETY: a live device; the query has no other precondition.
    let increment =
        unsafe { device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) };
    let plan = IdentityPlan::new(engine_base, bytes, count, increment)?;
    // VINT, 2026-12-30. The title retains its original index space. Only
    // private, fence-retired lighting tables can address the optional tail.
    let original = plan.made();
    let extra = crate::ray_regeneration::extra_slots(original);
    let (made, visible) = match extra {
        0 => (original, create_heap(device, original, true)?),
        _ => match create_heap(device, original + extra, true) {
            Ok(heap) => (original + extra, heap),
            Err(_) => (original, create_heap(device, original, true)?),
        },
    };
    let staging = create_heap(device, original, false)?;
    let visible_words = VisibleWords::create(device, made)?;
    // SAFETY: both heaps are live; the start handles are valid for their life.
    let (visible_cpu, visible_gpu, staging_cpu) = unsafe {
        (
            visible.GetCPUDescriptorHandleForHeapStart().ptr,
            visible.GetGPUDescriptorHandleForHeapStart().ptr,
            staging.GetCPUDescriptorHandleForHeapStart().ptr,
        )
    };
    // A page fault outside every resource is compared with this range
    // (`dred::log_fault`).
    tracing::info!(
        seam = "create/descriptors",
        gpu_start = format_args!("{visible_gpu:#x}"),
        bytes = u64::from(made) * u64::from(ENGINE_DESCRIPTOR_BYTES),
        "view heap"
    );
    // Every slot after the title's reads as the null view, not only the last.
    for slot in plan.slots()..made {
        write_null_view(device, visible_cpu + slot as usize * ENGINE_DESCRIPTOR_BYTES as usize);
    }
    let heap = IdentityHeap {
        plan,
        private_slots: made - original,
        device: device.clone(),
        visible,
        staging,
        visible_cpu,
        visible_gpu,
        staging_cpu,
        staging_words: WordTable::leak(original),
        visible_words,
    };
    IDENTITY.set(heap).map_err(|_| IDENTITY_SECOND)?;
    IDENTITY.get().ok_or(IDENTITY_SECOND)
}

impl IdentityHeap {
    /// Number of visible-only slots after the engine's descriptor range.
    pub(crate) fn private_slots(&self) -> u32 {
        self.private_slots
    }

    /// The decoded request.
    #[inline]
    pub fn plan(&self) -> &IdentityPlan {
        &self.plan
    }

    /// The device the heaps live on (descriptor writes and copies).
    #[inline]
    pub fn device(&self) -> &ID3D12Device {
        &self.device
    }

    /// The CPU-only staging heap: the source of every copy from the range.
    pub fn staging_heap(&self) -> &ID3D12DescriptorHeap {
        &self.staging
    }

    /// The shader-visible heap, for `SetDescriptorHeaps`.
    pub fn visible_heap(&self) -> &ID3D12DescriptorHeap {
        &self.visible
    }

    /// The CPU start the engine sees (`GetCPUDescriptorHandleForHeapStart`).
    pub fn engine_cpu_start(&self) -> usize {
        self.plan.engine_base
    }

    /// The native GPU start (`GetGPUDescriptorHandleForHeapStart`).
    pub fn gpu_start(&self) -> u64 {
        self.visible_gpu
    }

    /// Whether a GPU table handle lies inside the visible heap.
    #[inline]
    pub fn contains_gpu(&self, handle: u64) -> bool {
        handle.wrapping_sub(self.visible_gpu) < u64::from(self.plan.slots()) * u64::from(ENGINE_DESCRIPTOR_BYTES)
    }

    /// Why a GPU table handle [`Self::contains_gpu`] and every other heap
    /// refused names no table ([`IdentityPlan::refusal`]).
    #[cold]
    pub fn gpu_refusal(&self, handle: u64, outside: &'static str) -> &'static str {
        if handle.wrapping_sub(self.visible_gpu) < self.plan.span() as u64 { VIEW_LIMIT } else { outside }
    }

    /// The visible heap's CPU handle of `index` (index checked by the caller).
    #[inline]
    pub fn visible_cpu(&self, index: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: self.visible_cpu + index as usize * ENGINE_DESCRIPTOR_BYTES as usize,
        }
    }

    /// Writes the view word of slot `index` in both heaps (a create or a
    /// copy into the placed range writes staging and visible together).
    #[inline]
    pub fn set_word(&self, index: u32, word: u32) {
        self.staging_words.set(index, word);
        self.visible_words.table().set(index, word);
    }

    /// Writes the acceleration-structure VA beside slot `index`'s
    /// `VIEW_RTAS` word in both heaps ([`Self::set_word`]).
    #[inline]
    pub fn set_address(&self, index: u32, va: u64) {
        self.staging_words.set_address(index, va);
        self.visible_words.table().set_address(index, va);
    }

    /// Publishes the slot of one of the title's shared position buffers to
    /// the stages ([`VisibleWords::set_position_slot`]).
    pub fn set_position_slot(&self, buffer: PositionBuffer, slot: u32) {
        self.visible_words.set_position_slot(buffer, slot);
    }

    /// The staging heap's view words (copy sources).
    #[inline]
    pub fn staging_words(&self) -> WordTable {
        self.staging_words
    }

    /// The visible heap's view words (table fills write only these).
    #[inline]
    pub fn visible_words(&self) -> WordTable {
        self.visible_words.table()
    }

    /// The GPU address of the visible words: the root SRV every list sets
    /// with a root signature that declares it.
    #[inline]
    pub fn words_va(&self) -> u64 {
        self.visible_words.gpu_va()
    }

    /// The staging heap's CPU handle of `index` (index checked by the caller).
    #[inline]
    pub fn staging_cpu(&self, index: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: self.staging_cpu + index as usize * ENGINE_DESCRIPTOR_BYTES as usize,
        }
    }
}
