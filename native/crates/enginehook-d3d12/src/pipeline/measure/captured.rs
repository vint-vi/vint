//! The capture build's view of the pipeline creates: what a create was made
//! from, noted for [`crate::measure::capture`], and the same pipeline made again from
//! that description with other stage bytes (the instrumented program, or a
//! replayed variant). The creates themselves are the product's own.

use std::ffi::CString;
use std::mem::ManuallyDrop;

use windows::Win32::Graphics::Direct3D12::D3D12_PIPELINE_STATE_STREAM_DESC;

use super::super::*;
use crate::measure::capture::file::{Element, Fixed, Stage};
use crate::measure::capture::registry::{raw, unraw};

/// The host refused the pipeline (its message follows).
pub const CREATE: &str = "capture-pipeline-create";

pub(in crate::pipeline) fn note_graphics(pso: &ID3D12PipelineState, plan: &GraphicsPipelinePlan<'_>, built: &TranslatedStages, rect: Option<&[u8]>) {
    let mut stages: Vec<(&str, &[u8])> =
        plan.stages.iter().enumerate().map(|(index, shader)| (kind(shader.stage), built.bytecode(index, shader))).collect();
    stages.extend(rect.map(|gs| ("gs", gs)));
    crate::measure::capture::note_pipeline(pso, plan.root_signature.raw(), plan.stages, stages, Some(fixed(plan)));
}

pub(in crate::pipeline) fn note_mesh(pso: &ID3D12PipelineState, plan: &GraphicsPipelinePlan<'_>, mesh: &[u8], pixel: Option<&[u8]>) {
    let mut stages = vec![("ms", mesh)];
    stages.extend(pixel.map(|ps| ("ps", ps)));
    crate::measure::capture::note_pipeline(pso, plan.root_signature.raw(), plan.stages, stages, Some(fixed(plan)));
}

/// The short name of a stage in a capture.
pub fn kind(stage: ShaderStage) -> &'static str {
    match stage {
        ShaderStage::Vertex => "vs",
        ShaderStage::Pixel => "ps",
        ShaderStage::Geometry => "gs",
        ShaderStage::Hull => "hs",
        ShaderStage::Domain => "ds",
        ShaderStage::Compute => "cs",
        ShaderStage::Mesh => "ms",
    }
}

fn fixed(plan: &GraphicsPipelinePlan<'_>) -> Fixed {
    // SAFETY: plain data of the size read.
    let blend = unsafe { std::slice::from_raw_parts(std::ptr::from_ref(&plan.blend_state).cast::<u8>(), size_of::<D3D12_BLEND_DESC>()) };
    Fixed {
        blend: blend.to_vec(),
        rasterizer: raw(&plan.rasterizer_state),
        depth: raw(&plan.depth_stencil_state),
        depth_bounds: plan.depth_bounds,
        sample_mask: plan.sample_mask,
        strip_cut: plan.strip_cut_value.0,
        topology_type: plan.topology.0,
        targets: plan.num_render_targets,
        target_formats: plan.render_target_formats.map(|f| f.0),
        depth_format: plan.dsv_format.0,
        samples: [plan.sample_desc.Count, plan.sample_desc.Quality],
        flags: plan.flags.0,
        pixel_form: u32::from(plan.pixel.force_z_order) | u32::from(plan.pixel.quad_mask) << 1 | u32::from(plan.pixel.mesh_limit) << 2 | u32::from(plan.pixel.mask_early) << 3,
        elements: plan
            .input_layout
            .iter()
            .map(|e| Element {
                name: e.semantic_name.to_owned(),
                fields: [
                    e.semantic_index,
                    e.format.0 as u32,
                    e.input_slot,
                    e.aligned_byte_offset,
                    e.input_slot_class.0 as u32,
                    e.instance_data_step_rate,
                ],
            })
            .collect(),
    }
}

