//! Streamed textures that hold only their resident mips.
//!
//! The engine decides per streamed texture which mips are resident (its
//! residency state); at each transition the adapter books a texture holding
//! only the chain from mip `top` on ([`chain_plan`]) and copies the mips the
//! old texture already holds and the new one keeps ([`copy_mips`]) GPU to
//! GPU on the uploader's timeline. The old texture is released to the book
//! once the engine's view names the new one.
//!
//! A mip has the same extent in the whole chain and in the chain from `top`
//! (both shift the top extent down with a floor), so a retained mip is one
//! whole-subresource `CopyTextureRegion` and a stream upload lands with the
//! whole chain's footprints ([`super::stored::ChainSource::upload_at`]).
//! Every streamed texture rests in `COMMON`: the copy changes no layout
//! (`layout::copy_layout`), so engine lists that sample the source on any
//! queue meanwhile see no layout move.

use enginehook_contract::plan::{Dimension, TexturePlan};
use enginehook_contract::refusal::Refusal;
use enginehook_telemetry::{count, counters};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_ACCESS_COPY_SOURCE, D3D12_BARRIER_LAYOUT_COMMON, D3D12_BARRIER_SYNC_COPY, D3D12_RESOURCE_DIMENSION_TEXTURE3D,
    D3D12_TEXTURE_BARRIER, D3D12_TEXTURE_BARRIER_FLAG_NONE, ID3D12GraphicsCommandList7,
};
use windows::core::Interface;

use super::{HostTexture, TextureRefusal, copy_location, layout};
use crate::resource::upload::{Region, Uploader};

counters! {
    pub RESIDENCY_COPIES = "texture-residency/copies";
    // Subresources copied from a replaced texture into its successor.
    pub RESIDENCY_COPY_SUBRESOURCES = "texture-residency/copy-subresources";
}

/// The chain from `top` is not a texture D3D12 can create from this plan
/// (`top` at or past the last mip, or a 1D chain).
pub const CHAIN_SHAPE: Refusal = Refusal::new("texture-residency-chain-shape");
/// The retained-mip copy names mips one of the two textures does not hold,
/// textures of different slice counts, or a texture not resting in `COMMON`.
pub const COPY_SHAPE: Refusal = Refusal::new("texture-residency-copy");

/// The plan of the texture holding `plan`'s chain from mip `top` on: the
/// extent shifted by `top` (floor, at least 1; a volume's depth too, an
/// array keeps its slices) and `mips - top` mips. `top` 0 is `plan` itself.
/// Whether the shifted extent is legal for a block format is the caller's
/// decision (it picks `top`, `texture-residency` in the adapter); the D3D12
/// create refuses an illegal one by name.
pub fn chain_plan(plan: &TexturePlan, top: u32) -> Result<TexturePlan, Refusal> {
    if top == 0 {
        return Ok(*plan);
    }
    let s = plan.shape;
    if top >= u32::from(s.mips) || s.dimension == Dimension::Texture1D || s.samples != 1 {
        return Err(CHAIN_SHAPE);
    }
    let shift = |v: u32| (v >> top).max(1);
    let mut out = *plan;
    out.shape.width = shift(s.width);
    out.shape.height = shift(s.height);
    if s.dimension == Dimension::Texture3D {
        out.shape.depth_or_array = (s.depth_or_array >> top).max(1);
    }
    out.shape.mips = s.mips - top as u16;
    Ok(out)
}

/// One texture's side of a retained-mip copy: the texture and the mip of the
/// whole chain its subresource 0 holds.
#[derive(Clone, Copy)]
pub struct Side<'a> {
    pub host: &'a HostTexture,
    pub top: u32,
}

impl Side<'_> {
    fn mips(&self) -> u32 {
        u32::from(self.host.desc().MipLevels)
    }

    fn slices(&self) -> u32 {
        if self.host.desc().Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D { 1 } else { u32::from(self.host.desc().DepthOrArraySize) }
    }
}

/// The subresource pairs `(from, to)` of whole-chain mips `first..first +
/// count` in every slice, after the shape checks (pure).
pub fn copy_pairs(from: (u32, u32, u32), to: (u32, u32, u32), first: u32, count: u32) -> Result<Vec<(u32, u32)>, Refusal> {
    let ((from_top, from_mips, slices), (to_top, to_mips, to_slices)) = (from, to);
    let end = first.checked_add(count).ok_or(COPY_SHAPE)?;
    // Both chains end at the same last mip, and both hold the range.
    if count == 0
        || slices != to_slices
        || from_top + from_mips != to_top + to_mips
        || first < from_top
        || first < to_top
        || end > from_top + from_mips
    {
        return Err(COPY_SHAPE);
    }
    let mut pairs = Vec::with_capacity((count * slices) as usize);
    for slice in 0..slices {
        for mip in first..end {
            pairs.push((slice * from_mips + mip - from_top, slice * to_mips + mip - to_top));
        }
    }
    Ok(pairs)
}

