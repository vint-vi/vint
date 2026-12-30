//! The console-image load from a GPU buffer: the texture's console bytes
//! already lie in VRAM (a class-B chunk buffer DirectStorage decompressed), so
//! the detile runs on the GPU: one compute dispatch per subresource writes
//! the copy engine's footprint image into a scratch buffer
//! (`shaders/detile.hlsl`, the contract's walk [`DetileParams::address`]),
//! then one `CopyTextureRegion` per subresource lands it in the texture.
//!
//! Same refusals and footprints as the CPU load ([`super::upload_texture`]):
//! a whole resource, a non-XOR console layout whose every subresource has
//! [`DetileParams`], footprints checked by [`super::detile::placements`].
//! The record runs on the direct queue (a dispatch), after every
//! pending load into the source buffer (`lease_for(source)`: the uploader
//! joins the DirectStorage proof of that buffer first).

use std::sync::{Mutex, PoisonError};

use enginehook_contract::plan::{Decode, TexturePlan};
use enginehook_contract::refusal::Refusal;
use enginehook_contract::texture::{DetileParams, Layout};
use enginehook_telemetry::{count, counters};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_ACCESS_COPY_SOURCE, D3D12_BARRIER_ACCESS_UNORDERED_ACCESS, D3D12_BARRIER_GROUP, D3D12_BARRIER_GROUP_0,
    D3D12_BARRIER_SYNC_COMPUTE_SHADING, D3D12_BARRIER_SYNC_COPY, D3D12_BARRIER_TYPE_BUFFER, D3D12_BUFFER_BARRIER,
    D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_SHADER_BYTECODE, ID3D12Device, ID3D12GraphicsCommandList7, ID3D12PipelineState,
    ID3D12Resource, ID3D12RootSignature,
};
use windows::core::Interface;

use super::{HostTexture, TextureRefusal, console_layout, copy_location, copyable, detile, upload_barriers};
use crate::resource::alloc::Allocator;
use crate::resource::stage::PLACEMENT_ALIGNMENT;
use crate::resource::upload::{Engine, Region, Scratch, UploadList, Uploader};

counters! {
    pub GPU_DETILES = "texture/gpu-detiles";
    pub GPU_DETILE_BYTES = "texture/gpu-detile-bytes";
}

/// The compiled shader (`build.rs`, root signature kept in the container).
static DXIL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/detile.dxil"));

/// The shader's root constants (`Params` in `shaders/detile.hlsl`).
pub const CONSTANTS: usize = 20;
/// Threads per group along the row (`numthreads(64, 1, 1)`).
const GROUP: u32 = 64;

/// The root signature or the pipeline could not be created.
pub const PIPELINE: Refusal = Refusal::new("texture-gpu-detile-pipeline");
/// A subresource of the layout has no GPU walk ([`Layout::detile_params`]
/// is `None`: unaddressable, or a console image past 2 GiB).
pub const UNADDRESSABLE: Refusal = Refusal::new("texture-gpu-detile-unaddressable");
/// The source range is outside the source buffer, or shorter than the
/// layout's console image.
pub const SOURCE_RANGE: Refusal = Refusal::new("texture-gpu-detile-source-range");
/// The scratch footprint buffer could not be placed.
pub const SCRATCH: Refusal = Refusal::new("texture-gpu-detile-scratch");

#[derive(Clone)]
struct Pipeline {
    device: usize,
    root: ID3D12RootSignature,
    state: ID3D12PipelineState,
}

// SAFETY: D3D12 root signatures and pipeline states are free-threaded.
unsafe impl Send for Pipeline {}

/// The pipeline of the device last asked for (the product has one device;
/// a test's new device recreates it).
static PIPELINES: Mutex<Option<Pipeline>> = Mutex::new(None);

fn pipeline(device: &ID3D12Device) -> Result<Pipeline, Refusal> {
    let mut held = PIPELINES.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(p) = held.as_ref()
        && p.device == device.as_raw() as usize
    {
        return Ok(p.clone());
    }
    // SAFETY: the blob carries its RTS0 part (`[RootSignature]`).
    let root: ID3D12RootSignature = unsafe { device.CreateRootSignature(0, DXIL) }.map_err(|_| PIPELINE)?;
    let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
        // SAFETY: borrowed for the call; the desc does not keep it.
        pRootSignature: unsafe { std::mem::transmute_copy(&root) },
        CS: D3D12_SHADER_BYTECODE { pShaderBytecode: DXIL.as_ptr().cast(), BytecodeLength: DXIL.len() },
        ..Default::default()
    };
    // SAFETY: the desc and the bytecode live for the call.
    let state: ID3D12PipelineState = unsafe { device.CreateComputePipelineState(&desc) }.map_err(|_| PIPELINE)?;
    let p = Pipeline { device: device.as_raw() as usize, root, state };
    *held = Some(p.clone());
    Ok(p)
}

