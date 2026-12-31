//! Textures as DirectStorage destinations:
//! the converted image a cache entry stores, and the checks a stored load
//! passes before DirectStorage writes the subresources.
//!
//! The converted image of subresources `first..first + count` is exactly the
//! `GetCopyableFootprints(desc, first, count, 0)` layout: the bytes
//! `DSTORAGE_REQUEST_DESTINATION_MULTIPLE_SUBRESOURCES_RANGE` expects after
//! decompression. Converted modes produce it once during preparation.
//! Direct produces the same layout in the worker's upload memory.

use enginehook_contract::plan::{Decode, Purpose, TexturePlan};
use enginehook_contract::refusal::Refusal;
use enginehook_contract::texture::Layout;
use enginehook_telemetry::{count, timed};
use windows::Win32::Graphics::Direct3D12::{D3D12_BARRIER_LAYOUT_COMMON, D3D12_PLACED_SUBRESOURCE_FOOTPRINT, ID3D12Device};

use super::{HostTexture, TextureRefusal, chain_subresource, console_chain_layout, copyable, detile, record_copies, texture_desc};
use crate::resource::stage::PLACEMENT_ALIGNMENT;
use crate::resource::upload::Uploader;

/// A stored load into a texture that is not created in `COMMON`:
/// DirectStorage writes only subresources in `D3D12_RESOURCE_STATE_COMMON`
/// (`dstorage.h`, `DSTORAGE_DESTINATION_MULTIPLE_SUBRESOURCES`).
pub const NOT_COMMON: Refusal = Refusal::new("storage-texture-not-common");
/// A stored load into a texture that is not GPU-only.
pub const PURPOSE: Refusal = Refusal::new("storage-texture-purpose");

/// VINT, 2026-12-31. The DirectStorage output span before the worker
/// receives any source bytes. Volume depth does not add subresources.
pub fn footprint_len(device: &ID3D12Device, plan: &TexturePlan, first: u32, count: u32) -> Result<u32, Refusal> {
    let desc = texture_desc(plan)?;
    let slices = if plan.shape.dimension == enginehook_contract::plan::Dimension::Texture3D { 1 } else { u32::from(desc.DepthOrArraySize) };
    if count == 0 || first.checked_add(count).is_none_or(|n| n > u32::from(desc.MipLevels) * slices) {
        return Err(TextureRefusal::Subresources.refusal());
    }
    let mut span = 0u64;
    // SAFETY: only the total is requested; the device writes one u64.
    unsafe { device.GetCopyableFootprints(&desc, first, count, 0, None, None, None, Some(&mut span)) };
    u32::try_from(span).ok().filter(|&n| n != 0).ok_or(TextureRefusal::Footprint.refusal())
}

/// The converted image of `first..first + count` from the console image
/// `bytes` (the plan's `Decode::Detile` source), in the copyable-footprint
/// layout at base offset 0. `Decode::None` sources are tight rows and need
/// no conversion: refused here, a later contract may store them as is.
/// `bytes` is the console image of the chain from mip `top` on
/// ([`console_chain_layout`]), 0 for the whole chain.
pub fn converted_image(device: &ID3D12Device, plan: &TexturePlan, bytes: &[u8], top: u32, first: u32, count: u32) -> Result<Vec<u8>, Refusal> {
    let mut image = Vec::new();
    ChainSource::new(plan, bytes, top)?.convert(device, first, count, &mut image)?;
    Ok(image)
}

/// The console image of one streamed upgrade (the chain from mip `top` on),
/// its layout decoded **once** for every range the upgrade writes (a cube's
/// six faces share it). Each range is detiled once: in play straight into the
/// upload staging ([`Self::upload_at`]), in `enginehook prewarm` into the
/// converted-asset image the store keeps ([`Self::convert`]). Both walk the
/// same placements over the same footprints; play never converts for the
/// store.
pub struct ChainSource<'a> {
    plan: TexturePlan,
    layout: Layout,
    bytes: &'a [u8],
    top: u32,
}

