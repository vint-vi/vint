//! A limited variant that is not there yet: the draw keeps its
//! `ExecuteIndirect` with the pipeline the title bound, and the image is the
//! one the limited draw gives once the variant exists.

use super::indirect_mesh::{note_signature, with_ring_record};
use super::mesh_limit::{LIMITED_MOST, forget_rings, register_ring};
use super::tests::{as_this, drop_proven, live_list};
use super::tests_mesh_limit::RINGS_ONE_AT_A_TIME;
use super::tests_quad_mask::{SIZE, native_of, read_back, slot, texture};
use super::*;
use crate::pipeline::variant::masked_tests::{masked_parts, plan};
use crate::pipeline::{
    LimitedVariant, MaskedVariant, NO_WORDS_PARAM, Pipeline, PipelineObject, RootSignature, RootSignatureObject, RootSignaturePlan,
    ShaderBytecode, ShaderContainer, ShaderStage, TableCbvParams,
};
use crate::resource::buffer::committed_buffer;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

#[path = "../../../build_replacements.rs"]
#[allow(dead_code)]
mod table;

const FULL_MASK: u64 = u64::MAX;
/// Pixel 1 (`x1 y0`) of each quad off.
const PARTIAL_MASK: u64 = 0xffff_ffff_0000_ffff;

fn drop_objects<T>(objects: impl IntoIterator<Item = *mut T>) {
    for object in objects {
        // SAFETY: each made by `Box::into_raw`; the list that named it is gone.
        drop(unsafe { Box::from_raw(object) });
    }
}