/// One dispatch: the constants and the group counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Dispatch {
    pub constants: [u32; CONSTANTS],
    pub groups: [u32; 3],
}

/// Where the pattern tables start in the tables buffer (dwords): pattern 0
/// at 0, then 1, then 2.
pub fn table_offsets(tables: [&[u32]; 3]) -> (u32, u32) {
    let y = tables[0].len() as u32;
    (y, y + tables[1].len() as u32)
}

/// The tables buffer: the three pattern tables, back to back, at least one
/// dword (a linear layout has none; the root view still names a range).
pub fn table_bytes(tables: [&[u32]; 3]) -> Vec<u8> {
    let mut out: Vec<u8> = tables.iter().flat_map(|t| t.iter()).flat_map(|v| v.to_le_bytes()).collect();
    if out.is_empty() {
        out.extend_from_slice(&[0; 4]);
    }
    out
}

/// The dispatch of subresource `params` placed at `placement` (pure).
pub fn dispatch(params: &DetileParams, tables: [&[u32]; 3], placement: &enginehook_contract::texture::Placement) -> Result<Dispatch, Refusal> {
    let row = u64::from(params.width) * u64::from(params.element_bytes);
    let words = u32::try_from(row.div_ceil(4)).map_err(|_| UNADDRESSABLE)?;
    if !matches!(params.element_bytes, 1 | 2 | 4 | 8 | 16) || params.block_w == 0 || params.block_h == 0 || params.slab == 0 {
        return Err(UNADDRESSABLE);
    }
    // A dword written past the tight row stays in the footprint's row pitch.
    if u64::from(words) * 4 > placement.row_pitch as u64 {
        return Err(TextureRefusal::Footprint.refusal());
    }
    let (table_y, table_z) = table_offsets(tables);
    let narrow = |v: usize| u32::try_from(v).map_err(|_| TextureRefusal::Footprint.refusal());
    let constants = [
        u32::from(params.linear),
        params.element_bytes,
        params.width,
        params.height,
        params.first,
        params.slab,
        params.slice_size,
        params.mip_offset,
        params.pitch,
        params.block_w,
        params.block_h,
        params.block_log2,
        params.tail_x,
        params.tail_y,
        table_y,
        table_z,
        narrow(placement.offset)?,
        narrow(placement.row_pitch)?,
        narrow(placement.depth_pitch)?,
        words,
    ];
    Ok(Dispatch { constants, groups: [words.div_ceil(GROUP), params.height, params.depth.max(1)] })
}

/// The size of the scratch buffer for a footprint image of `span` bytes. The
/// shader stores whole dwords, so the last one may pass the end of a last row
/// that is not a multiple of four bytes, and nothing bounds a root UAV.
pub const fn scratch_bytes(span: u64) -> u64 {
    span.next_multiple_of(4)
}

/// The dispatches of subresources `first..first + count` of `layout` at
/// `placements` (pure): one per subresource, D3D12 order `mip + slice * mips`.
pub fn dispatches(layout: &Layout, first: u32, count: u32, placements: &[enginehook_contract::texture::Placement]) -> Result<Vec<Dispatch>, Refusal> {
    let mips = layout.mips.len() as u32;
    if mips == 0 || placements.len() != count as usize {
        return Err(TextureRefusal::Footprint.refusal());
    }
    let tables = layout.pattern_tables();
    let mut out = Vec::with_capacity(count as usize);
    for (i, placement) in placements.iter().enumerate() {
        let sub = first + i as u32;
        let params = layout.detile_params(sub % mips, sub / mips).ok_or(UNADDRESSABLE)?;
        out.push(dispatch(&params, tables, placement)?);
    }
    Ok(out)
}

