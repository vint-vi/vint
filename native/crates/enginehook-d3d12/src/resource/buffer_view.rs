//! A buffer that is a view of a range of another buffer's memory (seam
//! `create/streamed-chunks-gpu`): the engine constructs a vertex or index buffer whose content it
//! states inside a GPU chunk (class-B bytes DirectStorage decompressed into
//! VRAM), and the native buffer is a placed resource over exactly those
//! bytes, in the chunk's own heap. No copy, no second allocation: the bytes
//! land once, where the buffer reads them.
//!
//! - One `ID3D12Resource` per engine record, as the record ABI needs
//!   (the title calls `GetGPUVirtualAddress`,
//!   barriers and `Release` on `+0x20`); its GPU address is the chunk's plus
//!   the offset.
//! - Placement: `CreatePlacedResource` at the chunk allocation's heap offset
//!   plus the object's offset, aligned down to the alignment the device
//!   answers for the desc (`D3D12_RESOURCE_FLAG_USE_TIGHT_ALIGNMENT` when the
//!   device grants it): 8 bytes on some devices, 256 on others, 64 KiB
//!   without the tight tier. Never a copy.
//! - Size: the device's answer too. The D3D12 text for tight buffers wants it
//!   to be the width, but a device may take more, and D3D12 wants all of it
//!   inside the heap. The view keeps it inside the chunk: near the chunk's end
//!   it starts earlier, never past the end and never cut.
//! - **Lead**: the bytes between the resource's start and the object's, 0
//!   where the object already lies on the alignment and the device's size
//!   fits behind it. The resource is `lead`
//!   bytes longer; the published GPU address is the object's own. Who pairs
//!   the engine's `+0x20` pointer with an offset adds the lead
//!   ([`lead_of`]): the view creates (`descriptor/view.rs`) and
//!   `CopyBufferRegion` (`console/list/work.rs`). It travels as private data
//!   of the resource, so it lives exactly as long as the pointer does; until
//!   a device makes the first one, asking costs one relaxed load.
//! - Memory: the view owns none. Its source's book entry keeps the range
//!   until the view was destroyed, also when the source was released first
//!   (`enginehook-core` `resources/views.rs`); the view holds a heap reference
//!   so the drop order of the two never matters.
//! - States: the view starts `COMMON` and is promoted implicitly on first
//!   use like every buffer; buffers that alias are data-inheriting in D3D12,
//!   so the chunk's content written by the load is the view's.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use enginehook_contract::plan::{BufferPlan, Purpose};
use enginehook_contract::refusal::Refusal;
use enginehook_telemetry::{count, counters};
use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_STATE_COMMON, ID3D12Resource};
use windows::Win32::Graphics::Dxgi::DXGI_ERROR_NOT_FOUND;
use windows::core::GUID;

use super::alloc::Allocator;
use super::buffer::{HostBuffer, buffer_desc, resource_flags};
use crate::heap::RESOURCE_FLAG_USE_TIGHT_ALIGNMENT;

counters! {
    // Buffers placed over a chunk's memory (no copy), and their bytes.
    pub BUFFER_CHUNK_VIEWS = "resource/buffer-chunk-views";
    // Of those: views whose resource starts before the buffer (the object's
    // offset is no multiple of the device's alignment), and their lead bytes.
    pub BUFFER_CHUNK_VIEW_LEADS = "resource/buffer-chunk-view-leads";
}

/// A view of a buffer that is not GPU-only, or a GPU-only view of one.
pub const VIEW_PURPOSE: Refusal = Refusal::new("buffer-chunk-view-purpose");
/// The source is not a placed buffer of its own (a view, or no allocation).
pub const VIEW_SOURCE: Refusal = Refusal::new("buffer-chunk-view-source");
/// The device answered no placement for the view's desc.
pub const VIEW_SHAPE: Refusal = Refusal::new("buffer-chunk-view-shape");
/// The device's alignment for the desc is no power of two, or its answers grow
/// with every start they move.
pub const VIEW_ALIGNMENT: Refusal = Refusal::new("buffer-chunk-view-alignment");
/// The object does not lie inside the source's allocation, or no start in it
/// holds the size and alignment the device answers.
pub const VIEW_RANGE: Refusal = Refusal::new("buffer-chunk-view-range");
/// `CreatePlacedResource` refused the view.
pub const VIEW_CREATE: Refusal = Refusal::new("buffer-chunk-view-create");
/// The device kept no private data for the view's lead.
pub const VIEW_LEAD: Refusal = Refusal::new("buffer-chunk-view-lead");
/// A lead the device does not answer for a live resource.
pub const LEAD_UNREAD: &str = "buffer-chunk-view-lead-unread";