impl<'a> ChainSource<'a> {
    /// `bytes` is exactly the console image of `plan`'s chain from `top`.
    pub fn new(plan: &TexturePlan, bytes: &'a [u8], top: u32) -> Result<Self, Refusal> {
        let Decode::Detile { .. } = plan.decode else {
            return Err(TextureRefusal::DetileShape.refusal());
        };
        let layout = console_chain_layout(plan, top)?;
        if layout.size != bytes.len() as u64 {
            return Err(TextureRefusal::SourceSize.refusal());
        }
        Ok(Self { plan: *plan, layout, bytes, top })
    }

    /// The range check of a partial write: whole subresources of one slice
    /// at or below `top`, or every subresource of the whole chain.
    fn admit_range(&self, subresources: u32, first: u32, count: u32) -> Result<(), Refusal> {
        self.admit_into(subresources, 0, first, count)
    }

    /// [`Self::admit_range`] into a texture that holds the chain from mip
    /// `host_top` on: the range also starts at or below `host_top` (a
    /// destination without mips above `host_top` takes no whole-chain write).
    fn admit_into(&self, subresources: u32, host_top: u32, first: u32, count: u32) -> Result<(), Refusal> {
        if count == 0 || first.checked_add(count).is_none_or(|end| end > subresources) {
            return Err(TextureRefusal::Subresources.refusal());
        }
        let mips = u32::from(self.plan.shape.mips);
        let top = self.top.max(host_top);
        let whole = top == 0 && first == 0 && count == subresources;
        if !whole && (mips == 0 || first % mips < top || first % mips + count > mips) {
            return Err(TextureRefusal::DetileShape.refusal());
        }
        Ok(())
    }

    /// Subresources of the plan's whole chain (3D: one slice).
    fn chain_subresources(&self) -> u32 {
        let s = self.plan.shape;
        let slices = if s.dimension == enginehook_contract::plan::Dimension::Texture3D { 1 } else { u32::from(s.depth_or_array) };
        u32::from(s.mips) * slices
    }

    /// Detiles host subresources `first..` at `footprints` into `out`.
    fn detile(&self, first: u32, footprints: &[D3D12_PLACED_SUBRESOURCE_FOOTPRINT], rows: &[u32], row_bytes: &[u64], out: &mut [u8]) -> Result<(), Refusal> {
        let first = chain_subresource(&self.plan, self.top, first);
        let placements = detile::placements(&self.layout, first, footprints, rows, row_bytes)?;
        timed!(super::TEXTURE_DETILE);
        count!(super::TEXTURE_DETILE_BYTES, self.bytes.len());
        super::detile_pool::detile_placed(&self.layout, self.bytes, first, footprints.len() as u32, out, &placements)
    }

    /// The converted image of `first..first + count` into `image` (resized
    /// to the copyable-footprint span; its earlier capacity is reused, the
    /// padding between rows is zero so the stored bytes are deterministic).
    /// The same admission as an upload ([`Self::upload_at`]): what play
    /// would refuse is never stored either.
    pub fn convert(&self, device: &ID3D12Device, first: u32, count: u32, image: &mut Vec<u8>) -> Result<(), Refusal> {
        self.convert_with(device, first, count, move |span| {
            image.clear();
            enginehook_telemetry::zeroed!(CONVERTED_IMAGE, span, image.resize(span, 0));
            Ok(image)
        })
    }

    /// Detile directly into a DirectStorage output. Preserve the converted
    /// store's zero padding without reading write-combined upload memory.
    pub fn convert_into(&self, device: &ID3D12Device, first: u32, count: u32, image: &mut [u8]) -> Result<(), Refusal> {
        self.convert_with(device, first, count, move |span| {
            if image.len() != span { return Err(TextureRefusal::Footprint.refusal()); }
            image.fill(0);
            Ok(image)
        })
    }

