//! Slot `0xd0` `ResourceBarrier` on the one barrier model
//! ([`crate::texture::layout`]): a title texture never takes a legacy
//! barrier, so a translated transition of a texture is recorded as the
//! enhanced texture barrier between the layouts the enhanced-barrier
//! specification gives its two legacy states (no tracking: both are in the
//! record), a UAV barrier as a global UAV barrier, and only buffer
//! transitions and buffer aliasing stay legacy (a buffer has no layout, so
//! legacy and enhanced barriers mix on it freely). The kind of resource is
//! its own description (`GetDesc`, a field read); no table, no lookup.
//!
//! Facts: the console record is the desktop `D3D12_RESOURCE_BARRIER`
//! (`work.rs`); the state-to-layout rows are the one table's
//! ([`super::barrier_table`]).

use std::ffi::c_void;

use windows::core::Interface;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_ACCESS, D3D12_BARRIER_ACCESS_COMMON, D3D12_BARRIER_ACCESS_RAYTRACING_ACCELERATION_STRUCTURE_READ,
    D3D12_BARRIER_ACCESS_RAYTRACING_ACCELERATION_STRUCTURE_WRITE, D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
    D3D12_BARRIER_LAYOUT_COMMON, D3D12_BARRIER_SYNC,
    D3D12_BARRIER_SYNC_ALL, D3D12_BARRIER_SYNC_SPLIT, D3D12_GLOBAL_BARRIER, D3D12_RESOURCE_DIMENSION_BUFFER,
    D3D12_TEXTURE_BARRIER, D3D12_TEXTURE_BARRIER_FLAG_NONE, ID3D12Resource,
};

use crate::texture::layout;

/// `D3D12_RESOURCE_BARRIER_FLAG_BEGIN_ONLY` / `END_ONLY`.
const BEGIN_ONLY: u32 = 0x1;
const END_ONLY: u32 = 0x2;

// The legacy state rows live in the one table.
pub(super) use super::barrier_table::state_layout;

/// Whether `pointer` (a live native resource the title passed) is a texture.
pub(super) fn is_texture(pointer: usize) -> bool {
    let raw = pointer as *mut c_void;
    // SAFETY: the title's live native resource, borrowed for the call.
    match unsafe { ID3D12Resource::from_raw_borrowed(&raw) } {
        // SAFETY: a live resource; `GetDesc` reads its description.
        Some(resource) => unsafe { resource.GetDesc() }.Dimension != D3D12_RESOURCE_DIMENSION_BUFFER,
        None => false,
    }
}

/// The split halves as enhanced syncs: `BEGIN_ONLY` ends at `SPLIT`,
/// `END_ONLY` starts from it.
fn syncs(flags: u32) -> (D3D12_BARRIER_SYNC, D3D12_BARRIER_SYNC) {
    let before = if flags & END_ONLY != 0 { D3D12_BARRIER_SYNC_SPLIT } else { D3D12_BARRIER_SYNC_ALL };
    let after = if flags & BEGIN_ONLY != 0 { D3D12_BARRIER_SYNC_SPLIT } else { D3D12_BARRIER_SYNC_ALL };
    (before, after)
}

/// The enhanced texture barrier of a translated transition (`first` the
/// texture, `second` subresource and state before, `third` state after).
pub(super) fn texture_transition(
    flags: u32,
    first: usize,
    second: u64,
    third: u64,
) -> Result<D3D12_TEXTURE_BARRIER, &'static str> {
    let before = state_layout((second >> 32) as u32)?;
    let after = state_layout(third as u32)?;
    let subresource = second as u32;
    let range = if subresource == u32::MAX { layout::ALL } else { layout::one(subresource) };
    let raw = first as *mut c_void;
    // SAFETY: the title's live native resource, borrowed for the call.
    let resource = unsafe { ID3D12Resource::from_raw_borrowed(&raw) }.ok_or("barrier-resource-null")?;
    // A CPU-overwritten texture rests in `COMMON` whatever the engine names.
    let (before, after) = match crate::texture::common_rest::of(raw) {
        Some(engine) => {
            super::barrier_common::admitted([before.0 as u32, after.0 as u32], engine)?;
            (D3D12_BARRIER_LAYOUT_COMMON, D3D12_BARRIER_LAYOUT_COMMON)
        }
        None => (before, after),
    };
    let (sync_before, sync_after) = syncs(flags);
    Ok(D3D12_TEXTURE_BARRIER {
        SyncBefore: sync_before,
        SyncAfter: sync_after,
        AccessBefore: D3D12_BARRIER_ACCESS_COMMON,
        AccessAfter: D3D12_BARRIER_ACCESS_COMMON,
        ..layout::barrier(resource, before, after, range, D3D12_TEXTURE_BARRIER_FLAG_NONE)
    })
}

/// A UAV barrier as the global barrier the enhanced-barrier specification
/// equates it with ("UAV Barriers"): UAV accesses and those of ray tracing
/// structures, on both sides. The title orders its structure builds and their
/// readers with it, and an access left out is one a driver need not order. A
/// global barrier has no split halves, so those are refused.
pub(super) fn uav_global(flags: u32) -> Result<D3D12_GLOBAL_BARRIER, &'static str> {
    if flags & (BEGIN_ONLY | END_ONLY) != 0 {
        return Err("barrier-uav-split");
    }
    let access = D3D12_BARRIER_ACCESS(
        D3D12_BARRIER_ACCESS_UNORDERED_ACCESS.0
            | D3D12_BARRIER_ACCESS_RAYTRACING_ACCELERATION_STRUCTURE_READ.0
            | D3D12_BARRIER_ACCESS_RAYTRACING_ACCELERATION_STRUCTURE_WRITE.0,
    );
    Ok(D3D12_GLOBAL_BARRIER {
        SyncBefore: D3D12_BARRIER_SYNC_ALL,
        SyncAfter: D3D12_BARRIER_SYNC_ALL,
        AccessBefore: access,
        AccessAfter: access,
    })
}
