//! One buffer: the heap class follows the plan's purpose; the memory comes
//! from the [`Allocator`] (a placed resource in a pooled heap, or a dedicated
//! heap for a large one). `committed_buffer` remains for the uploader's own
//! staging segments, which are few and long-lived.

use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use enginehook_contract::plan::{BufferFlags, BufferPlan, Purpose};
use enginehook_contract::refusal::Refusal;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_CPU_PAGE_PROPERTY_UNKNOWN, D3D12_HEAP_FLAG_CREATE_NOT_ZEROED, D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_TYPE,
    D3D12_MEMORY_POOL_UNKNOWN, D3D12_RANGE, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER,
    D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE,
    D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_FLAGS, D3D12_RESOURCE_STATE_COMMON,
    D3D12_RESOURCE_STATES,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR, ID3D12Device, ID3D12Heap, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};

use super::alloc::{Allocation, Allocator, PlacedResource};
use super::cpu_write::BufferWrite;
use crate::error::{Error, Step};
use crate::heap::HeapKind;

pub const ZERO_SIZE: Refusal = Refusal::new("buffer-zero-size");
pub const CPU_ONLY_HAS_NO_BUFFER: Refusal = Refusal::new("buffer-purpose-cpu-only");
pub const CREATE_FAILED: Refusal = Refusal::new("buffer-committed-resource");
pub const MAP_FAILED: Refusal = Refusal::new("buffer-map");
pub const NOT_MAPPED: Refusal = Refusal::new("buffer-not-mapped");
pub const RANGE: Refusal = Refusal::new("buffer-range");

/// The allocator's memory class of a purpose: one table, one place; nothing
/// else decides a heap. `CpuOnly` has none. CPU-written buffers are GPU
/// upload (ReBAR) memory; the backend refuses a device without it. A buffer
/// the CPU rewrites per lock (`persistent_map: false`) is DEFAULT memory plus
/// its staging slots.
pub const fn class_for(purpose: Purpose) -> Option<HeapKind> {
    match purpose {
        // A CPU-written buffer rewritten through its lock is a DEFAULT buffer
        // fed by staging copies (`super::cpu_write`).
        Purpose::GpuOnly | Purpose::Upload { persistent_map: false } => Some(HeapKind::Default),
        Purpose::Upload { persistent_map: true } => Some(HeapKind::GpuUpload),
        Purpose::Readback => Some(HeapKind::Readback),
        Purpose::CpuOnly => None,
    }
}

/// `D3D12_RESOURCE_FLAGS` of a buffer plan's PC flags.
pub fn resource_flags(flags: BufferFlags) -> D3D12_RESOURCE_FLAGS {
    let mut out = D3D12_RESOURCE_FLAG_NONE;
    if flags.unordered_access {
        out |= D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
    }
    if flags.deny_shader_resource {
        out |= D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE;
    }
    out
}

/// The buffer's `D3D12_RESOURCE_DESC`.
pub fn buffer_desc(size: u64, flags: D3D12_RESOURCE_FLAGS) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Alignment: 0,
        Width: size,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_UNKNOWN,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: flags,
    }
}

