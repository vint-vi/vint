//! The recipe of a plan: what it names, and what a variant shares with its
//! base.

use enginehook_core::pipelines::PipelineKey;

use crate::pipeline::variant::masked_tests::{device, masked_parts, plan};
use crate::pipeline::{PixelForm, ShaderBytecode, ShaderContainer};
use super::*;

fn host(stage: ShaderStage, bytes: &[u8]) -> ShaderBytecode<'_> {
    ShaderBytecode { stage, container: ShaderContainer::HostDxil, bytes }
}

fn named(plan: &GraphicsPipelinePlan<'_>) -> Option<PipelineKey> {
    graphics(plan, &Ids::of(plan.stages, plan.pixel)).map(|name| name.key)
}

/// The name holds every fact the host description is built from: equal
/// plans are equal, and a plan that differs in a stage, the pixel form, a
/// create fact or one state field is another create.
#[test]
fn the_name_is_every_fact_of_the_plan() {
    let device = device();
    let (root, _, vs, masked_ps, ps) = masked_parts(&device);
    let stages = [host(ShaderStage::Vertex, &vs), host(ShaderStage::Pixel, &ps)];
    let base = named(&plan(&root, &stages, 1)).expect("a keyed root names its plans");
    assert_eq!(named(&plan(&root, &stages, 1)), Some(base));
    let mut seen = vec![base];
    let mut apart = |inputs: Option<PipelineKey>, what: &str| {
        let inputs = inputs.unwrap_or_else(|| panic!("{what}: named"));
        assert!(!seen.contains(&inputs), "{what}: its own inputs");
        seen.push(inputs);
    };
    let other = [host(ShaderStage::Vertex, &vs), host(ShaderStage::Pixel, &masked_ps)];
    apart(named(&plan(&root, &other, 1)), "another pixel stage");
    apart(named(&plan(&root, &stages[..1], 1)), "no pixel stage");
    apart(named(&plan(&root, &stages, 4)), "sample count");
    let edit = |f: &dyn Fn(&mut GraphicsPipelinePlan<'_>)| {
        let mut p = plan(&root, &stages, 1);
        f(&mut p);
        named(&p)
    };
    apart(edit(&|p| p.pixel.quad_mask = true), "masked form");
    apart(edit(&|p| p.pixel.force_z_order = true), "force flag");
    apart(edit(&|p| p.pixel.mask_row = Some(0)), "position row");
    apart(edit(&|p| p.pixel.mesh_limit = true), "limited form");
    apart(edit(&|p| p.rasterizer_state.DepthBiasClamp = -0.0), "the bits of a float");
    apart(edit(&|p| p.rect_list = true), "rectangle list");
    apart(edit(&|p| p.depth_bounds = true), "depth bounds");
    apart(edit(&|p| p.sample_mask = 1), "sample mask");
    apart(edit(&|p| p.num_render_targets = 2), "target count");
    apart(edit(&|p| p.depth_stencil_state.StencilWriteMask = 3), "stencil write mask");
    apart(edit(&|p| p.blend_state.RenderTarget[0].RenderTargetWriteMask = 7), "write mask");
    apart(edit(&|p| p.rasterizer_state.DepthBias = 1), "depth bias");
    apart(edit(&|p| p.node_mask = 1), "node mask");
    let layout = [crate::pipeline::InputElement {
        semantic_name: "POSITION",
        semantic_index: 0,
        format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32G32B32_FLOAT,
        input_slot: 0,
        aligned_byte_offset: 0,
        input_slot_class: windows::Win32::Graphics::Direct3D12::D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA,
        instance_data_step_rate: 0,
    }];
    let mut with_layout = plan(&root, &stages, 1);
    with_layout.input_layout = &layout;
    apart(named(&with_layout), "input layout");
    // A compute plan of the same stage bytes is another create too.
    let cs = ComputePipelinePlan {
        root_signature: &root,
        stage: host(ShaderStage::Compute, &ps),
        node_mask: 0,
        flags: windows::Win32::Graphics::Direct3D12::D3D12_PIPELINE_STATE_FLAG_NONE,
        cached_pso: None,
    };
    let of_compute = || compute(&cs, &Ids::of(std::slice::from_ref(&cs.stage), PixelForm::default())).map(|name| name.key);
    let compute_inputs = of_compute();
    assert_eq!(of_compute(), compute_inputs);
    apart(compute_inputs, "compute");
}

/// A stage the seam did not name leaves the plan without a name.
#[test]
fn a_stage_without_an_identity_names_nothing() {
    let device = device();
    let (root, _, vs, _, ps) = masked_parts(&device);
    let mut stages = [host(ShaderStage::Vertex, &vs), host(ShaderStage::Pixel, &ps)];
    stages[1].container = ShaderContainer::Unknown;
    assert_eq!(named(&plan(&root, &stages, 1)), None);
}