/// The private data entry of a view's lead (one `u64`), this crate's own.
const LEAD_GUID: GUID = GUID::from_u128(0x6c1f_0f2a_93d4_4e7b_a85d_2e61_b7c0_4d19);

/// Whether this device ever made a view with a lead. Set before the first
/// one is published, so whoever holds its pointer sees it.
static LEADS: AtomicBool = AtomicBool::new(false);

/// The bytes of `resource` before the buffer the engine means by it: 0 for
/// everything but a view with a lead. For buffers; a texture has none.
#[inline]
pub fn lead_of(resource: &ID3D12Resource) -> Result<u64, &'static str> {
    if LEADS.load(Ordering::Relaxed) { stored_lead(resource) } else { Ok(0) }
}

fn stored_lead(resource: &ID3D12Resource) -> Result<u64, &'static str> {
    let mut lead = 0u64;
    let mut size = size_of::<u64>() as u32;
    // SAFETY: a live resource; the out buffer is a local of the size passed.
    match unsafe { resource.GetPrivateData(&LEAD_GUID, &mut size, Some(std::ptr::from_mut(&mut lead).cast())) } {
        Ok(()) if size as usize == size_of::<u64>() => Ok(lead),
        Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => Ok(0),
        _ => Err(LEAD_UNREAD),
    }
}

fn store_lead(resource: &ID3D12Resource, lead: u64) -> Result<(), Refusal> {
    // SAFETY: a live resource; the runtime copies the 8 bytes.
    unsafe { resource.SetPrivateData(&LEAD_GUID, size_of::<u64>() as u32, Some(std::ptr::from_ref(&lead).cast())) }
        .map_err(|_| VIEW_LEAD)?;
    LEADS.store(true, Ordering::Relaxed);
    Ok(())
}

/// Where a view is placed: the resource's heap offset and the lead.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placement {
    pub start: u64,
    pub lead: u64,
}

/// The unit a start moves back by for the device's size, where the alignment
/// is finer: the allocator's own for a buffer, so every source starts on it,
/// and the object keeps its place on every power of two an element can have.
const BACK_UNIT: u64 = 256;
/// The questions of one placement. A device that rounds sizes and alignments
/// to fixed units is settled in three.
const QUESTIONS: usize = 8;

/// The placement of `size` bytes at `offset` of a source allocation of
/// `room` bytes at `source_offset`: a multiple of the device's alignment at or
/// before the object, inside the source together with the size the device
/// takes. `ask` answers the device's (bytes, alignment) of a buffer of a
/// width. An object that fits where it lies asks once; any other starts
/// earlier and asks again for the longer buffer, until the answer holds for
/// it. The source is a buffer of the same device from its start to its end, so
/// a device whose size grows with the width always has such a start. Pure.
pub fn placement(
    (source_offset, room): (u64, u64),
    offset: u64,
    size: u64,
    mut ask: impl FnMut(u64) -> Result<(u64, u64), Refusal>,
) -> Result<Placement, Refusal> {
    if size == 0 {
        return Err(VIEW_SHAPE);
    }
    if offset.checked_add(size).is_none_or(|end| end > room) {
        return Err(VIEW_RANGE);
    }
    let end = source_offset.checked_add(room).ok_or(VIEW_RANGE)?;
    let at = source_offset + offset;
    let mut start = at;
    for _ in 0..QUESTIONS {
        let lead = at - start;
        let (bytes, alignment) = ask(size + lead)?;
        if !alignment.is_power_of_two() {
            return Err(VIEW_ALIGNMENT);
        }
        // The last start whose bytes end inside the source.
        let latest = end.checked_sub(bytes.max(size + lead)).ok_or(VIEW_RANGE)?;
        start = if start > latest {
            latest - latest % alignment.max(BACK_UNIT)
        } else if start % alignment != 0 {
            start - start % alignment
        } else {
            return Ok(Placement { start, lead });
        };
        if start < source_offset {
            return Err(VIEW_RANGE);
        }
    }
    Err(VIEW_ALIGNMENT)
}