/// Every step of a list whose variants appear while it records: which host
/// pipeline it holds, by the colour a draw leaves.
#[test]
fn a_list_goes_without_a_limited_variant_until_it_exists() {
    const BASE: u8 = 1;
    const LIMITED: u8 = 2;
    const MASKED: u8 = 3;
    const LIMITED_MASKED: u8 = 4;
    const PARAM: u32 = 7;
    let device = crate::texture::gpu_detile::tests::warp_device();
    let (root, index, vs, _, _) = masked_parts(&device);
    let pixels = [BASE, LIMITED, MASKED, LIMITED_MASKED].map(|value| {
        let src = format!("float4 ps_main(float4 pos : SV_Position) : SV_Target {{ return float4({value}.0 / 255, 0, 0, 1); }}");
        crate::test_process::compiler::compile_hlsl(&src, "late-test", "ps_main", "ps_5_1", "compiler", "compile").expect("compiled")
    });
    let stages = |pixel: usize| {
        [
            ShaderBytecode { stage: ShaderStage::Vertex, bytes: &vs, container: ShaderContainer::HostDxil },
            ShaderBytecode { stage: ShaderStage::Pixel, bytes: &pixels[pixel], container: ShaderContainer::HostDxil },
        ]
    };
    let host = |pixel: usize| {
        PipelineObject::new(Pipeline::create_graphics(&device, &plan(&root, &stages(pixel), 1)).expect("a pipeline")).host().clone()
    };
    let (late, plain_built, masked_built) = LimitedVariant::late();
    let base = Pipeline::create_graphics(&device, &plan(&root, &stages(0), 1)).expect("base");
    let masked = MaskedVariant::from_host_stages(&device, &plan(&root, &stages(2), 1));
    let object = Box::into_raw(Box::new(PipelineObject::graphics(base, false, masked).with_limited(Some(late))));
    let root_object = Box::into_raw(Box::new(
        RootSignatureObject::new(RootSignature::borrowed(root.raw()), index, NO_WORDS_PARAM, TableCbvParams::EMPTY).with_mesh_limit_param(PARAM),
    ));

    let target = texture(&device);
    let desc = D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV, NumDescriptors: 1, ..Default::default() };
    // SAFETY: a live device and complete descriptions, here and below.
    let heap: ID3D12DescriptorHeap = unsafe { device.CreateDescriptorHeap(&desc) }.expect("rtv heap");
    let rtv = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
    unsafe { device.CreateRenderTargetView(&target, None, rtv) };
    let (list, _allocator) = live_list(&device);
    let this = as_this(list);
    let native = native_of(list);
    let set_root: extern "system" fn(This, This) = slot(console_slot::SET_GRAPHICS_ROOT_SIGNATURE);
    let set_pipeline: extern "system" fn(This, This) = slot(console_slot::SET_PIPELINE_STATE);
    let sample_mask: extern "system" fn(This, u64) -> HRESULT = slot(console_slot::SAMPLE_MASK);
    unsafe {
        native.ClearRenderTargetView(rtv, &[0.0; 4], None);
        native.OMSetRenderTargets(1, Some(&rtv), false, None);
        native.RSSetViewports(&[D3D12_VIEWPORT { Width: SIZE as f32, Height: SIZE as f32, MaxDepth: 1.0, ..Default::default() }]);
        native.IASetPrimitiveTopology(windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    }
    let mut want = Vec::new();
    // The pipeline the list holds, drawn into the step's own 2x2 cell.
    let mut holds = |colour: u8| {
        let (x, y) = (want.len() as i32 * 2 % SIZE as i32, want.len() as i32 * 2 / SIZE as i32 * 2);
        unsafe { native.RSSetScissorRects(&[RECT { left: x, top: y, right: x + 2, bottom: y + 2 }]) };
        unsafe { native.DrawInstanced(3, 1, 0, 0) };
        want.push(colour);
    };
    let limit = || with_ring_record(4, || super::quad_mask::limit(this, 4));

    assert_eq!(sample_mask(this, FULL_MASK), S_OK);
    set_root(this, root_object.cast());
    set_pipeline(this, object.cast());
    assert_eq!(limit(), Ok(None), "the record stays indirect");
    holds(BASE);
    with_ring_record(4, || set_pipeline(this, object.cast()));
    holds(BASE);
    assert_eq!(sample_mask(this, PARTIAL_MASK), S_OK);
    assert_eq!(limit(), Ok(None));
    holds(MASKED);

    // The plain one lands: full-mask records take it, masked ones still not.
    plain_built(host(1));
    assert_eq!(limit(), Ok(None));
    holds(MASKED);
    assert_eq!(sample_mask(this, FULL_MASK), S_OK);
    assert_eq!(limit(), Ok(Some(PARAM)));
    holds(LIMITED);
    // The mask turns partial while the limited one is bound: back to the
    // base's masked variant, for the indirect draw that follows.
    assert_eq!(sample_mask(this, PARTIAL_MASK), S_OK);
    holds(MASKED);
    assert_eq!(limit(), Ok(None));
    holds(MASKED);

    masked_built(host(3));
    assert_eq!(limit(), Ok(Some(PARAM)));
    holds(LIMITED_MASKED);
    // Both there: the change stays limited, as before.
    assert_eq!(sample_mask(this, FULL_MASK), S_OK);
    holds(LIMITED);
    assert_eq!(sample_mask(this, PARTIAL_MASK), S_OK);
    holds(LIMITED_MASKED);
    // SAFETY: the live list.
    assert!(!unsafe { &*list }.faulted());

    let got = read_back(&device, list, &target);
    for (n, want) in want.iter().enumerate() {
        let (x, y) = (n * 2 % SIZE as usize, n * 2 / SIZE as usize * 2);
        assert_eq!(got[y * SIZE as usize + x][0], *want, "step {n}");
    }
    drop_proven(list);
    drop_objects([object]);
    drop_objects([root_object]);
}