    fn convert_with<'b>(&self, device: &ID3D12Device, first: u32, count: u32, destination: impl FnOnce(usize) -> Result<&'b mut [u8], Refusal>) -> Result<(), Refusal> {
        self.admit_upload()?;
        let desc = texture_desc(&self.plan)?;
        self.admit_range(self.chain_subresources(), first, count)?;
        let (footprints, rows, row_bytes, span) = copyable(device, &desc, first, count)?;
        let span = usize::try_from(span).map_err(|_| TextureRefusal::Footprint.refusal())?;
        self.detile(first, &footprints, &rows, &row_bytes, destination(span)?)
    }

    /// What an upload of this source requires: a GPU-only, single-sample
    /// texture that is not a depth target.
    fn admit_upload(&self) -> Result<(), Refusal> {
        if self.plan.purpose != Purpose::GpuOnly {
            return Err(PURPOSE);
        }
        if self.plan.shape.samples != 1 {
            return Err(TextureRefusal::MsaaUpload.refusal());
        }
        if self.plan.flags.depth_stencil {
            return Err(TextureRefusal::GpuWritten.refusal());
        }
        Ok(())
    }

    /// Uploads `first..first + count` into `host` and answers the copy fence:
    /// detiled straight into the staging. Never waits on the GPU.
    pub fn upload(&self, uploader: &Uploader, host: &HostTexture, first: u32, count: u32) -> Result<u64, Refusal> {
        self.upload_at(uploader, host, 0, first, count)
    }

    /// [`Self::upload`] into a texture that holds only the chain from mip
    /// `host_top` on (`residency::chain_plan` of this plan): `first` still
    /// names the whole chain's subresource (`mip + slice * mips`, as the
    /// source image and the converted-asset cache do); the copy lands at the
    /// host's own subresource (`mip - host_top + slice * (mips - host_top)`).
    /// A mip keeps its extent in both chains, so the footprints (and the
    /// converted image [`Self::convert`] makes of the range) are the same as
    /// for a whole-chain texture.
    pub fn upload_at(&self, uploader: &Uploader, host: &HostTexture, host_top: u32, first: u32, count: u32) -> Result<u64, Refusal> {
        self.admit_upload()?;
        self.admit_into(self.chain_subresources(), host_top, first, count)?;
        let host_first = chain_subresource(&self.plan, host_top, first);
        if host_first.checked_add(count).is_none_or(|end| end > host.subresources()) {
            return Err(TextureRefusal::Subresources.refusal());
        }
        let (footprints, rows, row_bytes, span) = copyable(uploader.device(), host.desc(), host_first, count)?;
        let mut lease = uploader.lease_for(host.resource(), host.region(host_first, count), crate::resource::upload::Class::Visible).on(super::upload_route(host));
        let mut stage = lease.alloc(span, PLACEMENT_ALIGNMENT).map_err(|_| TextureRefusal::Staging.refusal())?;
        self.detile(first, &footprints, &rows, &row_bytes, stage.bytes_mut())?;
        let record = |list: &crate::resource::upload::UploadList<'_>| record_copies(list, host, &stage, host_first, &footprints);
        uploader.record_live(lease, || host.has_content(), record)
    }
}

/// The checks of a stored load into `host` (before any DirectStorage call):
/// a GPU-only, single-sample texture the engine never writes, created in
/// `COMMON`, and a subresource range inside it.
pub fn admit(host: &HostTexture, plan: &TexturePlan, first: u32, count: u32) -> Result<(), Refusal> {
    if plan.purpose != Purpose::GpuOnly {
        return Err(PURPOSE);
    }
    if plan.shape.samples != 1 {
        return Err(TextureRefusal::MsaaUpload.refusal());
    }
    if host.gpu_written() {
        return Err(TextureRefusal::GpuWritten.refusal());
    }
    if host.layout() != D3D12_BARRIER_LAYOUT_COMMON {
        return Err(NOT_COMMON);
    }
    if count == 0 || first.checked_add(count).is_none_or(|end| end > host.subresources()) {
        return Err(TextureRefusal::Subresources.refusal());
    }
    Ok(())
}

/// The load was submitted: the texture holds content, so a later upload
/// starts from its created layout, never from `UNDEFINED` (which would
/// discard what the load wrote). That upload stays on the CPU until the load
/// landed (`resource::loads`).
pub fn loaded(host: &HostTexture) {
    host.set_content();
}

#[cfg(test)]
#[path = "tests_stored.rs"]
mod tests;