fn code(bytes: Option<&[u8]>) -> D3D12_SHADER_BYTECODE {
    bytes.map_or_else(D3D12_SHADER_BYTECODE::default, |b| D3D12_SHADER_BYTECODE { pShaderBytecode: b.as_ptr().cast(), BytecodeLength: b.len() })
}

/// The pipeline `fixed` describes (`None`: compute) with `stages` (`kind`,
/// DXIL) under `root`, straight from the device: no library, no cache.
pub fn create(device: &ID3D12Device, root: &ID3D12RootSignature, fixed: Option<&Fixed>, stages: &[(&str, &[u8])]) -> std::result::Result<ID3D12PipelineState, String> {
    let stage = |name: &str| stages.iter().find(|(kind, _)| *kind == name).map(|(_, bytes)| *bytes);
    let failed = |e: windows::core::Error| format!("{CREATE}: {e}");
    // SAFETY (every borrow of `root` and of the stage bytes below): they
    // outlive the host call and `ManuallyDrop` never releases the root.
    let borrowed = || unsafe { std::mem::transmute_copy::<ID3D12RootSignature, ManuallyDrop<Option<ID3D12RootSignature>>>(root) };
    let Some(f) = fixed else {
        let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC { pRootSignature: borrowed(), CS: code(stage("cs")), ..Default::default() };
        // SAFETY: a complete description, as above.
        return unsafe { device.CreateComputePipelineState(&desc) }.map_err(failed);
    };
    if f.blend.len() != size_of::<D3D12_BLEND_DESC>() {
        return Err(CREATE.to_owned());
    }
    // SAFETY: `fixed` stored these very types.
    let (blend, rasterizer, depth) = unsafe {
        (f.blend.as_ptr().cast::<D3D12_BLEND_DESC>().read_unaligned(), unraw::<D3D12_RASTERIZER_DESC>(&f.rasterizer), unraw::<D3D12_DEPTH_STENCIL_DESC>(&f.depth))
    };
    let sample_desc = DXGI_SAMPLE_DESC { Count: f.samples[0], Quality: f.samples[1] };
    let formats = f.target_formats.map(DXGI_FORMAT);
    if let Some(ms) = stage("ms") {
        let state = make::mesh_stream::MeshState {
            blend,
            sample_mask: f.sample_mask,
            rasterizer,
            depth,
            depth_bounds: f.depth_bounds,
            num_render_targets: f.targets,
            rtv_formats: formats,
            dsv_format: DXGI_FORMAT(f.depth_format),
            sample_desc,
            topology: D3D12_PRIMITIVE_TOPOLOGY_TYPE(f.topology_type),
            node_mask: 0,
            flags: D3D12_PIPELINE_STATE_FLAGS(f.flags),
        };
        let mut stream = make::mesh_stream::stream(root, ms, stage("ps"), &state);
        let desc = make::mesh_stream::desc(&mut stream);
        let device2: ID3D12Device2 = device.cast().map_err(failed)?;
        // SAFETY: the stream and all it points at outlive the call.
        return unsafe { device2.CreatePipelineState(&desc) }.map_err(failed);
    }
    let names = f.elements.iter().map(|e| CString::new(e.name.as_str())).collect::<std::result::Result<Vec<_>, _>>().map_err(|_| CREATE.to_owned())?;
    let elements: Vec<D3D12_INPUT_ELEMENT_DESC> = f
        .elements
        .iter()
        .zip(&names)
        .map(|(e, name)| D3D12_INPUT_ELEMENT_DESC {
            SemanticName: PCSTR(name.as_ptr().cast()),
            SemanticIndex: e.fields[0],
            Format: DXGI_FORMAT(e.fields[1] as i32),
            InputSlot: e.fields[2],
            AlignedByteOffset: e.fields[3],
            InputSlotClass: D3D12_INPUT_CLASSIFICATION(e.fields[4] as i32),
            InstanceDataStepRate: e.fields[5],
        })
        .collect();
    let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
        pRootSignature: borrowed(),
        VS: code(stage("vs")),
        PS: code(stage("ps")),
        GS: code(stage("gs")),
        BlendState: blend,
        SampleMask: f.sample_mask,
        RasterizerState: rasterizer,
        DepthStencilState: depth,
        InputLayout: D3D12_INPUT_LAYOUT_DESC {
            pInputElementDescs: if elements.is_empty() { std::ptr::null() } else { elements.as_ptr() },
            NumElements: elements.len() as u32,
        },
        IBStripCutValue: D3D12_INDEX_BUFFER_STRIP_CUT_VALUE(f.strip_cut),
        PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE(f.topology_type),
        NumRenderTargets: f.targets,
        RTVFormats: formats,
        DSVFormat: DXGI_FORMAT(f.depth_format),
        SampleDesc: sample_desc,
        Flags: D3D12_PIPELINE_STATE_FLAGS(f.flags),
        ..Default::default()
    };
    if !f.depth_bounds {
        // SAFETY: a complete description, as above.
        return unsafe { device.CreateGraphicsPipelineState(&desc) }.map_err(failed);
    }
    let mut stream = make::bounds::stream(&desc);
    let stream = D3D12_PIPELINE_STATE_STREAM_DESC { SizeInBytes: make::bounds::STREAM_BYTES, pPipelineStateSubobjectStream: std::ptr::from_mut(&mut stream).cast() };
    let device2: ID3D12Device2 = device.cast().map_err(failed)?;
    // SAFETY: as above.
    unsafe { device2.CreatePipelineState(&stream) }.map_err(failed)
}

