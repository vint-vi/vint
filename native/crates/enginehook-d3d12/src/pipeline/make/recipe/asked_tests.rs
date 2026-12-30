//! A recipe read back from its bytes is the create it was made of.

use crate::pipeline::variant::masked_tests::{device, masked_parts, plan};
use crate::pipeline::ShaderContainer;
use super::super::{Ids, compute as compute_name, graphics as graphics_name};
use super::*;

fn host(stage: ShaderStage, bytes: &[u8]) -> ShaderBytecode<'_> {
    ShaderBytecode { stage, container: ShaderContainer::HostDxil, bytes }
}

fn graphics_of(recipe: &Recipe) -> Graphics {
    let Some(Asked::Graphics(asked)) = read(&Recipe::from_bytes(recipe.bytes())) else { panic!("a graphics recipe") };
    *asked
}

/// Every field with a value of its own, so that two exchanged ones show.
#[test]
fn every_field_comes_back() {
    let device = device();
    let (root, _, vs, _, ps) = masked_parts(&device);
    let stages = [host(ShaderStage::Vertex, &vs), host(ShaderStage::Pixel, &ps)];
    let layout = [InputElement {
        semantic_name: "TEXCOORD",
        semantic_index: 1,
        format: DXGI_FORMAT(2),
        input_slot: 3,
        aligned_byte_offset: 4,
        input_slot_class: D3D12_INPUT_CLASSIFICATION(1),
        instance_data_step_rate: 6,
    }];
    let mut n = 0;
    let mut next = || {
        n += 1;
        n
    };
    let mut asked = plan(&root, &stages, 4);
    asked.input_layout = &layout;
    asked.pixel = PixelForm { force_z_order: true, mask_row: Some(5), ..asked.pixel };
    asked.depth_bounds = true;
    asked.blend_state.IndependentBlendEnable = BOOL(1);
    for target in &mut asked.blend_state.RenderTarget {
        *target = D3D12_RENDER_TARGET_BLEND_DESC {
            BlendEnable: BOOL(1),
            LogicOpEnable: BOOL(0),
            SrcBlend: D3D12_BLEND(next()),
            DestBlend: D3D12_BLEND(next()),
            BlendOp: D3D12_BLEND_OP(next()),
            SrcBlendAlpha: D3D12_BLEND(next()),
            DestBlendAlpha: D3D12_BLEND(next()),
            BlendOpAlpha: D3D12_BLEND_OP(next()),
            LogicOp: D3D12_LOGIC_OP(next()),
            RenderTargetWriteMask: next() as u8,
        };
    }
    asked.rasterizer_state = D3D12_RASTERIZER_DESC {
        FillMode: D3D12_FILL_MODE(next()),
        CullMode: D3D12_CULL_MODE(next()),
        FrontCounterClockwise: BOOL(1),
        DepthBias: -next(),
        DepthBiasClamp: -0.5,
        SlopeScaledDepthBias: 1.25,
        DepthClipEnable: BOOL(0),
        MultisampleEnable: BOOL(1),
        AntialiasedLineEnable: BOOL(0),
        ForcedSampleCount: 7,
        ConservativeRaster: D3D12_CONSERVATIVE_RASTERIZATION_MODE(next()),
    };
    let mut face = || D3D12_DEPTH_STENCILOP_DESC {
        StencilFailOp: D3D12_STENCIL_OP(next()),
        StencilDepthFailOp: D3D12_STENCIL_OP(next()),
        StencilPassOp: D3D12_STENCIL_OP(next()),
        StencilFunc: D3D12_COMPARISON_FUNC(next()),
    };
    asked.depth_stencil_state = D3D12_DEPTH_STENCIL_DESC {
        DepthEnable: BOOL(1),
        DepthWriteMask: D3D12_DEPTH_WRITE_MASK(0),
        DepthFunc: D3D12_COMPARISON_FUNC(5),
        StencilEnable: BOOL(1),
        StencilReadMask: 0xF0,
        StencilWriteMask: 0x0F,
        FrontFace: face(),
        BackFace: face(),
    };
    asked.sample_mask = 0x8000_0001;
    asked.strip_cut_value = D3D12_INDEX_BUFFER_STRIP_CUT_VALUE(2);
    asked.num_render_targets = 8;
    asked.render_target_formats = std::array::from_fn(|n| DXGI_FORMAT(20 + n as i32));
    asked.dsv_format = DXGI_FORMAT(40);
    asked.node_mask = 1;

    let ids = Ids::of(&stages, asked.pixel);
    let name = graphics_name(&asked, &ids).unwrap();
    let back = graphics_of(&name.recipe);
    assert_eq!(back.root, super::super::named_root(root.raw()).unwrap());
    let named = [(ShaderStage::Vertex, ids.get(0).unwrap()), (ShaderStage::Pixel, ids.get(1).unwrap())];
    assert_eq!(back.stages, named);
    let elements = back.elements();
    let again = back.plan(&root, &stages, &elements);
    assert_eq!(again, asked);
    assert_eq!(graphics_name(&again, &ids).unwrap().key, name.key);
}

#[test]
fn a_compute_recipe_comes_back() {
    let device = device();
    let (root, _, _, _, ps) = masked_parts(&device);
    let stage = host(ShaderStage::Compute, &ps);
    let asked = ComputePipelinePlan {
        root_signature: &root,
        stage,
        node_mask: 1,
        flags: D3D12_PIPELINE_STATE_FLAGS(1),
        cached_pso: None,
    };
    let ids = Ids::of(std::slice::from_ref(&stage), PixelForm::default());
    let name = compute_name(&asked, &ids).unwrap();
    let Some(Asked::Compute(back)) = read(&Recipe::from_bytes(name.recipe.bytes())) else { panic!("a compute recipe") };
    assert_eq!((back.stage, back.plan(&root, stage)), (ids.get(0).unwrap(), asked));
}

/// A damaged or foreign one is none: never a description of something else.
#[test]
fn a_recipe_cut_anywhere_or_with_more_is_none() {
    let device = device();
    let (root, _, vs, _, ps) = masked_parts(&device);
    let stages = [host(ShaderStage::Vertex, &vs), host(ShaderStage::Pixel, &ps)];
    let asked = plan(&root, &stages, 1);
    let name = graphics_name(&asked, &Ids::of(&stages, asked.pixel)).unwrap();
    let bytes = name.recipe.bytes();
    assert!((0..bytes.len()).all(|len| read(&Recipe::from_bytes(&bytes[..len])).is_none()));
    let mut more = bytes.to_vec();
    more.push(0);
    assert!(read(&Recipe::from_bytes(&more)).is_none());
    let mut other = bytes.to_vec();
    other[0] = 9;
    assert!(read(&Recipe::from_bytes(&other)).is_none(), "another kind");
}