/// One committed buffer on `heap_type`, created in `state`. Never pre-zeroed:
/// the book's content state is the only claim about the bytes.
pub fn committed_buffer(
    device: &ID3D12Device,
    heap_type: D3D12_HEAP_TYPE,
    state: D3D12_RESOURCE_STATES,
    size: u64,
    flags: D3D12_RESOURCE_FLAGS,
) -> Result<ID3D12Resource, Error> {
    let heap = D3D12_HEAP_PROPERTIES {
        Type: heap_type,
        CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_UNKNOWN,
        MemoryPoolPreference: D3D12_MEMORY_POOL_UNKNOWN,
        CreationNodeMask: 1,
        VisibleNodeMask: 1,
    };
    let _doing = enginehook_telemetry::doing::otherwise(enginehook_telemetry::doing::Doing::Buffer);
    let desc = buffer_desc(size, flags);
    let mut resource: Option<ID3D12Resource> = None;
    // SAFETY: `heap` and `desc` are initialised C structs that outlive the
    // call and `resource` is a valid out slot. Only CREATE_NOT_ZEROED is named
    // (the buffer-only heap flags are the runtime's own alias and are
    // E_INVALIDARG when passed explicitly).
    enginehook_telemetry::timed!(super::alloc::COMMITTED_CREATE_TIME, unsafe {
        device.CreateCommittedResource(
            &heap,
            D3D12_HEAP_FLAG_CREATE_NOT_ZEROED,
            &desc,
            state,
            None,
            &mut resource as *mut Option<ID3D12Resource>,
        )
    })
    .map_err(|e| Error::Hr { step: Step::CommittedResource, code: e.code() })?;
    #[cfg(feature = "shader-capture")]
    if let Some(resource) = &resource {
        crate::measure::capture::note_resource(resource, None, Default::default(), 0);
    }
    #[cfg(feature = "diagnostics")]
    if let Some(resource) = &resource {
        crate::measure::debug_name::set(resource, format_args!("committed buffer heap={} bytes={size}", heap_type.0));
    }
    resource.ok_or(Error::Unsupported {
        step: Step::CommittedResource,
        shape: "committed-resource-null",
    })
}

/// One booked buffer, placed by the allocator. Mapped for the whole life of
/// an upload or readback buffer (persistent mapping is legal on those
/// heaps); unmapped, released and its range returned on drop. The book drops
/// it only after the GPU fence that retires it.
pub struct HostBuffer {
    placed: Option<PlacedResource>,
    /// A view of another buffer's memory ([`super::buffer_view`]): the
    /// resource placed over that buffer's range and the heap it lies in (one
    /// reference, so the heap outlives the view whatever the drop order).
    /// It owns no range: its drop releases the resource only.
    view: Option<(ID3D12Resource, ID3D12Heap)>,
    /// Bytes of a view's resource before the buffer's first byte
    /// ([`super::buffer_view`], "Lead"); 0 for every other buffer.
    lead: u64,
    allocator: Arc<Allocator>,
    gpu_va: u64,
    mapped: *mut c_void,
    size: u64,
    purpose: Purpose,
    flags: BufferFlags,
    /// Content was written (create-time copy or an upload): a later write
    /// may race engine lists reading it.
    written: AtomicBool,
    /// The staging slots of a buffer the CPU rewrites per lock
    /// (`Purpose::Upload { persistent_map: false }`).
    cpu: Option<Box<BufferWrite>>,
}

// SAFETY: a `HostBuffer` owns one D3D12 resource and the one mapping D3D12
// gave it. COM interfaces are free-threaded; the raw mapped pointer is only
// handed to the engine and written through `copy_in` on ranges the caller
// proved inside the buffer. Unmap runs once, on drop.
unsafe impl Send for HostBuffer {}
unsafe impl Sync for HostBuffer {}

impl HostBuffer {
    /// Creates the buffer for `plan` in the memory class its purpose names.
    pub fn create(allocator: &Arc<Allocator>, plan: &BufferPlan) -> Result<Self, Refusal> {
        if plan.size == 0 {
            return Err(ZERO_SIZE);
        }
        let Some(class) = class_for(plan.purpose) else {
            return Err(CPU_ONLY_HAS_NO_BUFFER);
        };
        let desc = buffer_desc(plan.size, resource_flags(plan.flags));
        // Default memory starts COMMON (promoted on first use); the allocator
        // forces the only legal state on the CPU-visible classes.
        let placed =
            allocator.create_placed_resource(class, &desc, D3D12_RESOURCE_STATE_COMMON, None)?;
        // SAFETY: a live buffer resource.
        let gpu_va = unsafe { placed.resource.GetGPUVirtualAddress() };
        let mut buffer = Self {
            placed: Some(placed),
            view: None,
            lead: 0,
            allocator: Arc::clone(allocator),
            gpu_va,
            mapped: std::ptr::null_mut(),
            size: plan.size,
            purpose: plan.purpose,
            flags: plan.flags,
            written: AtomicBool::new(false),
            cpu: None,
        };
        if plan.purpose == (Purpose::Upload { persistent_map: false }) {
            buffer.cpu = Some(Box::new(BufferWrite::new(allocator, plan.size)?));
        } else if plan.purpose.mapped() {
            // Readback declares its whole range readable; upload declares no
            // read range (the CPU only writes).
            let read = D3D12_RANGE { Begin: 0, End: plan.size as usize };
            let none = D3D12_RANGE { Begin: 0, End: 0 };
            let range = if plan.purpose == Purpose::Readback { &read } else { &none };
            let mut mapped: *mut c_void = std::ptr::null_mut();
            // SAFETY: subresource 0 of a buffer on a CPU-visible heap;
            // `mapped` is a valid out slot. On failure `buffer` drops and
            // returns its range.
            enginehook_telemetry::timed!(super::alloc::MAP_TIME, unsafe {
                buffer.resource().Map(0, Some(range), Some(&mut mapped))
            })
            .map_err(|_| MAP_FAILED)?;
            if mapped.is_null() {
                return Err(MAP_FAILED);
            }
            buffer.mapped = mapped;
        }
        Ok(buffer)
    }

