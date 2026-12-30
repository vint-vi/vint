//! A masked draw whose variant is not there yet: each of the four draw slots
//! leaves it out, records nothing, and the list draws on as if the call had
//! not come.

use super::tests::{as_this, drop_proven, live_list};
use super::tests_mesh_limit_late::compiled;
use super::tests_quad_mask::{SIZE, native_of, read_back, readback, sample_mask, slot, texture};
use super::*;
use crate::pipeline::variant::masked_tests::{masked_parts, plan};
use crate::pipeline::{
    MaskedVariant, NO_WORDS_PARAM, Pipeline, PipelineObject, RootSignature, RootSignatureObject, ShaderBytecode, ShaderContainer, ShaderStage,
    TableCbvParams,
};
use crate::resource::buffer::committed_buffer;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_UINT;
use windows::core::Interface;

const FULL_MASK: u64 = u64::MAX;
const PARTIAL_MASK: u64 = 0xffff_ffff_0000_ffff;
const BASE: u8 = 1;
const MASKED: u8 = 3;
/// What the clear leaves: the draw was left out.
const NOTHING: u8 = 0;

const MESH: &str = "
struct V { float4 pos : SV_Position; };
[outputtopology(\"triangle\")]
[numthreads(1, 1, 1)]
void main(out vertices V v[3], out indices uint3 t[1]) {
    SetMeshOutputCounts(3, 1);
    v[0].pos = float4(-1, 1, 0.5, 1);
    v[1].pos = float4(3, 1, 0.5, 1);
    v[2].pos = float4(-1, -3, 0.5, 1);
    t[0] = uint3(0, 1, 2);
}";

#[derive(Clone, Copy, Debug, PartialEq)]
enum Slot {
    Draw,
    Indexed,
    Indirect,
    Mesh,
}

fn raw(object: *mut std::ffi::c_void) -> This {
    object.cast_const().cast()
}

/// One list whose bound pipeline's masked variant appears half way.
fn left_out_until_there(kind: Slot) {
    let device = crate::texture::gpu_detile::tests::warp_device();
    let (root, index, vs, _, _) = masked_parts(&device);
    let mesh = kind == Slot::Mesh;
    let front = if mesh { compiled(MESH, 7) } else { vs };
    let pixels = [BASE, MASKED].map(|value| {
        let body = format!("(float4 pos : SV_Position) : SV_Target {{ return float4({value}.0 / 255, 0, 0, 1); }}");
        if mesh {
            return compiled(&format!("float4 main{body}"), 6);
        }
        crate::test_process::compiler::compile_hlsl(&format!("float4 ps_main{body}"), "mask-late", "ps_main", "ps_5_1", "compiler", "compile").expect("compiled")
    });
    let made = |pixel: usize| {
        let front_stage = if mesh { ShaderStage::Mesh } else { ShaderStage::Vertex };
        let stages = [
            ShaderBytecode { stage: front_stage, bytes: &front, container: ShaderContainer::HostDxil },
            ShaderBytecode { stage: ShaderStage::Pixel, bytes: &pixels[pixel], container: ShaderContainer::HostDxil },
        ];
        Pipeline::create_graphics(&device, &plan(&root, &stages, 1)).expect("a pipeline")
    };
    let (variant, built) = MaskedVariant::late();
    let masked = PipelineObject::new(made(1)).host().clone();
    let object = Box::into_raw(Box::new(PipelineObject::graphics(made(0), false, variant)));
    let root_object =
        Box::into_raw(Box::new(RootSignatureObject::new(RootSignature::borrowed(root.raw()), index, NO_WORDS_PARAM, TableCbvParams::EMPTY)));

    let target = texture(&device);
    // Upload memory is readable as indices and as arguments: 0 1 2, then a draw.
    let words = committed_buffer(&device, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ, 64, D3D12_RESOURCE_FLAG_NONE).unwrap();
    let argument = D3D12_INDIRECT_ARGUMENT_DESC { Type: D3D12_INDIRECT_ARGUMENT_TYPE_DRAW, ..Default::default() };
    let command = D3D12_COMMAND_SIGNATURE_DESC { ByteStride: 16, NumArgumentDescs: 1, pArgumentDescs: &argument, NodeMask: 0 };
    let mut signature: Option<ID3D12CommandSignature> = None;
    let desc = D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV, NumDescriptors: 1, ..Default::default() };
    let count = D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_OCCLUSION, Count: 2, NodeMask: 0 };
    let mut queries: Option<ID3D12QueryHeap> = None;
    // SAFETY: a live device and complete descriptions; the buffer holds 64 bytes.
    let (heap, rtv) = unsafe {
        let mut at = std::ptr::null_mut();
        words.Map(0, None, Some(&mut at)).unwrap();
        at.cast::<[u32; 8]>().write([0, 1, 2, 0, 3, 1, 0, 0]);
        words.Unmap(0, None);
        device.CreateCommandSignature(&command, None, &mut signature).expect("a command signature");
        device.CreateQueryHeap(&count, &mut queries).expect("queries");
        let heap: ID3D12DescriptorHeap = device.CreateDescriptorHeap(&desc).expect("rtv heap");
        let rtv = heap.GetCPUDescriptorHandleForHeapStart();
        device.CreateRenderTargetView(&target, None, rtv);
        (heap, rtv)
    };
    let (signature, queries) = (signature.expect("a command signature"), queries.expect("queries"));
    let samples = readback(&device, 16);

    let (list, _allocator) = live_list(&device);
    let this = as_this(list);
    let native = native_of(list);
    let set_root: extern "system" fn(This, This) = slot(console_slot::SET_GRAPHICS_ROOT_SIGNATURE);
    let set_pipeline: extern "system" fn(This, This) = slot(console_slot::SET_PIPELINE_STATE);
    // SAFETY: a live open list and live objects.
    unsafe {
        native.ClearRenderTargetView(rtv, &[0.0; 4], None);
        native.OMSetRenderTargets(1, Some(&rtv), false, None);
        native.RSSetViewports(&[D3D12_VIEWPORT { Width: SIZE as f32, Height: SIZE as f32, MaxDepth: 1.0, ..Default::default() }]);
        native.IASetPrimitiveTopology(windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        let view = D3D12_INDEX_BUFFER_VIEW { BufferLocation: words.GetGPUVirtualAddress(), SizeInBytes: 12, Format: DXGI_FORMAT_R32_UINT };
        native.IASetIndexBuffer(Some(&view));
    }
    // One call of the slot, into the step's own 2x2 cell.
    let mut want = Vec::new();
    let mut draw = |colour: u8| {
        let (x, y) = (want.len() as i32 * 2 % SIZE as i32, want.len() as i32 * 2 / SIZE as i32 * 2);
        // SAFETY: the live open list.
        unsafe { native.RSSetScissorRects(&[RECT { left: x, top: y, right: x + 2, bottom: y + 2 }]) };
        // SAFETY: as above, read on this thread only.
        let draws = || unsafe { &*list }.draws.load(Ordering::Relaxed);
        let before = draws();
        match kind {
            Slot::Draw => slot::<extern "system" fn(This, u32, u32, u32, u32)>(console_slot::DRAW_INSTANCED)(this, 3, 1, 0, 0),
            Slot::Indexed => {
                slot::<extern "system" fn(This, u32, u32, u32, i32, u32)>(console_slot::DRAW_INDEXED_INSTANCED)(this, 3, 1, 0, 0, 0);
            }
            Slot::Indirect => super::work::execute_indirect(this, raw(signature.as_raw()), 1, raw(words.as_raw()), 16, std::ptr::null(), 0),
            Slot::Mesh => slot::<extern "system" fn(This, u32, u32, u32)>(console_slot::DISPATCH_MESH)(this, 1, 1, 1),
        }
        assert_eq!(draws() - before, u32::from(colour != NOTHING), "{kind:?} step {}", want.len());
        want.push(colour);
    };
    let begin = |index| super::work::begin_query(this, raw(queries.as_raw()), 0, index);
    let end = |index| super::work::end_query(this, raw(queries.as_raw()), 0, index);

    assert_eq!(sample_mask(this, FULL_MASK), S_OK);
    set_root(this, root_object.cast());
    set_pipeline(this, object.cast());
    draw(BASE);
    assert_eq!(sample_mask(this, PARTIAL_MASK), S_OK);
    begin(0);
    draw(NOTHING);
    draw(NOTHING);
    end(0);
    // Full again: the plain pipeline is still the one the list holds.
    assert_eq!(sample_mask(this, FULL_MASK), S_OK);
    begin(1);
    draw(BASE);
    end(1);
    // The title's order: the bind under the last draw's mask, then the mask.
    assert_eq!(sample_mask(this, PARTIAL_MASK), S_OK);
    set_pipeline(this, object.cast());
    assert_eq!(sample_mask(this, 0x0000_ffff_ffff_ffff), S_OK);
    draw(NOTHING);
    built(masked);
    draw(MASKED);
    draw(MASKED);
    assert_eq!(sample_mask(this, FULL_MASK), S_OK);
    draw(BASE);
    assert_eq!(sample_mask(this, PARTIAL_MASK), S_OK);
    draw(MASKED);
    // SAFETY: the live list; live queries and a buffer of 16 bytes.
    unsafe {
        assert!(!(*list).faulted());
        native.ResolveQueryData(&queries, D3D12_QUERY_TYPE_OCCLUSION, 0, 2, &samples, 0);
    }

    let got = read_back(&device, list, &target);
    for (n, want) in want.iter().enumerate() {
        let (x, y) = (n * 2 % SIZE as usize, n * 2 / SIZE as usize * 2);
        assert_eq!(got[y * SIZE as usize + x][0], *want, "{kind:?} step {n}");
    }
    // SAFETY: the list has run; 16 bytes were resolved.
    let counted = unsafe {
        let mut at = std::ptr::null_mut();
        samples.Map(0, None, Some(&mut at)).expect("map");
        let counted = at.cast::<[u64; 2]>().read();
        samples.Unmap(0, None);
        counted
    };
    assert_eq!(counted, [0, 4], "{kind:?}: a query counts nothing for a draw left out");
    drop_proven(list);
    drop(heap);
    // SAFETY: each made by `Box::into_raw`; the list that named it is gone.
    unsafe {
        drop(Box::from_raw(object));
        drop(Box::from_raw(root_object));
    }
}

#[test]
fn a_masked_draw_is_left_out_until_its_variant_is_there() {
    [Slot::Draw, Slot::Indexed, Slot::Indirect].into_iter().for_each(left_out_until_there);
}

#[test]
fn a_masked_mesh_draw_is_left_out_until_its_variant_is_there() {
    left_out_until_there(Slot::Mesh);
}

/// `ExecuteIndirect` runs dispatches too: a pipeline the mask does not apply
/// to, as every compute one, always has what it draws with.
#[test]
fn a_pipeline_the_mask_does_not_apply_to_is_never_late() {
    assert!(matches!(MaskedVariant::none().ready(), Some(Ok(None))));
}
