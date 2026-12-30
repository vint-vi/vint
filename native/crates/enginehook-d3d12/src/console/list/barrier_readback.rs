//! Texture barriers that name a texture with a readback child
//! (`crate::texture::readback`).
//!
//! The engine writes the texture (UAV dispatch: state 5 = layout
//! `UNORDERED_ACCESS`; or a render-target clear: layout `RENDER_TARGET`) and
//! then asks the read layout (state 1 = layout `SHADER_RESOURCE`); its encoder
//! defers that request into the barrier batch, which it flushes at the next
//! draw or dispatch, or at the latest before the list's `Close`. That barrier
//! names `LayoutBefore` and `LayoutAfter` itself, so nothing is guessed. A
//! barrier `W -> L1` that leaves a write layout `W` (UAV or render target) for
//! a non-write layout is recorded as:
//!
//! - texture `W -> COPY_SOURCE` (`S0 -> COPY`, `A0 -> COPY_SOURCE`, the
//!   title's range);
//! - `CopyTextureRegion` subresource 0 -> the child buffer at offset 0, the
//!   engine's row pitch;
//! - texture `COPY_SOURCE -> L1` (`COPY -> S1`, `COPY_SOURCE -> A1`).
//!
//! The copy is recorded on the list that ends the write, as a PC title does:
//! the direct list, or the async compute list (texture -> readback
//! `CopyTextureRegion` and the `COPY_SOURCE` layout are legal on a compute
//! queue). The list's submission stamps the copy with its queue's clock
//! (`crate::texture::readback::stamp_on`) and the gate waits that queue's
//! fence. Any other barrier on the texture is recorded as it is.
//!
//! A produced child (`readback::register_produced`: the pair and group
//! textures) is copied by its producers: a barrier that leaves the write
//! layout records the copy only while the UAV writer holds its write open
//! (`readback::writer_ends`: the barrier is that writer's own read-state
//! request); a barrier into a write layout opens nothing. Checked once in
//! [`check`](super::barrier_groups::check): a range holding subresource 0, no
//! `DISCARD`, and a latest-completed child (read against the direct queue
//! alone) only on a direct list (`barrier-readback-list`).

use crate::measure::gpu_events::own;
use super::barrier_groups::{ConsoleTexture, emit_textures, host_texture};
use crate::texture::readback::{self, Child};
use std::ffi::c_void;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_ACCESS_COPY_SOURCE, D3D12_BARRIER_LAYOUT_COPY_SOURCE, D3D12_BARRIER_SYNC_COPY, D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    D3D12_SUBRESOURCE_FOOTPRINT, D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, ID3D12GraphicsCommandList7,
    ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

// Whether the layout is one the engine writes the texture in (the one
// table's row).
use super::barrier_table::is_write as writes;

/// Whether a barrier ends a write: it leaves a write layout for a layout that
/// is not one.
#[inline]
pub(super) fn ends_write(layout: [u32; 2]) -> bool {
    writes(layout[0]) && !writes(layout[1])
}

/// Whether `range` holds subresource 0 of a one-mip, one-slice texture.
#[inline]
pub(super) fn holds_first(range: [u32; 6]) -> bool {
    let [first, mips, slice, slices, plane, planes] = range;
    if mips == 0 {
        first == u32::MAX || first == 0
    } else {
        first == 0 && slice == 0 && slices >= 1 && plane == 0 && planes >= 1
    }
}

pub(super) fn borrowed(resource: *mut c_void) -> std::mem::ManuallyDrop<Option<ID3D12Resource>> {
    // SAFETY: a live booked resource, borrowed for the call without a
    // reference count change (`ManuallyDrop` field of the location).
    unsafe { std::mem::transmute::<*mut c_void, std::mem::ManuallyDrop<Option<ID3D12Resource>>>(resource) }
}

/// The copy of `texture`'s subresource 0 into `child`'s buffer.
pub(super) fn copy_locations(texture: *mut c_void, child: &Child) -> [D3D12_TEXTURE_COPY_LOCATION; 2] {
    let dst = D3D12_TEXTURE_COPY_LOCATION {
        pResource: borrowed(child.buffer),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                // 0, or the latest-completed child's next target.
                Offset: child.offset,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: DXGI_FORMAT(child.format as i32),
                    Width: child.width,
                    Height: child.height,
                    Depth: 1,
                    RowPitch: child.row_pitch,
                },
            },
        },
    };
    let src = D3D12_TEXTURE_COPY_LOCATION {
        pResource: borrowed(texture),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
    };
    [dst, src]
}

/// Records one checked barrier that names a texture with a readback child
/// (`at` in the table) on console list `list` (recording `generation`).
/// Answers whether it recorded the copy (the barrier ended a write): the
/// caller notes the entry for the list's submission. `direct`: the list is a
/// direct list (the GPU time span is taken there only: its ticks are the
/// direct queue's).
pub(super) fn record(
    host: &ID3D12GraphicsCommandList7,
    title: &ConsoleTexture,
    at: usize,
    child: Child,
    list: usize,
    generation: u64,
    direct: bool,
) -> bool {
    let b = host_texture(title);
    #[cfg(feature = "diagnostics")]
    readback::trace::barrier(at, b.layout, list, generation, direct);
    if !ends_write(b.layout) || !readback::writer_ends(at) {
        #[cfg(feature = "diagnostics")]
        if writes(b.layout[1]) && readback::is_produced(at) {
            readback::trace::into_write(at, b.layout);
        }
        emit_textures(host, std::slice::from_ref(&b));
        return false;
    }
    enginehook_telemetry::count!(super::READBACK_COPIES);
    let _event = own::scope(host, &own::READBACK);
    let span = direct.then(|| crate::measure::gpu_time::span_begin(host, crate::measure::gpu_time::SpanKind::ReadbackCopy));
    let (copy, source, source_access) = (
        D3D12_BARRIER_SYNC_COPY.0 as u32,
        D3D12_BARRIER_LAYOUT_COPY_SOURCE.0 as u32,
        D3D12_BARRIER_ACCESS_COPY_SOURCE.0 as u32,
    );
    let to_copy = ConsoleTexture {
        sync: [b.sync[0], copy],
        access: [b.access[0], source_access],
        layout: [b.layout[0], source],
        flags: 0,
        ..b
    };
    emit_textures(host, std::slice::from_ref(&to_copy));
    let [dst, src] = copy_locations(b.resource, &child);
    // SAFETY: live booked resources; the texture is in COPY_SOURCE, the
    // readback buffer is a copy destination by its heap.
    unsafe { host.CopyTextureRegion(&dst, 0, 0, 0, &src, None) };
    let back = ConsoleTexture {
        sync: [copy, b.sync[1]],
        access: [source_access, b.access[1]],
        layout: [source, b.layout[1]],
        flags: 0,
        ..b
    };
    emit_textures(host, std::slice::from_ref(&back));
    if let Some(span) = span {
        span.end(host);
    }
    readback::recorded_target(at, child.offset, list, generation);
    true
}
