//! PC residency: the card's budget and the residency priority of the memory
//! the GPU writes.
//!
//! Everything here is a Windows/D3D12 mechanism, not a console model:
//!
//! - [`Budget`] reads the card's and the shared segment's budget and usage as
//!   DXGI counts them, for the adapter the device was created on (the memory
//!   gauge the engine's streaming admission reads, and the measuring build's
//!   memory line); [`BudgetNews`] says when Windows changed it.
//! - [`written_priority`] is the one rule about which memory asks for a high
//!   residency priority, read from the resource's own heap and flags;
//!   [`set_priority`] and [`set_priorities`] apply it
//!   (`ID3D12Device1::SetResidencyPriority`). The allocator sets it on its
//!   GPU-written heaps, the acceleration structures on their committed
//!   buffers, where each object is made.
//!
//! No allocation, no resource table and no ownership of the objects it is
//! handed; no policy is stored per resource and no switch turns a path on or
//! off at runtime. The OS video memory manager decides what to demote under
//! pressure; the priorities tell it what to keep.
//!
//! # Refusals
//!
//! An empty object set is [`Error::Unsupported`] named `residency-objects-empty`
//! at [`Step::ResidencyPriority`]: D3D12 would accept it as a no-op, and a
//! call that applies nothing is a plan fault, not a success. A device without
//! an adapter for its own LUID is [`Error::NoAdapter`] named `device-luid`.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_TYPE, D3D12_HEAP_TYPE_CUSTOM, D3D12_HEAP_TYPE_DEFAULT, D3D12_MEMORY_POOL,
    D3D12_MEMORY_POOL_L1, D3D12_RESIDENCY_PRIORITY, D3D12_RESIDENCY_PRIORITY_HIGH,
    D3D12_RESOURCE_FLAGS, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
    D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    ID3D12Device, ID3D12Device1, ID3D12Pageable,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_MEMORY_SEGMENT_GROUP,
    DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL,
    DXGI_QUERY_VIDEO_MEMORY_INFO, IDXGIAdapter3, IDXGIFactory4,
};
use windows::core::Interface;

use crate::error::{hr, Error, Result, Step};

mod news;
pub(crate) mod reserve;
pub use news::BudgetNews;
pub use reserve::COUNTERS as RESERVE_COUNTERS;

// ---------------------------------------------------------------------------
// The card's budget
// ---------------------------------------------------------------------------

/// One DXGI memory segment as the adapter reports it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MemorySegment {
    /// The budget the system plans for this process in the segment.
    pub budget: u64,
    /// This process's usage in the segment.
    pub usage: u64,
    /// Bytes the process could still reserve.
    pub available_for_reservation: u64,
    /// Bytes the process has reserved.
    pub reservation: u64,
}

/// The card's own segment and the segment it shares with the PC.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VideoMemory {
    /// The card's local memory (`DXGI_MEMORY_SEGMENT_GROUP_LOCAL`).
    pub local: MemorySegment,
    /// The shared system memory the card may use
    /// (`DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL`).
    pub shared: MemorySegment,
}

impl VideoMemory {
    /// This process's usage of the card's own segment, as a whole percentage of
    /// its budget. A segment with no budget reports `0`.
    pub fn used_percent(&self) -> u64 {
        if self.local.budget == 0 {
            0
        } else {
            (u128::from(self.local.usage) * 100 / u128::from(self.local.budget)) as u64
        }
    }

    /// The card's own budget not yet in use, or `0` when usage is at or above
    /// it.
    pub fn local_free(&self) -> u64 {
        self.local.budget.saturating_sub(self.local.usage)
    }
}

/// The DXGI budget readings for the adapter a device was created on.
///
/// The adapter is resolved once, from the device's own LUID. Each [`read`] is a
/// fresh pair of `QueryVideoMemoryInfo` calls, because the budget moves with
/// the rest of the system; the adapter itself does not.
///
/// [`read`]: Budget::read
#[derive(Clone)]
pub struct Budget {
    adapter: IDXGIAdapter3,
}

impl Budget {
    /// Resolves the adapter of `device` through a DXGI factory.
    ///
    /// A factory that cannot enumerate the device's LUID is
    /// [`Error::NoAdapter`] named `device-luid`; no other adapter is read in its
    /// place.
    pub fn for_device(device: &ID3D12Device) -> Result<Self> {
        let factory: IDXGIFactory4 = hr(
            Step::DxgiFactory,
            unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) },
        )?;
        let luid = unsafe { device.GetAdapterLuid() };
        let adapter: IDXGIAdapter3 =
            hr(Step::AdapterSelection, unsafe { factory.EnumAdapterByLuid(luid) })
                .map_err(|_| Error::NoAdapter { kind: "device-luid" })?;
        #[cfg(feature = "telemetry")]
        let _ = WATCHED.set(adapter.clone());
        Ok(Budget { adapter })
    }

    /// Adopts an adapter the caller already resolved.
    pub const fn from_adapter(adapter: IDXGIAdapter3) -> Self {
        Budget { adapter }
    }

    /// The adapter's id, for what the graphics kernel counts of it.
    pub fn luid(&self) -> Option<windows::Win32::Foundation::LUID> {
        // SAFETY: a live adapter; reads only.
        unsafe { self.adapter.GetDesc() }.ok().map(|desc| desc.AdapterLuid)
    }

    /// The card's PCI vendor and device.
    pub fn pci_ids(&self) -> Option<(u32, u32)> {
        // SAFETY: a live adapter; reads only.
        unsafe { self.adapter.GetDesc() }.ok().map(|desc| (desc.VendorId, desc.DeviceId))
    }

    /// The card's own memory in bytes, whoever holds it.
    pub fn card_bytes(&self) -> Option<u64> {
        // SAFETY: a live adapter; reads only.
        unsafe { self.adapter.GetDesc() }.ok().map(|desc| desc.DedicatedVideoMemory as u64)
    }

    /// The card's name, as its driver gives it.
    pub fn card_name(&self) -> Option<String> {
        // SAFETY: a live adapter; reads only.
        let name = unsafe { self.adapter.GetDesc() }.ok()?.Description;
        let end = name.iter().position(|&u| u == 0).unwrap_or(name.len());
        Some(String::from_utf16_lossy(&name[..end]))
    }

    /// The local (video memory) segment alone: one `QueryVideoMemoryInfo`.
    pub fn read_local(&self) -> Result<MemorySegment> {
        read_segment(&self.adapter, DXGI_MEMORY_SEGMENT_GROUP_LOCAL)
    }

    /// Both segments as the system counts them now.
    pub fn read(&self) -> Result<VideoMemory> {
        Ok(VideoMemory {
            local: read_segment(&self.adapter, DXGI_MEMORY_SEGMENT_GROUP_LOCAL)?,
            shared: read_segment(&self.adapter, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL)?,
        })
    }
}

