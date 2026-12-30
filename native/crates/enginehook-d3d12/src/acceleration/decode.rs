//! The decode pass of a BLAS geometry whose sources PC DXR cannot read as is:
//! quantized
//! 24/24/16-bit positions and meshlet-packed indices.
//!
//! - **Decision**: the batched build export, for a geometry the adapter decoded with an [`AccelDecode`]. The
//!   console builder reads the same two sources at the same point, in its own load pass (`XboxBvhBuilder.dll`,
//!   program `LoadTriangles`, root arguments 5 = vertices, 6 = `IB & ~3`, 7 = `VB - 128`); ours is written
//!   from the layout of the data (`shaders/accel_decode.hlsl`).
//! - **Object**: GPU-only: `R32G32B32_FLOAT` positions (12 bytes per vertex)
//!   and `R16_UINT` indices (6 bytes per triangle, written two triangles per
//!   thread as three dwords), each in default-heap UAV memory the list's
//!   allocator lends ([`DecodePlace`]).
//! - **Completion**: the dispatches are recorded on the title's list before
//!   the build; one `UNORDERED_ACCESS -> NON_PIXEL_SHADER_RESOURCE`
//!   transition per touched block orders the writes before the build's read
//!   ([`Decoder::record`]), and [`Decoder::finish`] puts the blocks back to
//!   `UNORDERED_ACCESS` after the builds (buffers decay to `COMMON` at the end
//!   of the submission; the next write promotes them again).
//! - **Retirement**: the allocator's reset after the engine's fence passed
//!   the list.
//! - **Failure**: `acceleration-decode-align` (a source not 4-byte aligned),
//!   `acceleration-decode-stride` (a quantized stride not a multiple of 4 or
//!   below 8), `acceleration-decode-count` (no vertex, no triangle, an index
//!   count not three per triangle, or a dispatch past 65535 groups),
//!   `acceleration-address-arena-cpu` (a source that is an engine CPU
//!   pointer; the diagnostics build also stops on one in a destroyed
//!   resource or in process memory),
//!   `acceleration-decode-pipeline` (the driver refused the root signature or
//!   a shader; the line before it has the answer), and the place's own refusal. Nothing is recorded for a
//!   refused geometry's decode, and the build that would read it never runs.
//!
//! The cost is one dispatch per decoded source per build: a static BLAS is
//! built once. The indices of an updatable structure are decoded once, at its
//! full build, into a buffer the caller keeps ([`DecodePlace::kept_indices`]); its refits read that buffer and
//! decode nothing but changed positions.

use crate::measure::gpu_events::own;
use std::sync::{Mutex, PoisonError};

use enginehook_contract::accel::{AccelDecode, AccelGeometry, AccelPacked, AccelQuantized};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_BARRIER_0,
    D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES, D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
    D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
    D3D12_RESOURCE_STATES, D3D12_RESOURCE_TRANSITION_BARRIER, D3D12_SHADER_BYTECODE, ID3D12Device,
    ID3D12GraphicsCommandList4, ID3D12PipelineState, ID3D12Resource, ID3D12RootSignature,
};
use windows::core::Interface;

use super::refusal::refusal;
use crate::error::Result;

/// The two entries of `shaders/accel_decode.hlsl`, compiled by the build and
/// each with its root signature: no compiler of the host is asked, because
/// Wine's leaves the root signature out.
static POSITIONS: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/accel_decode_positions.dxil"));
static INDICES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/accel_decode_indices.dxil"));

/// Threads per group of both entries.
const GROUP: u32 = 64;
/// D3D12's dispatch dimension bound.
const MAX_GROUPS: u32 = 65_535;
/// Bytes of one decoded position.
pub const POSITION_BYTES: u64 = 12;
/// Bytes the index entry writes per pair of triangles.
const PAIR_BYTES: u64 = 12;
/// `DXGI_FORMAT_R32G32B32_FLOAT`.
const FLOAT3: u32 = 6;
/// `DXGI_FORMAT_R16_UINT`.
const R16_UINT: u32 = 0x39;

/// Where the decode outputs go: GPU-only memory that stays this list's until
/// its fence passed (the console allocator's outputs,
/// `console::allocator_data`).
pub trait DecodePlace {
    /// Reserves `bytes` at a 256-byte aligned GPU address; answers the block
    /// resource (for its transitions) and the address.
    fn reserve(&mut self, bytes: u64) -> Result<(ID3D12Resource, u64)>;

