//! The mesh pipeline-state stream and its driver key, shared by the title's
//! create ([`super::build`]) and the pre-create walk ([`super::super::prepare::precreate`]).
//!
//! `D3D12_GRAPHICS_PIPELINE_STATE_DESC` has no mesh stage, so a mesh pipeline
//! is described by a stream: the root signature, the mesh stage, the pixel
//! stage (empty when the plan names none), the fixed-function state, the
//! render-target array, the depth format, the sample description, the
//! topology, the node mask and the flags. Both callers build the same stream
//! from the same [`MeshState`], so the driver compiled for the title's
//! create what the walk asked it for.

use std::ffi::c_void;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BLEND_DESC, D3D12_DEPTH_STENCIL_DESC, D3D12_DEPTH_STENCIL_DESC1, D3D12_PIPELINE_STATE_FLAGS,
    D3D12_PIPELINE_STATE_STREAM_DESC, D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_BLEND,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL1, D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL_FORMAT,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_FLAGS, D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_MS,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_NODE_MASK, D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PRIMITIVE_TOPOLOGY,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS, D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS, D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_DESC, D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_MASK,
    D3D12_PRIMITIVE_TOPOLOGY_TYPE, D3D12_RASTERIZER_DESC, D3D12_RT_FORMAT_ARRAY, D3D12_SHADER_BYTECODE,
    ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
use windows::core::Interface;

use super::driver_key::{KeyHasher, DriverKey};
use super::super::stage::translate::Sub;

/// Every non-shader field of a mesh pipeline's stream.
#[derive(Clone, Copy, Debug, Default)]
pub(in crate::pipeline) struct MeshState {
    pub(in crate::pipeline) blend: D3D12_BLEND_DESC,
    pub(in crate::pipeline) sample_mask: u32,
    pub(in crate::pipeline) rasterizer: D3D12_RASTERIZER_DESC,
    pub(in crate::pipeline) depth: D3D12_DEPTH_STENCIL_DESC,
    /// `DepthBoundsTestEnable` of the stream's `DEPTH_STENCIL1`.
    pub(in crate::pipeline) depth_bounds: bool,
    pub(in crate::pipeline) num_render_targets: u32,
    pub(in crate::pipeline) rtv_formats: [DXGI_FORMAT; 8],
    pub(in crate::pipeline) dsv_format: DXGI_FORMAT,
    pub(in crate::pipeline) sample_desc: DXGI_SAMPLE_DESC,
    pub(in crate::pipeline) topology: D3D12_PRIMITIVE_TOPOLOGY_TYPE,
    pub(in crate::pipeline) node_mask: u32,
    pub(in crate::pipeline) flags: D3D12_PIPELINE_STATE_FLAGS,
}

impl MeshState {
    /// The state of the mesh pipeline `plan` describes.
    pub(in crate::pipeline) fn of(plan: &super::super::GraphicsPipelinePlan<'_>) -> Self {
        Self {
            blend: plan.blend_state,
            sample_mask: plan.sample_mask,
            rasterizer: plan.rasterizer_state,
            depth: plan.depth_stencil_state,
            depth_bounds: plan.depth_bounds,
            num_render_targets: plan.num_render_targets,
            rtv_formats: plan.render_target_formats,
            dsv_format: plan.dsv_format,
            sample_desc: plan.sample_desc,
            topology: plan.topology,
            node_mask: plan.node_mask,
            flags: plan.flags,
        }
    }

    fn depth1(&self) -> D3D12_DEPTH_STENCIL_DESC1 {
        let d = &self.depth;
        D3D12_DEPTH_STENCIL_DESC1 {
            DepthEnable: d.DepthEnable,
            DepthWriteMask: d.DepthWriteMask,
            DepthFunc: d.DepthFunc,
            StencilEnable: d.StencilEnable,
            StencilReadMask: d.StencilReadMask,
            StencilWriteMask: d.StencilWriteMask,
            FrontFace: d.FrontFace,
            BackFace: d.BackFace,
            DepthBoundsTestEnable: self.depth_bounds.into(),
        }
    }
}

/// The stream: one subobject per field, in `d3dx12.h` layout ([`Sub`]).
#[repr(C)]
pub(in crate::pipeline) struct MeshStream {
    root: Sub<*mut c_void>,
    ms: Sub<D3D12_SHADER_BYTECODE>,
    ps: Sub<D3D12_SHADER_BYTECODE>,
    blend: Sub<D3D12_BLEND_DESC>,
    mask: Sub<u32>,
    raster: Sub<D3D12_RASTERIZER_DESC>,
    depth: Sub<D3D12_DEPTH_STENCIL_DESC1>,
    targets: Sub<D3D12_RT_FORMAT_ARRAY>,
    dsv: Sub<DXGI_FORMAT>,
    samples: Sub<DXGI_SAMPLE_DESC>,
    topology: Sub<D3D12_PRIMITIVE_TOPOLOGY_TYPE>,
    node_mask: Sub<u32>,
    flags: Sub<D3D12_PIPELINE_STATE_FLAGS>,
}

