//! A depth bias set in the list, drawn on the software adapter:
//! a pipeline that leaves its three values to the list, bound through the
//! title's slot with an object that has them, writes the very depth the
//! pipeline with the values baked in writes. The second draw tests for equal
//! depth, so a lit target is the proof bit for bit.

use super::super::tests::{as_this, drop_proven, live_list};
use super::super::tests_quad_mask::{SIZE, native_of, read_back, sample_mask, slot, texture};
use super::super::*;
use crate::pipeline::make::depth_bias::{Bias, settle, with_card};
use crate::pipeline::variant::masked_tests::{masked_parts, plan};
use crate::pipeline::{GraphicsPipelinePlan, MaskedVariant, Pipeline, PipelineObject, RootSignatureObject, ShaderBytecode, ShaderContainer, ShaderStage};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_D32_FLOAT, DXGI_SAMPLE_DESC};

type SetObject = extern "system" fn(This, This);

/// A triangle over the whole target whose depth rises with x, so that the
/// slope and the clamp both count.
const SOURCE: &str = r#"
float4 vs_main(uint id : SV_VertexID) : SV_Position {
    float2 uv = float2((id << 1) & 2, id & 2);
    return float4(uv * float2(2, -2) + float2(-1, 1), 0.2 + 0.2 * uv.x, 1);
}
float4 ps_main(float4 pos : SV_Position) : SV_Target { return float4(1, 1, 1, 1); }
[numthreads(1, 1, 1)] void cs_main() {}"#;

fn state(values: Bias) -> D3D12_RASTERIZER_DESC {
    D3D12_RASTERIZER_DESC {
        FillMode: D3D12_FILL_MODE_SOLID,
        CullMode: D3D12_CULL_MODE_NONE,
        DepthBias: values.bias as i32,
        DepthBiasClamp: values.clamp,
        SlopeScaledDepthBias: values.slope,
        DepthClipEnable: true.into(),
        ..Default::default()
    }
}

/// The software adapter on the runtime the product ships, and whether it sets
/// the depth bias in the list.
fn device() -> (ID3D12Device, bool) {
    let device = enginehook_contract::test_card::warp().shipped(env!("AGILITY_TEST_DIR")).device();
    let card = crate::device::DeviceInfo::from_device(&device).expect("the device's facts").depth_bias_in_list;
    (device, card)
}

/// A compute pipeline that does nothing, on `root`.
fn compute(device: &ID3D12Device, root: &crate::pipeline::RootSignature) -> ID3D12PipelineState {
    let code = crate::test_process::compiler::compile_hlsl(SOURCE, "depth-bias-test", "cs_main", "cs_5_1", "test-compiler", "test-compile").expect("compiled");
    let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
        // SAFETY: a borrowed copy of the pointer; the descriptor drops nothing.
        pRootSignature: unsafe { std::mem::transmute_copy(root.raw()) },
        CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
        ..Default::default()
    };
    // SAFETY: a live device; the code and the signature outlive the call.
    unsafe { device.CreateComputePipelineState(&desc) }.expect("a compute pipeline")
}

