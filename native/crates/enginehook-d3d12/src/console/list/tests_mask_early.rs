//! What the early depth test changes in a masked pixel program of a pipeline
//! that writes no depth, drawn on WARP with half the target hidden: the colour
//! is the same, hidden pixels write their UAVs only when the test is late, and
//! an occlusion query counts masked-out pixels only when it is early.

use super::tests::{drop_proven, live_list};
use super::tests_quad_mask::{SIZE, native_of, read_back, readback, texture, transition};
use crate::pipeline::variant::masked_tests::plan;
use crate::pipeline::{GraphicsPipelinePlan, Pipeline, RootSignature, RootSignaturePlan, ShaderBytecode, ShaderContainer, ShaderStage};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_D32_FLOAT, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};

const SOURCE: &str = r#"
#define ROOT "UAV(u0), RootConstants(num32BitConstants=1, b0, space=57344)"
cbuffer Mask : register(b0, space57344) { uint mask; };
RWByteAddressBuffer Ran : register(u0);
[RootSignature(ROOT)]
float4 vs_main(uint id : SV_VertexID) : SV_Position {
    float2 uv = float2((id << 1) & 2, id & 2);
    return float4(uv * float2(2, -2) + float2(-1, 1), 0.5, 1);
}
ORDER
float4 ps_main(float4 pos : SV_Position) : SV_Target {
    uint place = (uint(pos.x) & 1) | ((uint(pos.y) & 1) << 1);
    if (((mask >> place) & 1) == 0) discard;
    Ran.InterlockedAdd(0, 1);
    return float4(1, 1, 1, 1);
}"#;

fn resource(device: &ID3D12Device, desc: &D3D12_RESOURCE_DESC, state: D3D12_RESOURCE_STATES) -> ID3D12Resource {
    let props = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let mut out: Option<ID3D12Resource> = None;
    unsafe { device.CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, desc, state, None, &mut out) }.expect("a resource");
    out.expect("a resource")
}

fn heap(device: &ID3D12Device, kind: D3D12_DESCRIPTOR_HEAP_TYPE) -> ID3D12DescriptorHeap {
    let desc = D3D12_DESCRIPTOR_HEAP_DESC { Type: kind, NumDescriptors: 1, ..Default::default() };
    unsafe { device.CreateDescriptorHeap(&desc) }.expect("a descriptor heap")
}