/// The refused placement, in one line before the stop: the source's range in
/// its heap, the object's in the source, and the device's last answer.
#[cold]
#[inline(never)]
fn refused(why: Refusal, (heap_offset, room): (u64, u64), (offset, size): (u64, u64), asked: (u64, u64, u64), flags: i32) {
    let (width, bytes, alignment) = asked;
    tracing::error!(
        why = why.name(),
        heap_offset = format_args!("{heap_offset:#x}"),
        room = format_args!("{room:#x}"),
        offset = format_args!("{offset:#x}"),
        size = format_args!("{size:#x}"),
        asked_width = format_args!("{width:#x}"),
        answered_size = format_args!("{bytes:#x}"),
        answered_alignment = format_args!("{alignment:#x}"),
        flags = format_args!("{flags:#x}"),
        "buffer view of a chunk refused"
    );
}

/// Places a buffer for `plan` over `source`'s memory at byte `offset`.
pub fn view_of(allocator: &Arc<Allocator>, source: &HostBuffer, plan: &BufferPlan, offset: u64) -> Result<HostBuffer, Refusal> {
    if plan.purpose != Purpose::GpuOnly || source.purpose() != Purpose::GpuOnly {
        return Err(VIEW_PURPOSE);
    }
    if source.is_view() {
        return Err(VIEW_SOURCE);
    }
    let allocation = source.allocation().ok_or(VIEW_SOURCE)?;
    let mut flags = resource_flags(plan.flags);
    if allocator.tight_buffers() {
        flags |= RESOURCE_FLAG_USE_TIGHT_ALIGNMENT;
    }
    let device = allocator.device();
    let source_range = (allocation.offset(), allocation.size());
    // The last question and its answer, for a refusal: (width, bytes, alignment).
    let mut asked = (0, 0, 0);
    let placed = placement(source_range, offset, plan.size, |width| {
        let desc = buffer_desc(width, flags);
        // SAFETY: one initialised desc, read by value.
        let info = unsafe { device.GetResourceAllocationInfo(0, std::slice::from_ref(&desc)) };
        asked = (width, info.SizeInBytes, info.Alignment);
        if info.SizeInBytes == 0 || info.SizeInBytes == u64::MAX {
            return Err(VIEW_SHAPE);
        }
        Ok((info.SizeInBytes, info.Alignment))
    });
    let Placement { start, lead } = placed.inspect_err(|&why| refused(why, source_range, (offset, plan.size), asked, flags.0))?;
    let desc = buffer_desc(plan.size + lead, flags);
    let mut resource: Option<ID3D12Resource> = None;
    // SAFETY: `start` lies inside the source's live allocation of the heap and
    // is a multiple of the alignment the device answered for `desc`; `desc`
    // and the out slot outlive the call.
    let made = unsafe {
        device.CreatePlacedResource(allocation.heap(), start, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut resource as *mut Option<ID3D12Resource>)
    };
    let resource = made.ok().and(resource).ok_or(VIEW_CREATE)?;
    #[cfg(feature = "diagnostics")]
    crate::measure::debug_name::set(&resource, format_args!("buffer view of a chunk"));
    #[cfg(feature = "shader-capture")]
    crate::measure::capture::note_resource(&resource, Some((allocation.heap(), start)), Default::default(), 0);
    count!(BUFFER_CHUNK_VIEWS, plan.size);
    if lead != 0 {
        store_lead(&resource, lead)?;
        count!(BUFFER_CHUNK_VIEW_LEADS, lead);
    }
    Ok(HostBuffer::from_view(resource, allocation.heap().clone(), lead, allocator, plan))
}
