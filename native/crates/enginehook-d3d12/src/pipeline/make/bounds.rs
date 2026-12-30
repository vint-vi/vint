//! Graphics pipelines that enable the depth-bounds test.
//!
//! `D3D12_GRAPHICS_PIPELINE_STATE_DESC` has no depth-bounds field; the test
//! lives in `D3D12_DEPTH_STENCIL_DESC1`, which only the pipeline-state stream
//! carries. A plan with `depth_bounds` is therefore created from a stream
//! holding the complete description, subobject for subobject (as
//! `d3dx12.h`'s `CD3DX12_PIPELINE_STATE_STREAM2` built from a desc), with
//! `DEPTH_STENCIL1` in place of `DEPTH_STENCIL`. The bounds themselves are
//! the command list's `OMSetDepthBounds` (`console/list/newer.rs`).

use std::ffi::c_void;

use windows::core::Interface;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BLEND_DESC, D3D12_DEPTH_STENCIL_DESC1, D3D12_GRAPHICS_PIPELINE_STATE_DESC,
    D3D12_INDEX_BUFFER_STRIP_CUT_VALUE, D3D12_INPUT_LAYOUT_DESC, D3D12_PIPELINE_STATE_FLAGS,
    D3D12_PIPELINE_STATE_STREAM_DESC, D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_BLEND,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL1,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL_FORMAT, D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DS,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_FLAGS, D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_GS,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_HS, D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_IB_STRIP_CUT_VALUE,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_INPUT_LAYOUT, D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_NODE_MASK,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PRIMITIVE_TOPOLOGY, D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE, D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_DESC,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_MASK, D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_STREAM_OUTPUT,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_VS, D3D12_PRIMITIVE_TOPOLOGY_TYPE, D3D12_RASTERIZER_DESC,
    D3D12_RT_FORMAT_ARRAY, D3D12_SHADER_BYTECODE, D3D12_STREAM_OUTPUT_DESC, ID3D12Device,
    ID3D12Device2,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};

use super::super::stage::translate::Sub;
use crate::error::{Error, Result, Step};

/// The stream: every field of `D3D12_GRAPHICS_PIPELINE_STATE_DESC` but the
/// cached PSO (the plan refuses one), depth-stencil as `DESC1`.
#[repr(C)]
pub(in crate::pipeline) struct BoundsStream {
    root: Sub<*mut c_void>,
    vs: Sub<D3D12_SHADER_BYTECODE>,
    ps: Sub<D3D12_SHADER_BYTECODE>,
    ds: Sub<D3D12_SHADER_BYTECODE>,
    hs: Sub<D3D12_SHADER_BYTECODE>,
    gs: Sub<D3D12_SHADER_BYTECODE>,
    so: Sub<D3D12_STREAM_OUTPUT_DESC>,
    blend: Sub<D3D12_BLEND_DESC>,
    mask: Sub<u32>,
    raster: Sub<D3D12_RASTERIZER_DESC>,
    depth: Sub<D3D12_DEPTH_STENCIL_DESC1>,
    input: Sub<D3D12_INPUT_LAYOUT_DESC>,
    cut: Sub<D3D12_INDEX_BUFFER_STRIP_CUT_VALUE>,
    topology: Sub<D3D12_PRIMITIVE_TOPOLOGY_TYPE>,
    targets: Sub<D3D12_RT_FORMAT_ARRAY>,
    dsv: Sub<DXGI_FORMAT>,
    samples: Sub<DXGI_SAMPLE_DESC>,
    node: Sub<u32>,
    flags: Sub<D3D12_PIPELINE_STATE_FLAGS>,
}

/// The stream's length: the end of the last subobject (not the struct's
/// size, which `#[repr(C)]` may pad).
pub(in crate::pipeline) const STREAM_BYTES: usize =
    std::mem::offset_of!(BoundsStream, flags) + std::mem::size_of::<Sub<D3D12_PIPELINE_STATE_FLAGS>>();