/// Draws under mask `0b0110` over a target whose left half is hidden; answers
/// which pixels are lit, how many ran to the UAV write, and what the occlusion
/// query counted.
fn drawn(early: bool) -> (Vec<bool>, u32, u64) {
    let device = crate::texture::gpu_detile::tests::warp_device();
    let source = SOURCE.replace("ORDER", if early { "[earlydepthstencil]" } else { "" });
    let compile = |entry, target| {
        crate::test_process::compiler::compile_hlsl(&source, "mask-early-test", entry, target, "test-compiler", "test-compile").expect("compiled")
    };
    let (vs, ps) = (compile("vs_main", "vs_5_1"), compile("ps_main", "ps_5_1"));
    let root = RootSignature::create(&device, &RootSignaturePlan::from_serialized(&vs).expect("the root signature")).expect("root");
    let stages = [
        ShaderBytecode { stage: ShaderStage::Vertex, bytes: &vs, container: ShaderContainer::HostDxil },
        ShaderBytecode { stage: ShaderStage::Pixel, bytes: &ps, container: ShaderContainer::HostDxil },
    ];
    let depth_stencil_state = D3D12_DEPTH_STENCIL_DESC {
        DepthEnable: true.into(),
        DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ZERO,
        DepthFunc: D3D12_COMPARISON_FUNC_LESS,
        ..Default::default()
    };
    let plan = GraphicsPipelinePlan { depth_stencil_state, dsv_format: DXGI_FORMAT_D32_FLOAT, ..plan(&root, &stages, 1) };
    let pipeline = Pipeline::create_graphics(&device, &plan).expect("the pipeline");

    let target = texture(&device);
    let one = DXGI_SAMPLE_DESC { Count: 1, Quality: 0 };
    let depth = resource(
        &device,
        &D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: u64::from(SIZE),
            Height: SIZE,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_D32_FLOAT,
            SampleDesc: one,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
            ..Default::default()
        },
        D3D12_RESOURCE_STATE_DEPTH_WRITE,
    );
    let ran = resource(
        &device,
        &D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: 16,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_UNKNOWN,
            SampleDesc: one,
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..Default::default()
        },
        D3D12_RESOURCE_STATE_COMMON,
    );
    let (colours, depths) = (heap(&device, D3D12_DESCRIPTOR_HEAP_TYPE_RTV), heap(&device, D3D12_DESCRIPTOR_HEAP_TYPE_DSV));
    let (rtv, dsv) = unsafe { (colours.GetCPUDescriptorHandleForHeapStart(), depths.GetCPUDescriptorHandleForHeapStart()) };
    unsafe {
        device.CreateRenderTargetView(&target, None, rtv);
        device.CreateDepthStencilView(&depth, None, dsv);
    }
    let mut queries: Option<ID3D12QueryHeap> = None;
    unsafe { device.CreateQueryHeap(&D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_OCCLUSION, Count: 1, NodeMask: 0 }, &mut queries) }.expect("queries");
    let queries = queries.expect("queries");
    let answers = readback(&device, 16);

    let (list, _allocator) = live_list(&device);
    let native = native_of(list);
    let side = SIZE as i32;
    let viewport = D3D12_VIEWPORT { Width: SIZE as f32, Height: SIZE as f32, MaxDepth: 1.0, ..Default::default() };
    unsafe {
        native.ClearRenderTargetView(rtv, &[0.0; 4], None);
        native.ClearDepthStencilView(dsv, D3D12_CLEAR_FLAG_DEPTH, 1.0, 0, None);
        let hidden = RECT { left: 0, top: 0, right: side / 2, bottom: side };
        native.ClearDepthStencilView(dsv, D3D12_CLEAR_FLAG_DEPTH, 0.0, 0, Some(&[hidden]));
        native.OMSetRenderTargets(1, Some(&rtv), false, Some(&dsv));
        native.RSSetViewports(&[viewport]);
        native.RSSetScissorRects(&[RECT { left: 0, top: 0, right: side, bottom: side }]);
        native.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        native.SetGraphicsRootSignature(root.raw());
        native.SetPipelineState(pipeline.raw());
        native.SetGraphicsRootUnorderedAccessView(0, ran.GetGPUVirtualAddress());
        native.SetGraphicsRoot32BitConstant(1, 0b0110, 0);
        native.BeginQuery(&queries, D3D12_QUERY_TYPE_OCCLUSION, 0);
        native.DrawInstanced(3, 1, 0, 0);
        native.EndQuery(&queries, D3D12_QUERY_TYPE_OCCLUSION, 0);
        native.ResolveQueryData(&queries, D3D12_QUERY_TYPE_OCCLUSION, 0, 1, &answers, 0);
        native.ResourceBarrier(&[transition(&ran, D3D12_RESOURCE_STATE_UNORDERED_ACCESS.0, D3D12_RESOURCE_STATE_COPY_SOURCE.0)]);
        native.CopyBufferRegion(&answers, 8, &ran, 0, 4);
    }
    let lit = read_back(&device, list, &target).iter().map(|pixel| pixel[0] != 0).collect();
    let mut data = std::ptr::null_mut();
    let (counted, ran) = unsafe {
        answers.Map(0, None, Some(&mut data)).expect("map");
        let both = (data.cast::<u64>().read_unaligned(), data.cast::<u32>().add(2).read_unaligned());
        answers.Unmap(0, None);
        both
    };
    drop_proven(list);
    (lit, ran, counted)
}

#[test]
fn a_masked_early_test_keeps_the_colour_and_stops_hidden_uav_writes() {
    let visible: Vec<bool> = (0..SIZE * SIZE)
        .map(|n| {
            let (x, y) = (n % SIZE, n / SIZE);
            x >= SIZE / 2 && 0b0110u32 >> ((x & 1) | (y & 1) << 1) & 1 == 1
        })
        .collect();
    let half = SIZE * SIZE / 2;
    let (lit, ran, counted) = drawn(true);
    assert_eq!(lit, visible);
    assert_eq!(ran, half / 2, "only the pixels the console runs");
    assert_eq!(counted, u64::from(half), "D3D12 counts at the early test, before the discard");
    let (lit, ran, counted) = drawn(false);
    assert_eq!(lit, visible);
    assert_eq!(ran, half, "tested late, hidden pixels write too");
    assert_eq!(counted, u64::from(half / 2));
}
