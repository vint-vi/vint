//! A graphics pipeline with a second form for a run's trial: the frame's side is
//! drawn at the title's bind and where a quad mask ends, and the masked variant
//! stays the title's on both sides.

use super::super::tests_quad_mask::{SIZE, native_of, read_back, sample_mask, slot, texture};
use super::super::*;
use super::{as_this, drop_proven, live_list};
use crate::pipeline::measure::tuned_twin::tests::{on_side, twin};
use crate::pipeline::variant::masked_tests::{masked_parts, plan};
use crate::pipeline::{
    MaskedVariant, NO_WORDS_PARAM, Pipeline, PipelineObject, RootSignature, RootSignatureObject, ShaderBytecode, ShaderContainer, ShaderStage,
    TableCbvParams,
};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::*;

const FULL_MASK: u64 = u64::MAX;
const PARTIAL_MASK: u64 = 0xffff_ffff_0000_ffff;
const OWN: u8 = 1;
const TWIN: u8 = 2;
const MASKED: u8 = 3;

#[test]
fn a_draw_has_the_form_of_the_frames_side() {
    let device = crate::texture::gpu_detile::tests::warp_device();
    let (root, index, vs, _, _) = masked_parts(&device);
    let made = |colour: u8| {
        let body = format!("float4 ps_main(float4 pos : SV_Position) : SV_Target {{ return float4({colour}.0 / 255, 0, 0, 1); }}");
        let pixel = crate::test_process::compiler::compile_hlsl(&body, "tuned-twin", "ps_main", "ps_5_1", "compiler", "compile").expect("compiled");
        let stage = |stage, bytes| ShaderBytecode { stage, bytes, container: ShaderContainer::HostDxil };
        Pipeline::create_graphics(&device, &plan(&root, &[stage(ShaderStage::Vertex, &vs), stage(ShaderStage::Pixel, &pixel)], 1)).expect("a pipeline")
    };
    let (variant, built) = MaskedVariant::late();
    built(PipelineObject::new(made(MASKED)).host().clone());
    let second = twin(PipelineObject::new(made(TWIN)).host().clone());
    let object = Box::into_raw(Box::new(PipelineObject::graphics(made(OWN), false, variant).with_twin(Some(second))));
    let signature = RootSignatureObject::new(RootSignature::borrowed(root.raw()), index, NO_WORDS_PARAM, TableCbvParams::EMPTY);
    let signature = Box::into_raw(Box::new(signature));

    let target = texture(&device);
    let desc = D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV, NumDescriptors: 1, ..Default::default() };
    // SAFETY: a live device and a complete description.
    let heap: ID3D12DescriptorHeap = unsafe { device.CreateDescriptorHeap(&desc) }.expect("rtv heap");
    let (list, _allocator) = live_list(&device);
    let this = as_this(list);
    let native = native_of(list);
    // SAFETY: a live open list, a live heap and target.
    unsafe {
        let rtv = heap.GetCPUDescriptorHandleForHeapStart();
        device.CreateRenderTargetView(&target, None, rtv);
        native.ClearRenderTargetView(rtv, &[0.0; 4], None);
        native.OMSetRenderTargets(1, Some(&rtv), false, None);
        native.RSSetViewports(&[D3D12_VIEWPORT { Width: SIZE as f32, Height: SIZE as f32, MaxDepth: 1.0, ..Default::default() }]);
        native.IASetPrimitiveTopology(windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    }
    slot::<extern "system" fn(This, This)>(console_slot::SET_GRAPHICS_ROOT_SIGNATURE)(this, signature.cast());
    let bind = || slot::<extern "system" fn(This, This)>(console_slot::SET_PIPELINE_STATE)(this, object.cast());
    // One draw into the step's own 2x2 cell.
    let mut want = Vec::new();
    let mut draw = |colour: u8| {
        let (x, y) = (want.len() as i32 * 2 % SIZE as i32, want.len() as i32 * 2 / SIZE as i32 * 2);
        // SAFETY: the live open list.
        unsafe { native.RSSetScissorRects(&[RECT { left: x, top: y, right: x + 2, bottom: y + 2 }]) };
        slot::<extern "system" fn(This, u32, u32, u32, u32)>(console_slot::DRAW_INSTANCED)(this, 3, 1, 0, 0);
        want.push(colour);
    };
    for (on, plain) in [(false, OWN), (true, TWIN), (false, OWN)] {
        on_side(on, || {
            assert_eq!(sample_mask(this, FULL_MASK), S_OK);
            bind();
            draw(plain);
            assert_eq!(sample_mask(this, PARTIAL_MASK), S_OK);
            draw(MASKED);
            assert_eq!(sample_mask(this, FULL_MASK), S_OK);
            draw(plain);
            // The title's order: the bind under the last draw's mask, then the mask.
            assert_eq!(sample_mask(this, PARTIAL_MASK), S_OK);
            bind();
            assert_eq!(sample_mask(this, FULL_MASK), S_OK);
            draw(plain);
        });
    }
    // SAFETY: the live list.
    assert!(!unsafe { &*list }.faulted());
    let got = read_back(&device, list, &target);
    for (n, want) in want.iter().enumerate() {
        let (x, y) = (n * 2 % SIZE as usize, n * 2 / SIZE as usize * 2);
        assert_eq!(got[y * SIZE as usize + x][0], *want, "step {n}");
    }
    drop_proven(list);
    drop(heap);
    // SAFETY: each made by `Box::into_raw`; the list that named it is gone.
    unsafe {
        drop(Box::from_raw(object));
        drop(Box::from_raw(signature));
    }
}