    /// Where the decoded indices of `geometries[geometry]` stay for the
    /// structure's life: a buffer the
    /// caller owns, written here once and read by every later refit of the
    /// structure. `None` (the default): they go to [`Self::reserve`] and
    /// live as long as the list.
    fn kept_indices(&mut self, geometry: usize, bytes: u64) -> Result<Option<(ID3D12Resource, u64)>> {
        let _ = (geometry, bytes);
        Ok(None)
    }
}

/// The bytes the index entry writes for `triangles` triangles (two per
/// thread, three dwords each).
pub const fn index_output_bytes(triangles: u32) -> u64 {
    (triangles as u64).div_ceil(2) * PAIR_BYTES
}

/// The root signature and the two pipelines of one device.
#[derive(Clone)]
struct Pipelines {
    device: usize,
    root: ID3D12RootSignature,
    positions: ID3D12PipelineState,
    indices: ID3D12PipelineState,
}

// SAFETY: D3D12 root signatures and pipeline states are free-threaded.
unsafe impl Send for Pipelines {}

/// The pipelines of the device last asked for (the product has one device;
/// a test's new device recreates them). Held while they are made: the title's
/// first decode waits for the loading thread ([`super::warm`]) only when that
/// has not finished them.
static PIPELINES: Mutex<Option<Pipelines>> = Mutex::new(None);

fn pipelines(device: &ID3D12Device) -> Result<Pipelines> {
    let mut held = PIPELINES.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(pipelines) = held.as_ref()
        && pipelines.device == device.as_raw() as usize
    {
        return Ok(pipelines.clone());
    }
    let failed = |step: &'static str| {
        move |error: windows::core::Error| {
            tracing::error!(step, hresult = format_args!("{:#x}", error.code().0), "ray tracing decode: the driver refused");
            refusal("acceleration-decode-pipeline")
        }
    };
    // SAFETY: the bytes carry their RTS0 part (`[RootSignature]`).
    let root: ID3D12RootSignature =
        unsafe { device.CreateRootSignature(0, POSITIONS) }.map_err(failed("root signature"))?;
    let create = |bytes: &[u8], entry: &'static str| -> Result<ID3D12PipelineState> {
        let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            // SAFETY: borrowed for the call; the desc does not keep it.
            pRootSignature: unsafe { std::mem::transmute_copy(&root) },
            CS: D3D12_SHADER_BYTECODE {
                pShaderBytecode: bytes.as_ptr().cast(),
                BytecodeLength: bytes.len(),
            },
            ..Default::default()
        };
        // SAFETY: the desc and the bytecode live for the call.
        unsafe { device.CreateComputePipelineState(&desc) }.map_err(failed(entry))
    };
    let pipelines = Pipelines {
        device: device.as_raw() as usize,
        positions: create(POSITIONS, "positions")?,
        indices: create(INDICES, "indices")?,
        root,
    };
    *held = Some(pipelines.clone());
    Ok(pipelines)
}

/// Makes the pass's pipelines for `device` unless they are there.
pub(super) fn prepare(device: &ID3D12Device) -> Result<()> {
    pipelines(device).map(drop)
}

/// The groups a dispatch of `threads` needs, inside the D3D12 bound.
fn groups(threads: u32) -> Result<u32> {
    let groups = threads.div_ceil(GROUP);
    if groups == 0 || groups > MAX_GROUPS {
        return Err(refusal("acceleration-decode-count"));
    }
    Ok(groups)
}

/// What one geometry asks of the pass, checked before anything is reserved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DecodeShape {
    /// Positions: `(source, vertices)` and their output bytes.
    pub positions: Option<(AccelQuantized, u32)>,
    /// Indices: `(source, triangles)`.
    pub indices: Option<(AccelPacked, u32)>,
}

/// Whether any geometry still needs a decode ([`Decoder::record`] records
/// something).
pub fn pending(geometries: &[AccelGeometry]) -> bool {
    geometries.iter().any(|g| matches!(g, AccelGeometry::Triangles(t) if t.decode != AccelDecode::default()))
}

