//! One copy of a resident static texture's first slice, every mip, into a
//! CPU-readable buffer, at the engine decision that states the CPU reads that
//! texture's texels.
//!
//! The texture stays GPU-only in VRAM; the destination is a booked
//! `Purpose::Readback` buffer (READBACK heap: CPU-readable, one GPU write)
//! whose rows have the pitch the engine's own address computer describes
//! (a linear layout, given by the caller). The copy is recorded once in the
//! uploader's batch, behind every copy that gave the texture its content (the
//! uploads of a resource run in record order, and a load still on its way keeps
//! the copy on the CPU: `resource::loads`). The copy
//! only reads the texture; one resting in `COMMON` is read in `COMMON` (no
//! layout move beside engine lists that sample it).
//! The caller waits the returned value once; nothing is copied again.
//!
//! Refused by name: a texture no upload or load gave content
//! (`texture-cpu-copy-no-content`: there is nothing to read yet), one the GPU
//! writes on the engine queues (`texture-cpu-copy-gpu-written`: a static copy
//! would go stale; that is a readback child's job), a multisampled texture or
//! rows that are not the mip's own (`texture-cpu-copy-shape`), and a row pitch
//! the copy engine cannot write or that is narrower than a row
//! (`texture-cpu-copy-pitch`).

use enginehook_contract::refusal::Refusal;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_LAYOUT_COPY_SOURCE, D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_TEXTURE_BARRIER_FLAG_NONE,
    D3D12_TEXTURE_DATA_PITCH_ALIGNMENT, D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT, ID3D12Device, ID3D12Resource,
};

use super::{HostTexture, copy_location, layout, record_texture_barriers};
use crate::resource::upload::Uploader;

/// No upload or load gave the texture content.
pub const NO_CONTENT: Refusal = Refusal::new("texture-cpu-copy-no-content");
/// The GPU writes the texture on the engine queues.
pub const GPU_WRITTEN: Refusal = Refusal::new("texture-cpu-copy-gpu-written");
/// A multisampled texture, or rows that are not the mip's own.
pub const SHAPE: Refusal = Refusal::new("texture-cpu-copy-shape");
/// A row pitch the copy engine cannot write, or narrower than a row.
pub const PITCH: Refusal = Refusal::new("texture-cpu-copy-pitch");

/// Where one mip of slice 0 lands in the destination: its rows (block rows
/// for a compressed format) at `pitch` bytes, a volume's slices following at
/// `pitch * rows`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MipRows {
    pub offset: u64,
    pub pitch: u32,
    pub rows: u32,
    pub depth: u32,
}

impl MipRows {
    /// The first byte past this mip.
    pub fn end(&self) -> u64 {
        self.offset + u64::from(self.pitch) * u64::from(self.rows) * u64::from(self.depth)
    }

    /// The offset the mip after this one may start at.
    pub fn next_offset(&self) -> u64 {
        self.end().next_multiple_of(u64::from(D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT))
    }
}

/// The footprints of `mips` (mip 0 first) in `host`, checked against the
/// device's own rows of each subresource.
pub fn footprints(device: &ID3D12Device, host: &HostTexture, mips: &[MipRows]) -> Result<Vec<D3D12_PLACED_SUBRESOURCE_FOOTPRINT>, Refusal> {
    let desc = host.desc();
    if desc.SampleDesc.Count != 1 || mips.is_empty() || mips.len() > usize::from(desc.MipLevels) {
        return Err(SHAPE);
    }
    (0u32..)
        .zip(mips)
        .map(|(subresource, mip)| {
            let mut placed = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
            let (mut rows, mut row_bytes) = (0u32, 0u64);
            // SAFETY: out pointers for one subresource of a valid description.
            unsafe {
                device.GetCopyableFootprints(desc, subresource, 1, 0, Some(&mut placed), Some(&mut rows), Some(&mut row_bytes), None);
            }
            if (rows, placed.Footprint.Depth) != (mip.rows, mip.depth) {
                return Err(SHAPE);
            }
            pitch_fits(mip.pitch, row_bytes)?;
            placed.Offset = mip.offset;
            placed.Footprint.RowPitch = mip.pitch;
            Ok(placed)
        })
        .collect()
}

/// The copy engine writes rows at a multiple of 256 bytes, and a row must fit.
pub fn pitch_fits(row_pitch: u32, row_bytes: u64) -> Result<(), Refusal> {
    if row_pitch == 0 || row_pitch % D3D12_TEXTURE_DATA_PITCH_ALIGNMENT != 0 || u64::from(row_pitch) < row_bytes {
        return Err(PITCH);
    }
    Ok(())
}

/// Records the copy of the mips of `host` into `dst` at `placed` and
/// answers the batch value that proves it. Never waits.
pub fn record(uploader: &Uploader, host: &HostTexture, dst: &ID3D12Resource, placed: &[D3D12_PLACED_SUBRESOURCE_FOOTPRINT]) -> Result<u64, Refusal> {
    if host.gpu_written() {
        return Err(GPU_WRITTEN);
    }
    if !host.has_content() {
        return Err(NO_CONTENT);
    }
    let texture = host.resource();
    let rest = host.layout();
    // A texture resting in COMMON is read in COMMON (it admits
    // COPY_SOURCE): no layout move beside engine lists that sample it.
    let source = layout::copy_layout(rest, D3D12_BARRIER_LAYOUT_COPY_SOURCE);
    if source != rest {
        enginehook_telemetry::count!(super::TEXTURE_OVERWRITE_RELAYOUT);
    }
    let to_source = [layout::barrier(texture, rest, source, layout::ALL, D3D12_TEXTURE_BARRIER_FLAG_NONE)];
    let back = [layout::barrier(texture, source, rest, layout::ALL, D3D12_TEXTURE_BARRIER_FLAG_NONE)];
    let record = |list: &crate::resource::upload::UploadList<'_>| {
        // A copy-queue read-out (COMMON rest, never GPU-written) takes no
        // texture barrier.
        let copy_queue = super::copy_queue_record(list);
        if !copy_queue {
            super::check_upload_barriers(list, &back)?;
            record_texture_barriers(list, &to_source)?;
        }
        for (subresource, placed) in (0u32..).zip(placed) {
            let to = copy_location(dst, Some(*placed), 0);
            let from = copy_location(texture, None, subresource);
            // SAFETY: both resources outlive the recording (the book holds
            // the texture and the destination until the batch fence); the
            // footprint was produced for this texture's description.
            unsafe { list.raw().CopyTextureRegion(&to, 0, 0, 0, &from, None) };
        }
        if !copy_queue {
            record_texture_barriers(list, &back)?;
        }
        Ok(None)
    };
    // Named as a write although it reads the texture: two read-outs into the
    // one destination (which no lease names) then keep their order.
    let lease = uploader.lease_for(texture, host.region(0, placed.len() as u32), crate::resource::upload::Class::Streamed).on(super::upload_route(host));
    uploader.record_overwrite(lease, record)
}