const ROOT: &str = "
[RootSignature(\"RootConstants(num32BitConstants=1, b0), SRV(t0)\")]
float4 main() : SV_Position { return 0; }";

/// Group `x` fills column `x` of 8, each with its own colour.
const MESH: &str = "
struct V { float4 pos : SV_Position; nointerpolation float shade : SHADE; };
#ifdef LIMITED
ByteAddressBuffer record : register(t0);
#endif
[outputtopology(\"triangle\")]
[numthreads(1, 1, 1)]
void main(uint3 g : SV_GroupID, out vertices V v[4], out indices uint3 t[2]) {
    bool drawn = true;
#ifdef LIMITED
    drawn = g.x < record.Load(0);
#endif
    SetMeshOutputCounts(drawn ? 4 : 0, drawn ? 2 : 0);
    if (!drawn) return;
    float l = g.x / 4.0 - 1.0, r = l + 0.25, s = (g.x + 1) / 16.0;
    v[0].pos = float4(l, 1, 0.5, 1); v[0].shade = s;
    v[1].pos = float4(r, 1, 0.5, 1); v[1].shade = s;
    v[2].pos = float4(l, -1, 0.5, 1); v[2].shade = s;
    v[3].pos = float4(r, -1, 0.5, 1); v[3].shade = s;
    t[0] = uint3(0, 1, 2);
    t[1] = uint3(2, 1, 3);
}";
const PIXEL: &str = "
float4 main(float4 pos : SV_Position, nointerpolation float shade : SHADE) : SV_Target {
#ifdef MASKED
    uint2 at = uint2(pos.xy) & 1;
    if (!(mask >> (at.x | at.y << 1) & 1)) discard;
#endif
    return float4(shade, 1, 0, 1);
}";

pub(super) fn compiled(source: &str, stage: u8) -> Vec<u8> {
    let dxc = table::find_dxc().expect("the pinned dxc (docs/building.md)");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("shader.hlsl");
    std::fs::write(&path, source).unwrap();
    table::compile(&dxc, &path, stage, &dir.path().join("shader.dxil")).unwrap()
}

/// One title draw, through the list's own slots, with the variants there and
/// not there: every pixel equal.
#[test]
fn the_image_is_the_same_before_and_after_the_variant_exists() {
    let _one = RINGS_ONE_AT_A_TIME.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let device = crate::texture::gpu_detile::tests::warp_device();
    let blob = crate::test_process::compiler::compile_hlsl(ROOT, "late-root", "main", "vs_5_1", "compiler", "compile").expect("compiled");
    let root = RootSignature::create(&device, &RootSignaturePlan::from_serialized(&blob).expect("RTS0")).expect("root signature");
    let mesh = [compiled(MESH, 7), compiled(&format!("#define LIMITED\n{MESH}"), 7)];
    let pixel = [compiled(PIXEL, 6), compiled(&format!("#define MASKED\ncbuffer M : register(b0) {{ uint mask; }};\n{PIXEL}"), 6)];
    let stages = |limited: usize, masked: usize| {
        [
            ShaderBytecode { stage: ShaderStage::Mesh, bytes: &mesh[limited], container: ShaderContainer::HostDxil },
            ShaderBytecode { stage: ShaderStage::Pixel, bytes: &pixel[masked], container: ShaderContainer::HostDxil },
        ]
    };
    let made = |limited, masked| Pipeline::create_graphics(&device, &plan(&root, &stages(limited, masked), 1)).expect("a mesh pipeline");
    let object = |limited| {
        let masked = MaskedVariant::from_host_stages(&device, &plan(&root, &stages(0, 1), 1));
        Box::into_raw(Box::new(PipelineObject::graphics(made(0, 0), false, masked).with_limited(Some(limited))))
    };
    let host = |limited, masked| PipelineObject::new(made(limited, masked)).host().clone();
    let (late, _plain, _masked) = LimitedVariant::late();
    let there = object(LimitedVariant::built(host(1, 0), Some(host(1, 1))));
    let late = object(late);
    let root_object = Box::into_raw(Box::new(
        RootSignatureObject::new(RootSignature::borrowed(root.raw()), 0, NO_WORDS_PARAM, TableCbvParams::EMPTY).with_mesh_limit_param(1),
    ));

    let argument = D3D12_INDIRECT_ARGUMENT_DESC { Type: D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH_MESH, ..Default::default() };
    let desc = D3D12_COMMAND_SIGNATURE_DESC { ByteStride: 12, NumArgumentDescs: 1, pArgumentDescs: &argument, NodeMask: 0 };
    let mut signature: Option<ID3D12CommandSignature> = None;
    // SAFETY: a live device and complete descriptions, here and below.
    unsafe { device.CreateCommandSignature(&desc, None, &mut signature) }.expect("a command signature");
    let signature = signature.expect("a command signature");
    // The table is process-wide, and another test fills it for a moment.
    while note_signature(signature.as_raw() as usize, true).is_err() {
        std::thread::yield_now();
    }
    // Upload memory is readable as arguments and as a shader resource.
    let ring = committed_buffer(&device, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ, 4096, D3D12_RESOURCE_FLAG_NONE).unwrap();
    forget_rings();
    register_ring(ring.as_raw() as usize, unsafe { ring.GetGPUVirtualAddress() }).expect("a ring");

    let set_root: extern "system" fn(This, This) = slot(console_slot::SET_GRAPHICS_ROOT_SIGNATURE);
    let set_pipeline: extern "system" fn(This, This) = slot(console_slot::SET_PIPELINE_STATE);
    let sample_mask: extern "system" fn(This, u64) -> HRESULT = slot(console_slot::SAMPLE_MASK);
    // `x` groups of at most `bound`, drawn by `object` under `mask`.
    let draw = |object: *mut PipelineObject, mask: u64, x: u32, bound: u32| {
        const AT: usize = 48;
        unsafe {
            let mut at = std::ptr::null_mut();
            ring.Map(0, None, Some(&mut at)).unwrap();
            at.cast::<u8>().add(AT).cast::<[u32; 3]>().write_unaligned([x, 1, 1]);
            ring.Unmap(0, None);
        }
        let target = texture(&device);
        let desc = D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV, NumDescriptors: 1, ..Default::default() };
        let heap: ID3D12DescriptorHeap = unsafe { device.CreateDescriptorHeap(&desc) }.expect("rtv heap");
        let rtv = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
        unsafe { device.CreateRenderTargetView(&target, None, rtv) };
        let (list, _allocator) = live_list(&device);
        let this = as_this(list);
        let native = native_of(list);
        unsafe {
            native.ClearRenderTargetView(rtv, &[0.0; 4], None);
            native.OMSetRenderTargets(1, Some(&rtv), false, None);
            native.RSSetViewports(&[D3D12_VIEWPORT { Width: SIZE as f32, Height: SIZE as f32, MaxDepth: 1.0, ..Default::default() }]);
            native.RSSetScissorRects(&[RECT { left: 0, top: 0, right: SIZE as i32, bottom: SIZE as i32 }]);
        }
        assert_eq!(sample_mask(this, FULL_MASK), S_OK);
        set_root(this, root_object.cast());
        set_pipeline(this, object.cast());
        assert_eq!(sample_mask(this, mask), S_OK);
        let raw = |object: *mut std::ffi::c_void| -> This { object.cast_const().cast() };
        with_ring_record(bound, || {
            super::work::execute_indirect(this, raw(signature.as_raw()), 1, raw(ring.as_raw()), AT as u64, std::ptr::null(), 0);
        });
        assert!(!unsafe { &*list }.faulted());
        let limited = unsafe { &*list }.draw.unsettled();
        let image = read_back(&device, list, &target);
        drop_proven(list);
        (limited, image)
    };
    for mask in [FULL_MASK, PARTIAL_MASK] {
        for (x, bound) in [(0, 4), (1, 4), (3, 4), (8, 8), (5, LIMITED_MOST)] {
            let what = format!("mask {mask:#x}, {x} of {bound} groups");
            let (direct, after) = draw(there, mask, x, bound);
            let (waiting, before) = draw(late, mask, x, bound);
            assert!(direct && !waiting, "{what}: each took its own arm");
            assert_eq!(before, after, "{what}");
            for (at, pixel) in after.iter().enumerate() {
                let (column, row) = (at as u32 % SIZE, at as u32 / SIZE);
                let kept = mask == FULL_MASK || (column & 1, row & 1) != (1, 0);
                assert_eq!(pixel[1] == 0xFF, column < x && kept, "{what}: pixel {column},{row}");
            }
        }
    }
    forget_rings();
    note_signature(signature.as_raw() as usize, false).unwrap();
    drop_objects([there, late]);
    drop_objects([root_object]);
}