/// Writes the depth of the triangle with `written` baked into its pipeline,
/// then draws it again where the depth is equal, with the pipeline of `drawn`
/// made as a card that sets the bias in the list (`in_list`) makes it, bound
/// through the title's slot. With `own_pass`, a compute pass of ours comes
/// between that bind and the next one of the same object. Which pixels the
/// second draw lit.
fn equal_depth(device: &ID3D12Device, written: Bias, drawn: Bias, in_list: bool, own_pass: bool) -> Vec<bool> {
    let (root, index, ..) = masked_parts(device);
    let compile = |entry, target| crate::test_process::compiler::compile_hlsl(SOURCE, "depth-bias-test", entry, target, "test-compiler", "test-compile").expect("compiled");
    let (vs, ps) = (compile("vs_main", "vs_5_1"), compile("ps_main", "ps_5_1"));
    let stages = [
        ShaderBytecode { stage: ShaderStage::Vertex, bytes: &vs, container: ShaderContainer::HostDxil },
        ShaderBytecode { stage: ShaderStage::Pixel, bytes: &ps, container: ShaderContainer::HostDxil },
    ];
    let depth_state = |func, write| D3D12_DEPTH_STENCIL_DESC { DepthEnable: true.into(), DepthWriteMask: write, DepthFunc: func, ..Default::default() };
    let base = GraphicsPipelinePlan { dsv_format: DXGI_FORMAT_D32_FLOAT, ..plan(&root, &stages, 1) };

    // The first draw: depth only, the values in the pipeline.
    let mut silent = base.blend_state;
    silent.RenderTarget[0].RenderTargetWriteMask = 0;
    let writes = GraphicsPipelinePlan {
        blend_state: silent,
        rasterizer_state: state(written),
        depth_stencil_state: depth_state(D3D12_COMPARISON_FUNC_ALWAYS, D3D12_DEPTH_WRITE_MASK_ALL),
        ..base
    };
    let writes = PipelineObject::graphics(Pipeline::create_graphics(device, &writes).expect("the writing pipeline"), false, MaskedVariant::none());

    // The second: as the create slot makes it.
    let mut rasterizer = state(drawn);
    let mut flags = D3D12_PIPELINE_STATE_FLAG_NONE;
    let bias = settle(&mut rasterizer, &mut flags, in_list);
    assert_eq!(bias.is_some(), in_list);
    let tests = GraphicsPipelinePlan {
        rasterizer_state: rasterizer,
        flags,
        depth_stencil_state: depth_state(D3D12_COMPARISON_FUNC_EQUAL, D3D12_DEPTH_WRITE_MASK_ZERO),
        ..base
    };
    let tests = PipelineObject::graphics(Pipeline::create_graphics(device, &tests).expect("the testing pipeline"), false, MaskedVariant::none()).with_bias(bias);
    let (writes, tests) = (Box::into_raw(Box::new(writes)), Box::into_raw(Box::new(tests)));
    let root_object = Box::into_raw(Box::new(RootSignatureObject::new(crate::pipeline::RootSignature::borrowed(root.raw()), index, crate::pipeline::NO_WORDS_PARAM, crate::pipeline::TableCbvParams::EMPTY)));

    let target = texture(device);
    let props = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let depth_desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(SIZE),
        Height: SIZE,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_D32_FLOAT,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
        ..Default::default()
    };
    let mut depth: Option<ID3D12Resource> = None;
    unsafe { device.CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &depth_desc, D3D12_RESOURCE_STATE_DEPTH_WRITE, None, &mut depth) }.expect("a depth target");
    let depth = depth.expect("a depth target");
    let heap = |kind| {
        let desc = D3D12_DESCRIPTOR_HEAP_DESC { Type: kind, NumDescriptors: 1, ..Default::default() };
        unsafe { device.CreateDescriptorHeap::<ID3D12DescriptorHeap>(&desc) }.expect("a descriptor heap")
    };
    let (colours, depths) = (heap(D3D12_DESCRIPTOR_HEAP_TYPE_RTV), heap(D3D12_DESCRIPTOR_HEAP_TYPE_DSV));
    let (rtv, dsv) = unsafe { (colours.GetCPUDescriptorHandleForHeapStart(), depths.GetCPUDescriptorHandleForHeapStart()) };
    unsafe {
        device.CreateRenderTargetView(&target, None, rtv);
        device.CreateDepthStencilView(&depth, None, dsv);
    }

    let (list, _allocator) = live_list(device);
    let this = as_this(list);
    let native = native_of(list);
    let set_root: SetObject = slot(console_slot::SET_GRAPHICS_ROOT_SIGNATURE);
    let set_pipeline: SetObject = slot(console_slot::SET_PIPELINE_STATE);
    let draw: extern "system" fn(This, u32, u32, u32, u32) = slot(console_slot::DRAW_INSTANCED);
    let side = SIZE as i32;
    unsafe {
        native.ClearRenderTargetView(rtv, &[0.0; 4], None);
        native.ClearDepthStencilView(dsv, D3D12_CLEAR_FLAG_DEPTH, 1.0, 0, None);
        native.OMSetRenderTargets(1, Some(&rtv), false, Some(&dsv));
        native.RSSetViewports(&[D3D12_VIEWPORT { Width: SIZE as f32, Height: SIZE as f32, MaxDepth: 1.0, ..Default::default() }]);
        native.RSSetScissorRects(&[RECT { left: 0, top: 0, right: side, bottom: side }]);
        native.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    }
    // As the engine starts a list: every pixel of a quad.
    assert_eq!(sample_mask(this, u64::MAX), S_OK);
    set_root(this, root_object.cast());
    set_pipeline(this, writes.cast());
    draw(this, 3, 1, 0, 0);
    set_pipeline(this, tests.cast());
    // The engine's flush binds the pipeline again before a draw: the list
    // holds it and its values, and nothing is sent.
    set_pipeline(this, tests.cast());
    let own = own_pass.then(|| compute(device, &root));
    if let Some(own) = &own {
        // SAFETY: an open list; the pipeline lives until the list has run.
        unsafe { native.SetPipelineState(own) };
        super::super::own_compute_recorded(this).expect("the title's state is back");
        set_pipeline(this, tests.cast());
    }
    draw(this, 3, 1, 0, 0);
    assert!(!unsafe { &*list }.faulted());

    let lit = read_back(device, list, &target).iter().map(|pixel| pixel[0] != 0).collect();
    drop_proven(list);
    for object in [writes, tests] {
        drop(unsafe { Box::from_raw(object) });
    }
    drop(unsafe { Box::from_raw(root_object) });
    lit
}