/// The checked shape of `geometry`'s decode, or `None` without one.
pub fn shape(geometry: &AccelGeometry) -> Result<Option<DecodeShape>> {
    let AccelGeometry::Triangles(t) = geometry else {
        return Ok(None);
    };
    if t.decode == AccelDecode::default() {
        return Ok(None);
    }
    let positions = match t.decode.positions {
        None => None,
        Some(q) => {
            if q.vertices % 4 != 0 || q.header % 4 != 0 || q.vertices == 0 {
                return Err(refusal("acceleration-decode-align"));
            }
            if q.stride < 8 || q.stride % 4 != 0 {
                return Err(refusal("acceleration-decode-stride"));
            }
            if t.vertex_format != FLOAT3 || t.vertex_stride != POSITION_BYTES {
                return Err(refusal("acceleration-decode-format"));
            }
            groups(t.vertex_count)?;
            Some((q, t.vertex_count))
        }
    };
    let indices = match t.decode.indices {
        None => None,
        Some(p) => {
            if p.buffer % 4 != 0 || p.buffer == 0 {
                return Err(refusal("acceleration-decode-align"));
            }
            let index = t.index.ok_or_else(|| refusal("acceleration-decode-format"))?;
            if index.format != R16_UINT {
                return Err(refusal("acceleration-decode-format"));
            }
            if index.count == 0 || index.count % 3 != 0 {
                return Err(refusal("acceleration-decode-count"));
            }
            let triangles = index.count / 3;
            groups(triangles.div_ceil(2))?;
            Some((p, triangles))
        }
    };
    Ok(Some(DecodeShape { positions, indices }))
}

/// Gives every geometry with a pending decode its decoded shape for a
/// prebuild only: D3D12 sizes a structure from formats and counts, never
/// from addresses, so each still names its source address (non-null,
/// aligned) in place of an output not placed yet. Every shape is checked
/// first; a build must go through [`Decoder::record`].
pub fn prebuild_shape(geometries: &mut [AccelGeometry]) -> Result<()> {
    for geometry in geometries.iter() {
        shape(geometry)?;
    }
    for geometry in geometries.iter_mut() {
        let Some(shape) = shape(geometry)? else { continue };
        let AccelGeometry::Triangles(t) = geometry else { continue };
        if let Some((q, _)) = shape.positions {
            t.vertex_buffer = q.vertices;
            t.decode.positions = None;
        }
        if let Some((p, _)) = shape.indices {
            if let Some(index) = t.index.as_mut() {
                index.buffer = p.buffer;
            }
            t.decode.indices = None;
        }
    }
    Ok(())
}

/// The reusable decode state of one recording thread.
#[derive(Default)]
pub struct Decoder {
    /// The output blocks this batch wrote, once each.
    touched: Vec<ID3D12Resource>,
    /// The kept index buffers this batch wrote ([`DecodePlace::kept_indices`]):
    /// they go to `NON_PIXEL_SHADER_RESOURCE` with the blocks and stay there
    /// for the rest of the list (refits read them; the end of the
    /// submission decays them to `COMMON`, and a later read promotes them).
    kept: Vec<ID3D12Resource>,
    barriers: Vec<D3D12_RESOURCE_BARRIER>,
}

impl Decoder {
    /// An empty decoder; it grows to the largest batch seen.
    pub const fn new() -> Self {
        Self { touched: Vec::new(), kept: Vec::new(), barriers: Vec::new() }
    }