/// The stages of a captured pipeline translated again from the title's
/// containers by this build, as the create translates them. A stage with no
/// container keeps its captured bytes, but a rectangle stage is made again.
pub fn translate(stages: &[Stage], fixed: Option<&Fixed>) -> std::result::Result<Vec<(String, Vec<u8>)>, String> {
    let form = fixed.map_or(0, |f| f.pixel_form);
    let form = PixelForm { force_z_order: form & 1 != 0, quad_mask: form & 2 != 0, mask_early: form & 8 != 0, mesh_limit: form & 4 != 0, mask_row: None };
    let stage_of = |name: &str| {
        [ShaderStage::Vertex, ShaderStage::Pixel, ShaderStage::Geometry, ShaderStage::Compute, ShaderStage::Mesh].into_iter().find(|s| kind(*s) == name)
    };
    let mut rect = false;
    let mut plan = Vec::new();
    for s in stages {
        let stage = stage_of(&s.kind).ok_or_else(|| CREATE.to_owned())?;
        if stage == ShaderStage::Geometry && s.console.is_empty() {
            rect = true;
        } else if s.console.is_empty() {
            plan.push(ShaderBytecode { stage, bytes: &s.dxil, container: ShaderContainer::HostDxil });
        } else {
            plan.push(ShaderBytecode { stage, bytes: &s.console, container: ShaderContainer::Console });
        }
    }
    let ids = make::ids::Ids::of(&plan, form);
    let named = |e: Error| e.to_string();
    if plan.iter().any(|s| s.stage == ShaderStage::Mesh) {
        let built = MeshStages::build(&plan, form, &ids).map_err(named)?;
        let mut out = vec![("ms".to_owned(), built.mesh().to_vec())];
        out.extend(built.pixel().map(|ps| ("ps".to_owned(), ps.to_vec())));
        return Ok(out);
    }
    let built = TranslatedStages::build(&plan, form, &ids).map_err(named)?;
    let mut out: Vec<(String, Vec<u8>)> =
        plan.iter().enumerate().map(|(index, s)| (kind(s.stage).to_owned(), built.bytecode(index, s).to_vec())).collect();
    if rect {
        let gs = {
            let find = |name: &str| out.iter().find(|(kind, _)| kind == name).map(|(_, bytes)| bytes.as_slice());
            make::rect::geometry_stage(find("vs").ok_or_else(|| CREATE.to_owned())?, find("ps")).map_err(named)?.to_vec()
        };
        out.push(("gs".to_owned(), gs));
    }
    Ok(out)
}