/// Loads the whole console image of `host` from `source` bytes
/// `offset..offset + len` (the texture's console bytes in VRAM) by the GPU
/// detile, and answers the record's value (the proof the texture holds
/// them). Never waits. `allocator` places the scratch footprint buffer.
#[allow(clippy::too_many_arguments)]
pub fn upload_texture_from_buffer(
    uploader: &Uploader,
    allocator: &std::sync::Arc<Allocator>,
    host: &HostTexture,
    plan: &TexturePlan,
    source: &ID3D12Resource,
    offset: u64,
    len: u64,
) -> Result<u64, Refusal> {
    if plan.shape.samples != 1 {
        return Err(TextureRefusal::MsaaUpload.refusal());
    }
    if plan.flags.depth_stencil {
        return Err(TextureRefusal::GpuWritten.refusal());
    }
    let Decode::Detile { .. } = plan.decode else { return Err(TextureRefusal::DetileShape.refusal()) };
    let layout = console_layout(plan)?;
    // SAFETY: a live buffer's description.
    let source_size = unsafe { source.GetDesc() }.Width;
    if offset % 4 != 0 || layout.size > len || offset.checked_add(len).is_none_or(|end| end > source_size) {
        return Err(SOURCE_RANGE);
    }
    let count = host.subresources();
    let device = uploader.device();
    let (footprints, rows, row_bytes, span) = copyable(device, host.desc(), 0, count)?;
    let placements = detile::placements(&layout, 0, &footprints, &rows, &row_bytes)?;
    let work = dispatches(&layout, 0, count, &placements)?;
    let pipeline = pipeline(device)?;
    let scratch = Scratch::uav_buffer(allocator, scratch_bytes(span)).map_err(|_| SCRATCH)?;
    let tables = table_bytes(layout.pattern_tables());
    let mut lease = uploader.lease_for(source, Region::bytes(offset, layout.size), crate::resource::upload::Class::Visible).reads().orders(host.resource(), host.region(0, count)).on(Engine::Direct);
    let mut stage = lease.alloc(tables.len() as u64, PLACEMENT_ALIGNMENT).map_err(|_| TextureRefusal::Staging.refusal())?;
    stage.bytes_mut()[..tables.len()].copy_from_slice(&tables);
    let tables_va = stage.gpu_va();
    // SAFETY: live buffers' addresses.
    let (source_va, scratch_va) = unsafe { (source.GetGPUVirtualAddress() + offset, scratch.resource().GetGPUVirtualAddress()) };
    let record = |list: &UploadList<'_>| -> Result<Option<Scratch>, Refusal> {
        // Every check before the first list call.
        let list7: ID3D12GraphicsCommandList7 = list.raw().cast().map_err(|_| TextureRefusal::EnhancedBarriers.refusal())?;
        if list.engine() != Engine::Direct {
            return Err(TextureRefusal::CopyRecord.refusal());
        }
        let start = host.upload_start()?;
        let destination = host.resource();
        let (to_copy, to_read) = upload_barriers(destination, true, 0, count, start, host.layout());
        let raw = list.raw();
        let _event = crate::measure::gpu_events::own::scope(raw, &crate::measure::gpu_events::own::DETILE);
        // SAFETY: an open direct list; the root signature, pipeline, source,
        // tables and scratch outlive the recording (the scratch until the
        // record's value, the source by the caller's lease and book entry).
        unsafe {
            raw.SetComputeRootSignature(&pipeline.root);
            raw.SetPipelineState(&pipeline.state);
            raw.SetComputeRootShaderResourceView(1, source_va);
            raw.SetComputeRootShaderResourceView(2, tables_va);
            raw.SetComputeRootUnorderedAccessView(3, scratch_va);
            for d in &work {
                raw.SetComputeRoot32BitConstants(0, CONSTANTS as u32, d.constants.as_ptr().cast(), 0);
                raw.Dispatch(d.groups[0], d.groups[1], d.groups[2]);
            }
        }
        let written = D3D12_BUFFER_BARRIER {
            SyncBefore: D3D12_BARRIER_SYNC_COMPUTE_SHADING,
            SyncAfter: D3D12_BARRIER_SYNC_COPY,
            AccessBefore: D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
            AccessAfter: D3D12_BARRIER_ACCESS_COPY_SOURCE,
            // SAFETY: a borrowed interface pointer; `ManuallyDrop` never releases it.
            pResource: std::mem::ManuallyDrop::new(Some(unsafe { std::mem::transmute_copy::<ID3D12Resource, ID3D12Resource>(scratch.resource()) })),
            Offset: 0,
            Size: u64::MAX,
        };
        let group = D3D12_BARRIER_GROUP { Type: D3D12_BARRIER_TYPE_BUFFER, NumBarriers: 1, Anonymous: D3D12_BARRIER_GROUP_0 { pBufferBarriers: &written } };
        // SAFETY: an open list; the barrier borrows the live scratch.
        unsafe { list7.Barrier(std::slice::from_ref(&group)) };
        super::layout::record(&list7, &to_copy);
        for (i, f) in footprints.iter().enumerate() {
            let to = copy_location(destination, None, i as u32);
            let from = copy_location(scratch.resource(), Some(*f), 0);
            // SAFETY: both resources outlive the recording; the footprints
            // were produced for this destination's description.
            unsafe { raw.CopyTextureRegion(&to, 0, 0, 0, &from, None) };
        }
        super::layout::record(&list7, &to_read);
        host.set_content();
        Ok(Some(scratch))
    };
    let value = uploader.record_live(lease, || host.has_content(), record)?;
    drop(stage);
    count!(GPU_DETILES);
    count!(GPU_DETILE_BYTES, layout.size);
    Ok(value)
}

#[cfg(test)]
#[path = "tests_gpu_detile.rs"]
pub(crate) mod tests;