    /// A view of another buffer's memory: `resource` was placed by
    /// [`super::buffer_view`] over that buffer's range of `heap`, `lead`
    /// bytes before the content. GPU-only, never mapped, never recycled.
    pub(super) fn from_view(resource: ID3D12Resource, heap: ID3D12Heap, lead: u64, allocator: &Arc<Allocator>, plan: &BufferPlan) -> Self {
        // SAFETY: a live buffer resource.
        let gpu_va = unsafe { resource.GetGPUVirtualAddress() } + lead;
        Self {
            placed: None,
            view: Some((resource, heap)),
            lead,
            allocator: Arc::clone(allocator),
            gpu_va,
            mapped: std::ptr::null_mut(),
            size: plan.size,
            purpose: plan.purpose,
            flags: plan.flags,
            // The content is the source's, booked by the view's state.
            written: AtomicBool::new(true),
            cpu: None,
        }
    }

    pub fn resource(&self) -> &ID3D12Resource {
        match (&self.placed, &self.view) {
            (Some(placed), _) => &placed.resource,
            (None, Some((resource, _))) => resource,
            (None, None) => unreachable!("a live buffer holds its resource"),
        }
    }

    /// Whether this buffer is a view of another buffer's memory.
    pub fn is_view(&self) -> bool {
        self.view.is_some()
    }

    /// Where the buffer's first byte lies in [`Self::resource`]: whoever pairs
    /// the resource with an offset adds it ([`Self::gpu_va`] has it already).
    pub const fn lead(&self) -> u64 {
        self.lead
    }

    /// The allocation the buffer is placed in (`None` once released).
    pub fn allocation(&self) -> Option<&Allocation> {
        self.placed.as_ref().map(|p| &p.allocation)
    }

    pub const fn gpu_va(&self) -> u64 {
        self.gpu_va
    }

    pub const fn size(&self) -> u64 {
        self.size
    }

    pub const fn purpose(&self) -> Purpose {
        self.purpose
    }

    /// The shape a retired buffer is kept under for reuse
    /// ([`super::recycle`]): a pool-placed buffer without staging slots of a
    /// recyclable purpose and size; `None` for every other.
    pub fn recycle_key(&self) -> Option<super::recycle::RecycleKey> {
        let pooled = self.allocation().is_some_and(|a| !a.is_dedicated());
        if !pooled || self.cpu.is_some() {
            return None;
        }
        super::recycle::RecycleKey::of(self.size, self.purpose, self.flags)
    }

    /// A retired buffer handed to a new booking: it holds no content (the
    /// first-content decision is a fresh buffer's).
    pub fn reuse(&self) {
        self.written.store(false, Ordering::Release);
    }

    /// The CPU pointer; null for a `GpuOnly` buffer and for a CPU-written
    /// one (its writes go through [`Self::cpu`]).
    pub fn mapped(&self) -> *mut c_void {
        self.mapped
    }

    /// The staging slots of a CPU-written buffer.
    pub fn cpu(&self) -> Option<&BufferWrite> {
        self.cpu.as_deref()
    }