    /// Records the decode of every geometry with a pending [`AccelDecode`]
    /// on `list`, points each at its output and clears its decode, then
    /// makes the outputs readable by the builds. Answers how many position
    /// and index sources were decoded. Every shape is checked before
    /// anything is recorded.
    pub fn record(
        &mut self,
        device: &ID3D12Device,
        list: &ID3D12GraphicsCommandList4,
        geometries: &mut [AccelGeometry],
        place: &mut dyn DecodePlace,
    ) -> Result<(u32, u32)> {
        self.touched.clear();
        self.kept.clear();
        let mut pending = false;
        for geometry in geometries.iter() {
            // The sources are the title's own addresses, bound as root views
            // with no bounds: the same address rules as a build input.
            let Some(shape) = shape(geometry)? else { continue };
            pending = true;
            if let Some((q, _)) = shape.positions {
                super::geometry::check_not_arena_cpu(q.vertices)?;
                super::geometry::check_not_arena_cpu(q.header)?;
            }
            if let Some((p, _)) = shape.indices {
                super::geometry::check_not_arena_cpu(p.buffer)?;
            }
        }
        if !pending {
            return Ok((0, 0));
        }
        let pipelines = pipelines(device)?;
        let _event = own::scope(list, &own::BUILD_INPUTS);
        // SAFETY: live objects; D3D12 records the binds.
        unsafe { list.SetComputeRootSignature(&pipelines.root) };
        // Two passes, one pipeline each: the dispatches write disjoint
        // outputs and no barrier separates them, so their order is free and
        // the pipeline is set once per pass rather than once per geometry
        // (a refit batch decodes the same meshlet indices of every geometry).
        let (mut positions, mut indices) = (0, 0);
        for geometry in geometries.iter_mut() {
            let Some(shape) = shape(geometry)? else { continue };
            let AccelGeometry::Triangles(t) = geometry else { continue };
            if let Some((q, vertices)) = shape.positions {
                let (block, out) = place.reserve(u64::from(vertices) * POSITION_BYTES)?;
                self.touch(block);
                // SAFETY: live pipeline; plain values.
                unsafe {
                    if positions == 0 {
                        list.SetPipelineState(&pipelines.positions);
                    }
                    list.SetComputeRoot32BitConstants(0, 3, [vertices, q.stride, 0].as_ptr().cast(), 0);
                    list.SetComputeRootShaderResourceView(1, q.vertices);
                    list.SetComputeRootShaderResourceView(2, q.header);
                    list.SetComputeRootUnorderedAccessView(3, out);
                    list.Dispatch(groups(vertices)?, 1, 1);
                }
                t.vertex_buffer = out;
                t.decode.positions = None;
                positions += 1;
            }
        }
        for (at, geometry) in geometries.iter_mut().enumerate() {
            let Some(shape) = shape(geometry)? else { continue };
            let AccelGeometry::Triangles(t) = geometry else { continue };
            if let Some((p, triangles)) = shape.indices {
                let bytes = index_output_bytes(triangles);
                let out = match place.kept_indices(at, bytes)? {
                    Some((buffer, out)) => {
                        if out == 0 || out % 4 != 0 {
                            return Err(refusal("acceleration-decode-kept-address"));
                        }
                        if !self.kept.iter().any(|held| held.as_raw() == buffer.as_raw()) {
                            self.kept.push(buffer);
                        }
                        out
                    }
                    None => {
                        let (block, out) = place.reserve(bytes)?;
                        self.touch(block);
                        out
                    }
                };
                // SAFETY: live pipeline; plain values.
                unsafe {
                    if indices == 0 {
                        list.SetPipelineState(&pipelines.indices);
                    }
                    list.SetComputeRoot32BitConstants(0, 3, [triangles, 0, u32::from(p.flip)].as_ptr().cast(), 0);
                    list.SetComputeRootShaderResourceView(1, p.buffer);
                    list.SetComputeRootShaderResourceView(2, p.buffer);
                    list.SetComputeRootUnorderedAccessView(3, out);
                    list.Dispatch(groups(triangles.div_ceil(2))?, 1, 1);
                }
                if let Some(index) = t.index.as_mut() {
                    index.buffer = out;
                }
                t.decode.indices = None;
                indices += 1;
            }
        }
        self.transition(
            list,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            true,
        );
        self.kept.clear();
        Ok((positions, indices))
    }

    /// After the builds that read the outputs: the touched blocks go back to
    /// `UNORDERED_ACCESS` for the list's next decode.
    pub fn finish(&mut self, list: &ID3D12GraphicsCommandList4) {
        self.transition(
            list,
            D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            false,
        );
        self.touched.clear();
    }

    fn touch(&mut self, block: ID3D12Resource) {
        if !self.touched.iter().any(|held| held.as_raw() == block.as_raw()) {
            self.touched.push(block);
        }
    }

    fn transition(
        &mut self,
        list: &ID3D12GraphicsCommandList4,
        before: D3D12_RESOURCE_STATES,
        after: D3D12_RESOURCE_STATES,
        with_kept: bool,
    ) {
        let kept: &[ID3D12Resource] = if with_kept { &self.kept } else { &[] };
        if self.touched.is_empty() && kept.is_empty() {
            return;
        }
        self.barriers.clear();
        for block in self.touched.iter().chain(kept) {
            self.barriers.push(D3D12_RESOURCE_BARRIER {
                Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
                Anonymous: D3D12_RESOURCE_BARRIER_0 {
                    Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                        // SAFETY: a borrowed pointer, never released through
                        // the barrier (ManuallyDrop): `touched` / `kept`
                        // hold it.
                        pResource: unsafe { std::mem::transmute_copy(block) },
                        Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                        StateBefore: before,
                        StateAfter: after,
                    }),
                },
                ..Default::default()
            });
        }
        // SAFETY: the barriers name live resources `touched` / `kept` hold.
        unsafe { list.ResourceBarrier(&self.barriers) };
    }
}

#[cfg(test)]
#[path = "decode_tests.rs"]
mod tests;