/// `desc` as a stream with the depth-bounds test enabled. The stream holds
/// raw copies of `desc`'s pointers: `desc` and everything it points at must
/// outlive the stream's use.
pub(in crate::pipeline) fn stream(desc: &D3D12_GRAPHICS_PIPELINE_STATE_DESC) -> BoundsStream {
    let d = &desc.DepthStencilState;
    let depth = D3D12_DEPTH_STENCIL_DESC1 {
        DepthEnable: d.DepthEnable,
        DepthWriteMask: d.DepthWriteMask,
        DepthFunc: d.DepthFunc,
        StencilEnable: d.StencilEnable,
        StencilReadMask: d.StencilReadMask,
        StencilWriteMask: d.StencilWriteMask,
        FrontFace: d.FrontFace,
        BackFace: d.BackFace,
        DepthBoundsTestEnable: true.into(),
    };
    let root = desc.pRootSignature.as_ref().map_or(std::ptr::null_mut(), Interface::as_raw);
    BoundsStream {
        root: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_ROOT_SIGNATURE, root),
        vs: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_VS, desc.VS),
        ps: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PS, desc.PS),
        ds: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DS, desc.DS),
        hs: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_HS, desc.HS),
        gs: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_GS, desc.GS),
        so: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_STREAM_OUTPUT, desc.StreamOutput),
        blend: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_BLEND, desc.BlendState),
        mask: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_MASK, desc.SampleMask),
        raster: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RASTERIZER, desc.RasterizerState),
        depth: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL1, depth),
        input: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_INPUT_LAYOUT, desc.InputLayout),
        cut: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_IB_STRIP_CUT_VALUE, desc.IBStripCutValue),
        topology: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_PRIMITIVE_TOPOLOGY, desc.PrimitiveTopologyType),
        targets: Sub(
            D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_RENDER_TARGET_FORMATS,
            D3D12_RT_FORMAT_ARRAY { RTFormats: desc.RTVFormats, NumRenderTargets: desc.NumRenderTargets },
        ),
        dsv: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_DEPTH_STENCIL_FORMAT, desc.DSVFormat),
        samples: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_SAMPLE_DESC, desc.SampleDesc),
        node: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_NODE_MASK, desc.NodeMask),
        flags: Sub(D3D12_PIPELINE_STATE_SUBOBJECT_TYPE_FLAGS, desc.Flags),
    }
}

/// Creates `desc` with the depth-bounds test enabled; its content is another
/// than the plain description's.
pub(in crate::pipeline) fn create(
    device: &ID3D12Device,
    desc: &D3D12_GRAPHICS_PIPELINE_STATE_DESC,
    listing: impl FnOnce(&super::driver_key::DriverKey) -> super::super::prepare::precreate::Listing,
    asked: super::create::Asked<'_, impl FnOnce(&super::book::Links)>,
) -> Result<super::book::Built> {
    let device2: ID3D12Device2 =
        device.cast().map_err(|_| Error::Unsupported { step: Step::Pipeline, shape: "depth-bounds-needs-device2" })?;
    let mut stream = stream(desc);
    let stream_desc = D3D12_PIPELINE_STATE_STREAM_DESC {
        SizeInBytes: STREAM_BYTES,
        pPipelineStateSubobjectStream: std::ptr::from_mut(&mut stream).cast(),
    };
    let key = super::driver_key::graphics_bounded(desc, 1);
    // SAFETY (inside `create::stream`): the stream lives on this frame and
    // every pointer it copies from `desc` outlives the call.
    let len = |code: &D3D12_SHADER_BYTECODE| if code.pShaderBytecode.is_null() { 0 } else { code.BytecodeLength };
    let shape = super::super::prepare::compiling::Shape {
        kind: "bounds",
        bytes: [len(&desc.VS), len(&desc.PS), len(&desc.GS)],
        stages: asked.stages,
        form: Some(asked.form.into()),
    };
    super::create::stream(device, &device2, (*desc.pRootSignature).as_ref(), key, &stream_desc, shape, listing(&key), asked.ahead)
}