/// A bias whose slope term is over its clamp on this triangle.
const SHADOW: Bias = Bias { bias: 1000.0, clamp: 0.01, slope: 1.5 };

#[test]
fn the_list_s_bias_writes_the_depth_the_pipeline_s_own_writes() {
    let (device, card) = device();
    let all = vec![true; (SIZE * SIZE) as usize];
    // The scene tells biases apart, with the values in both pipelines.
    with_card(false, || {
        assert_eq!(equal_depth(&device, SHADOW, SHADOW, false, false), all);
        assert!(!equal_depth(&device, SHADOW, Bias { clamp: 0.02, ..SHADOW }, false, false).contains(&true), "another clamp is another depth");
        assert!(!equal_depth(&device, SHADOW, Bias { bias: 0.0, clamp: 0.0, slope: 0.0 }, false, false).contains(&true), "no bias is another depth");
    });
    assert!(card, "the software adapter does not set a depth bias in the list: the rest of this test did not run");
    with_card(true, || {
        assert_eq!(equal_depth(&device, SHADOW, SHADOW, true, false), all, "the list's values give the pipeline's depth");
        assert!(!equal_depth(&device, SHADOW, Bias { clamp: 0.02, ..SHADOW }, true, false).contains(&true), "the object's values are the ones sent");
        assert!(!equal_depth(&device, SHADOW, Bias { slope: 0.1, clamp: 1.0, ..SHADOW }, true, false).contains(&true));
    });
}

/// A pass of ours leaves the list with the title's pipeline and its bias: the
/// title's next bind of the object the list already holds sends nothing.
#[test]
fn the_list_s_bias_is_back_after_a_compute_pass_of_ours() {
    let (device, card) = device();
    assert!(card, "the software adapter does not set a depth bias in the list: the test did not run");
    with_card(true, || {
        assert_eq!(equal_depth(&device, SHADOW, SHADOW, true, true), vec![true; (SIZE * SIZE) as usize]);
    });
}