/// The stream's length: the end of the last subobject, not the struct's own
/// size (`#[repr(C)]` rounds it up and the padding is not part of the stream).
pub(in crate::pipeline) const STREAM_BYTES: usize =
    std::mem::offset_of!(MeshStream, flags) + std::mem::size_of::<Sub<D3D12_PIPELINE_STATE_FLAGS>>();

fn bytecode(bytes: Option<&[u8]>) -> D3D12_SHADER_BYTECODE {
    match bytes {
        Some(b) => D3D12_SHADER_BYTECODE { pShaderBytecode: b.as_ptr().cast(), BytecodeLength: b.len() },
        None => D3D12_SHADER_BYTECODE::default(),
    }
}

/// The stream for `ms` and `ps` on `root` with `state`. It holds raw copies
/// of the root and shader pointers: they must outlive every use of the stream.
pub(in crate::pipeline) fn stream(root: &ID3D12RootSignature, ms: &[u8], ps: Option<&[u8]>, state: &MeshState) -> MeshStream {
    MeshStream {
        root: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE, root.as_raw()),
        ms: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_MS, bytecode(Some(ms))),
        ps: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS, bytecode(ps)),
        blend: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_BLEND, state.blend),
        mask: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_MASK, state.sample_mask),
        raster: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER, state.rasterizer),
        depth: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL1, state.depth1()),
        targets: Sub(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS,
            D3D12_RT_FORMAT_ARRAY { RTFormats: state.rtv_formats, NumRenderTargets: state.num_render_targets },
        ),
        dsv: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL_FORMAT, state.dsv_format),
        samples: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_DESC, state.sample_desc),
        topology: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PRIMITIVE_TOPOLOGY, state.topology),
        node_mask: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_NODE_MASK, state.node_mask),
        flags: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_FLAGS, state.flags),
    }
}

/// The stream description of `stream`, valid while `stream` lives.
pub(in crate::pipeline) fn desc(stream: &mut MeshStream) -> D3D12_PIPELINE_STATE_STREAM_DESC {
    D3D12_PIPELINE_STATE_STREAM_DESC { SizeInBytes: STREAM_BYTES, pPipelineStateSubobjectStream: std::ptr::from_mut(stream).cast() }
}

/// The driver key of a mesh stream: every subobject the stream carries.
pub(in crate::pipeline) fn key(root: &ID3D12RootSignature, ms: &[u8], ps: Option<&[u8]>, state: &MeshState) -> DriverKey {
    key_on(super::driver_key::root_key(root), ms, ps, state)
}

/// [`key`] for the root signature whose blob key is `root_key` (what
/// `KeyHasher::root` hashes for the object).
pub(in crate::pipeline) fn key_on(root_key: u128, ms: &[u8], ps: Option<&[u8]>, state: &MeshState) -> DriverKey {
    let mut h = KeyHasher::new(b"mesh");
    h.root_key(root_key);
    h.bytecode(&bytecode(Some(ms)));
    h.bytecode(&bytecode(ps));
    fixed(&mut h, state);
    h.finish()
}

/// Every non-shader field, in the key's order.
fn fixed(h: &mut KeyHasher, state: &MeshState) {
    h.blend(&state.blend);
    h.u32(state.sample_mask);
    h.rasterizer(&state.rasterizer);
    let depth = state.depth1();
    h.depth(
        depth.DepthEnable.0,
        depth.DepthWriteMask.0,
        depth.DepthFunc.0,
        depth.StencilEnable.0,
        depth.StencilReadMask,
        depth.StencilWriteMask,
        &depth.FrontFace,
        &depth.BackFace,
        depth.DepthBoundsTestEnable.0,
    );
    h.u32(state.num_render_targets);
    for format in state.rtv_formats {
        h.i32(format.0);
    }
    h.i32(state.dsv_format.0);
    h.u32(state.sample_desc.Count);
    h.u32(state.sample_desc.Quality);
    h.i32(state.topology.0);
    h.u32(state.node_mask);
    h.i32(state.flags.0);
}

#[cfg(test)]
#[path = "tests/mesh_stream.rs"]
mod tests;