/// Records the copy of whole-chain mips `first..first + count` (every slice)
/// from `from` into `to` on the uploader's timeline and answers its fence
/// value. A stored load on its way into the mips it reads or writes keeps the
/// copy on the CPU until it landed (`resource::loads`); an upload recorded into `from` or `to` earlier is ordered before it (the
/// lease names both). `to` is given content (its later uploads are overwrites of the
/// subresources they name only). Never waits on the CPU.
pub fn copy_mips(uploader: &Uploader, from: Side<'_>, to: Side<'_>, first: u32, count: u32) -> Result<u64, Refusal> {
    let common = D3D12_BARRIER_LAYOUT_COMMON;
    if from.host.layout() != common || to.host.layout() != common {
        return Err(COPY_SHAPE);
    }
    let pairs = copy_pairs((from.top, from.mips(), from.slices()), (to.top, to.mips(), to.slices()), first, count)?;
    let source = from.host.resource();
    let destination = to.host.resource();
    // Both sides rest in COMMON; neither GPU-written: the copy queue, no
    // texture barrier.
    let engine = if super::upload_route(from.host) == crate::resource::upload::Engine::Copy
        && super::upload_route(to.host) == crate::resource::upload::Engine::Copy
    {
        crate::resource::upload::Engine::Copy
    } else {
        crate::resource::upload::Engine::Direct
    };
    let lease = uploader
        .lease_for(source, Region::mips(first - from.top, count, from.slices()), crate::resource::upload::Class::Streamed)
        .reads()
        .orders(destination, Region::mips(first - to.top, count, to.slices()))
        .on(engine);
    let record = |list: &crate::resource::upload::UploadList<'_>| -> Result<Option<crate::resource::upload::Scratch>, Refusal> {
        // Every check before the first list call.
        let list7: ID3D12GraphicsCommandList7 = list.raw().cast().map_err(|_| TextureRefusal::EnhancedBarriers.refusal())?;
        let copy_queue = super::copy_queue_record(list);
        let start = to.host.has_content().then_some(common);
        let mut before = Vec::with_capacity(pairs.len() * 2);
        let mut after = Vec::with_capacity(pairs.len() * 2);
        for &(src, dst) in &pairs {
            let range = layout::one(src);
            before.push(D3D12_TEXTURE_BARRIER {
                SyncAfter: D3D12_BARRIER_SYNC_COPY,
                AccessAfter: D3D12_BARRIER_ACCESS_COPY_SOURCE,
                ..layout::barrier(source, common, common, range, D3D12_TEXTURE_BARRIER_FLAG_NONE)
            });
            after.push(D3D12_TEXTURE_BARRIER {
                SyncBefore: D3D12_BARRIER_SYNC_COPY,
                AccessBefore: D3D12_BARRIER_ACCESS_COPY_SOURCE,
                ..layout::barrier(source, common, common, range, D3D12_TEXTURE_BARRIER_FLAG_NONE)
            });
            before.push(layout::to_copy(destination, start, common, layout::one(dst)));
            after.push(layout::from_copy(destination, common, common, layout::one(dst)));
        }
        if !copy_queue {
            layout::record(&list7, &before);
        }
        for &(src, dst) in &pairs {
            let at = copy_location(destination, None, dst);
            let from_at = copy_location(source, None, src);
            // SAFETY: both resources outlive the recording (the book holds
            // them; the source's retirement waits this copy, `copy_read`);
            // equal extents per mip (module note). The locations borrow the
            // COM pointers and are never dropped.
            unsafe { list.raw().CopyTextureRegion(&at, 0, 0, 0, &from_at, None) };
        }
        if !copy_queue {
            layout::record(&list7, &after);
        }
        to.host.set_content();
        Ok(None)
    };
    let fence = uploader.record_live(lease, || to.host.has_content(), record)?;
    count!(RESIDENCY_COPIES);
    count!(RESIDENCY_COPY_SUBRESOURCES, pairs.len() as u64);
    Ok(fence)
}