    /// The CPU pointer the create publishes: the mapping, or a CPU-written
    /// buffer's staging (the engine's lock is the seam's, never this value).
    pub fn published_mapped(&self) -> usize {
        self.cpu.as_deref().map_or(self.mapped as usize, BufferWrite::mapped)
    }

    /// Marks the buffer as holding content; answers whether it already did
    /// (the next write is then an overwrite of content the GPU may read).
    /// Called only once the content is recorded or copied.
    pub fn mark_written(&self) -> bool {
        self.written.swap(true, Ordering::AcqRel)
    }

    /// Whether earlier content was recorded or copied into the buffer.
    pub fn written(&self) -> bool {
        self.written.load(Ordering::Acquire)
    }

    /// The first content of a mapped buffer: the range is checked, then the
    /// buffer is marked written and the bytes copied; answers `false` (and
    /// copies nothing) when it already held content. A refusal marks
    /// nothing.
    pub fn copy_in_first(&self, offset: u64, bytes: &[u8]) -> Result<bool, Refusal> {
        let end = self.checked(offset, bytes)?;
        if self.mark_written() {
            return Ok(false);
        }
        self.copy_unchecked(offset, end, bytes);
        Ok(true)
    }

    fn checked(&self, offset: u64, bytes: &[u8]) -> Result<u64, Refusal> {
        if self.mapped.is_null() {
            return Err(NOT_MAPPED);
        }
        let end = offset.checked_add(bytes.len() as u64).ok_or(RANGE)?;
        if end > self.size {
            return Err(RANGE);
        }
        Ok(end)
    }

    fn copy_unchecked(&self, offset: u64, end: u64, bytes: &[u8]) {
        debug_assert!(!self.mapped.is_null() && end <= self.size);
        // SAFETY: the destination range lies inside the live mapping of `size`
        // bytes (`checked`); `bytes` is a distinct host slice.
        unsafe {
            std::ptr::copy_nonoverlapping(
                bytes.as_ptr(),
                (self.mapped as *mut u8).add(offset as usize),
                bytes.len(),
            );
        }
    }

    /// Copies `bytes` into the mapping at `offset`. The range is checked; an
    /// unmapped buffer is `buffer-not-mapped`.
    pub fn copy_in(&self, offset: u64, bytes: &[u8]) -> Result<(), Refusal> {
        let end = self.checked(offset, bytes)?;
        self.written.store(true, Ordering::Release);
        self.copy_unchecked(offset, end, bytes);
        Ok(())
    }
}

impl Drop for HostBuffer {
    fn drop(&mut self) {
        // A view owns no range: dropping its resource (then its heap
        // reference) is all.
        let Some(placed) = self.placed.take() else { return };
        if !self.mapped.is_null() {
            // SAFETY: this buffer owns the one mapping it took; the whole
            // range may have been written, so no written range is declared.
            unsafe { placed.resource.Unmap(0, None) };
        }
        if let Err(refusal) = self.allocator.free_placed(placed) {
            // The range came from this allocator and is freed once: a
            // refusal here is a bookkeeping defect, never a GPU hazard.
            tracing::error!(why = refusal.name(), "enginehook buffer: range not returned");
        }
    }
}

impl std::fmt::Debug for HostBuffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HostBuffer")
            .field("size", &self.size)
            .field("purpose", &self.purpose)
            .field("mapped", &!self.mapped.is_null())
            .finish()
    }
}

/// Copies `bytes` into an UPLOAD-heap buffer through a short-lived mapping.
pub fn fill_upload(resource: &ID3D12Resource, bytes: &[u8]) -> Result<(), Refusal> {
    let mut mapped: *mut c_void = std::ptr::null_mut();
    let none = D3D12_RANGE { Begin: 0, End: 0 };
    // SAFETY: an upload-heap buffer of at least `bytes.len()` bytes.
    unsafe { resource.Map(0, Some(&none), Some(&mut mapped)) }.map_err(|_| MAP_FAILED)?;
    if mapped.is_null() {
        return Err(MAP_FAILED);
    }
    // SAFETY: the mapping covers the buffer; mapped once, unmapped once.
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), mapped.cast::<u8>(), bytes.len());
        resource.Unmap(0, None);
    }
    Ok(())
}