/// The adapter the hitch report reads, once the device's budget exists.
#[cfg(feature = "telemetry")]
static WATCHED: std::sync::OnceLock<IDXGIAdapter3> = std::sync::OnceLock::new();

/// Video memory in use and the budget, in bytes, for the hitch report.
#[cfg(feature = "telemetry")]
pub fn watched_local() -> Option<[u64; 2]> {
    let segment = read_segment(WATCHED.get()?, DXGI_MEMORY_SEGMENT_GROUP_LOCAL).ok()?;
    Some([segment.usage, segment.budget])
}

fn read_segment(adapter: &IDXGIAdapter3, group: DXGI_MEMORY_SEGMENT_GROUP) -> Result<MemorySegment> {
    let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
    hr(Step::MemoryBudget, unsafe {
        adapter.QueryVideoMemoryInfo(0, group, &mut info)
    })?;
    Ok(MemorySegment {
        budget: info.Budget,
        usage: info.CurrentUsage,
        available_for_reservation: info.AvailableForReservation,
        reservation: info.CurrentReservation,
    })
}

// ---------------------------------------------------------------------------
// Residency priority
// ---------------------------------------------------------------------------

/// Refuses an empty object set by name: a call that applies nothing is a plan
/// fault, not a no-op success. `step` is the operation that would have applied
/// it, so the refusal names the call the caller made.
fn check_objects(step: Step, count: usize) -> Result<()> {
    if count == 0 {
        return Err(Error::Unsupported {
            step,
            shape: "residency-objects-empty",
        });
    }
    Ok(())
}

/// The residency priority a written resource asks for, from facts the resource
/// itself reports.
///
/// Only memory that lives on the card and is written by the GPU - a render
/// target, a depth-stencil surface or a UAV - asks for
/// [`D3D12_RESIDENCY_PRIORITY_HIGH`]. Sampled-only memory and CPU-visible heaps
/// ask for nothing, and `None` means the caller sets no priority at all.
pub fn written_priority(
    flags: D3D12_RESOURCE_FLAGS,
    heap_type: D3D12_HEAP_TYPE,
    pool: D3D12_MEMORY_POOL,
) -> Option<D3D12_RESIDENCY_PRIORITY> {
    let written = D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET
        | D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL
        | D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
    let on_card = heap_type == D3D12_HEAP_TYPE_DEFAULT
        || (heap_type == D3D12_HEAP_TYPE_CUSTOM && pool == D3D12_MEMORY_POOL_L1);
    (on_card && (flags & written).0 != 0).then_some(D3D12_RESIDENCY_PRIORITY_HIGH)
}

/// Sets one residency priority for each object.
///
/// The priorities are the caller's decisions (for example a CPU-written upload
/// buffer set to lowest, a written target to high); this module applies them in
/// one `SetResidencyPriority` call and never substitutes a different priority.
pub fn set_priorities(
    device: &ID3D12Device,
    objects: &[(&ID3D12Pageable, D3D12_RESIDENCY_PRIORITY)],
) -> Result<()> {
    check_objects(Step::ResidencyPriority, objects.len())?;
    let pageables: Vec<Option<ID3D12Pageable>> = objects
        .iter()
        .map(|(object, _)| Some(ID3D12Pageable::clone(object)))
        .collect();
    let priorities: Vec<D3D12_RESIDENCY_PRIORITY> =
        objects.iter().map(|(_, priority)| *priority).collect();
    let device1: ID3D12Device1 = device.cast().map_err(|e| Error::Hr {
        step: Step::ResidencyPriority,
        code: e.code(),
    })?;
    hr(Step::ResidencyPriority, unsafe {
        device1.SetResidencyPriority(
            pageables.len() as u32,
            pageables.as_ptr(),
            priorities.as_ptr(),
        )
    })
}

/// Sets one residency priority for one object.
pub fn set_priority(
    device: &ID3D12Device,
    object: &ID3D12Pageable,
    priority: D3D12_RESIDENCY_PRIORITY,
) -> Result<()> {
    set_priorities(device, &[(object, priority)])
}

#[cfg(test)]
mod tests;
