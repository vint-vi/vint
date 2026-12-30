//! Small ring records drawn directly: which bounds, the pipeline bound around
//! a limited draw (plain and masked, read back by colour), and the ring's
//! barriers widened on both sides.

use super::mesh_limit::*;
use super::tests::{as_this, drop_proven, live_list};
use super::tests_quad_mask::{SIZE, native_of, read_back, slot, texture};
use super::*;
use crate::pipeline::variant::masked_tests::{masked_parts, plan};
use crate::pipeline::{
    LimitedVariant, MaskedVariant, NO_WORDS_PARAM, Pipeline, PipelineObject, RootSignature, RootSignatureObject,
    ShaderBytecode, ShaderContainer, ShaderStage, TableCbvParams,
};
use super::indirect_mesh::with_ring_record;
use std::ffi::c_void;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_TYPE_RTV, D3D12_VIEWPORT, ID3D12DescriptorHeap,
};

#[test]
fn only_bounds_from_one_to_the_limit_are_small() {
    for (bound, want) in [(0, false), (1, true), (LIMITED_MOST, true), (LIMITED_MOST + 1, false), (u32::MAX, false)] {
        assert_eq!(small(bound), want, "bound {bound}");
    }
}

const BASE: u8 = 1;
const LIMITED: u8 = 2;
const MASKED: u8 = 3;
const LIMITED_MASKED: u8 = 4;
/// The record address's parameter index the root signature object answers. The
/// host signature here has none: no limited draw is recorded.
const PARAM: u32 = 7;
/// The first stage's name of the test's pipelines in the first-use record.
const NOTED: u64 = 0x11_417ed;

fn colour(value: u8) -> Vec<u8> {
    let src = format!("float4 ps_main(float4 pos : SV_Position) : SV_Target {{ return float4({value}.0 / 255, 0, 0, 1); }}");
    crate::test_process::compiler::compile_hlsl(&src, "limited-test", "ps_main", "ps_5_1", "compiler", "compile").expect("compiled")
}

#[test]
fn each_draw_around_a_limited_one_finds_its_own_pipeline() {
    let device = crate::texture::gpu_detile::tests::warp_device();
    let (root, index, vs, _, _) = masked_parts(&device);
    let pixels = [BASE, LIMITED, MASKED, LIMITED_MASKED].map(colour);
    let stages = |pixel: usize| {
        [
            ShaderBytecode { stage: ShaderStage::Vertex, bytes: &vs, container: ShaderContainer::HostDxil },
            ShaderBytecode { stage: ShaderStage::Pixel, bytes: &pixels[pixel], container: ShaderContainer::HostDxil },
        ]
    };
    let host = |pixel: usize| {
        PipelineObject::new(Pipeline::create_graphics(&device, &plan(&root, &stages(pixel), 1)).expect("a pipeline")).host().clone()
    };
    let object = |limited: Option<LimitedVariant>| {
        let base = Pipeline::create_graphics(&device, &plan(&root, &stages(0), 1)).expect("base");
        let masked = MaskedVariant::from_host_stages(&device, &plan(&root, &stages(2), 1));
        let programs = crate::measure::gpu_trail::Programs { front: NOTED, pixel: u64::from(limited.is_some()) };
        Box::into_raw(Box::new(PipelineObject::graphics(base, false, masked).with_limited(limited).with_programs(programs)))
    };
    let limited = object(Some(LimitedVariant::built(host(1), Some(host(3)))));
    let without = object(None);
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
        native.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    }
    // Every draw lands in its own 2x2 cell.
    let mut want = Vec::new();
    let mut cell = |colour: u8| {
        let (x, y) = (want.len() as i32 * 2 % SIZE as i32, want.len() as i32 * 2 / SIZE as i32 * 2);
        unsafe { native.RSSetScissorRects(&[RECT { left: x, top: y, right: x + 2, bottom: y + 2 }]) };
        want.push(colour);
    };
    // The pipeline the list holds, unseen by the console list.
    let held = || unsafe { native.DrawInstanced(3, 1, 0, 0) };
    // The title's next draw through its slot.
    let draw = || super::dispatch::draw_instanced(this, 3, 1, 0, 0);
    let limit = |bound| with_ring_record(bound, || super::quad_mask::limit(this, bound));
    let full = u64::MAX;
    let partial = 0xffff_ffff_0000_ffff;

    assert_eq!(sample_mask(this, full), S_OK);
    set_root(this, root_object.cast());
    set_pipeline(this, limited.cast());
    cell(BASE);
    draw();
    // The title's bind was before the execute: the execute binds.
    assert_eq!(limit(4), Ok(Some(PARAM)));
    cell(LIMITED);
    held();
    assert_eq!(limit(4), Ok(Some(PARAM)));
    cell(LIMITED);
    held();
    cell(BASE);
    draw();
    // The title's bind inside the ring's call takes the limited one at once.
    with_ring_record(4, || set_pipeline(this, limited.cast()));
    cell(LIMITED);
    held();
    // The mask changes under a limited pipeline, and back.
    assert_eq!(sample_mask(this, partial), S_OK);
    cell(LIMITED_MASKED);
    held();
    cell(MASKED);
    draw();
    assert_eq!(limit(LIMITED_MOST), Ok(Some(PARAM)));
    cell(LIMITED_MASKED);
    held();
    assert_eq!(sample_mask(this, full), S_OK);
    cell(LIMITED);
    held();
    // A bind outside the ring's call.
    set_pipeline(this, limited.cast());
    cell(BASE);
    held();
    // Records the plan leaves indirect change nothing.
    with_ring_record(LIMITED_MOST + 1, || set_pipeline(this, limited.cast()));
    assert_eq!(limit(LIMITED_MOST + 1), Ok(None));
    assert_eq!(limit(0), Ok(None));
    cell(BASE);
    held();
    with_ring_record(4, || set_pipeline(this, without.cast()));
    assert_eq!(limit(4), Ok(None));
    cell(BASE);
    held();
    assert!(!unsafe { &*list }.faulted());

    let got = read_back(&device, list, &target);
    for (n, want) in want.iter().enumerate() {
        let (x, y) = (n * 2 % SIZE as usize, n * 2 / SIZE as usize * 2);
        assert_eq!(got[y * SIZE as usize + x][0], *want, "draw {n}");
    }
    // The removal report has each form once, however often it was bound.
    use crate::pipeline::measure::first_used::{self, LIMITED as LIMIT, MASKED as MASK};
    let mut forms = first_used::forms_of(NOTED);
    forms.sort_unstable();
    assert_eq!(forms, [(0, 0), (1, 0), (1, LIMIT), (1, MASK), (1, LIMIT | MASK)]);
    drop_proven(list);
    for object in [limited, without] {
        // SAFETY: made above; the list that named it is gone.
        drop(unsafe { Box::from_raw(object) });
    }
    drop(unsafe { Box::from_raw(root_object) });
}

fn barrier(resource: *mut c_void, before: [u32; 2], after: [u32; 2]) -> ConsoleBuffer {
    ConsoleBuffer { sync: [before[0], after[0]], access: [before[1], after[1]], resource, offset: 0, size: u64::MAX }
}

/// The ring table is process-wide.
pub(super) static RINGS_ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[test]
fn a_rings_barriers_chain_in_the_widened_state() {
    let _one = RINGS_ONE_AT_A_TIME.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_BARRIER_ACCESS_INDIRECT_ARGUMENT, D3D12_BARRIER_ACCESS_SHADER_RESOURCE, D3D12_BARRIER_ACCESS_UNORDERED_ACCESS,
        D3D12_BARRIER_SYNC_ALL, D3D12_BARRIER_SYNC_EXECUTE_INDIRECT, D3D12_BARRIER_SYNC_SPLIT, D3D12_BARRIER_SYNC_VERTEX_SHADING,
    };
    let uav = [D3D12_BARRIER_SYNC_ALL.0 as u32, D3D12_BARRIER_ACCESS_UNORDERED_ACCESS.0 as u32];
    let indirect = [D3D12_BARRIER_SYNC_EXECUTE_INDIRECT.0 as u32, D3D12_BARRIER_ACCESS_INDIRECT_ARGUMENT.0 as u32];
    let wide = [
        indirect[0] | D3D12_BARRIER_SYNC_VERTEX_SHADING.0 as u32,
        indirect[1] | D3D12_BARRIER_ACCESS_SHADER_RESOURCE.0 as u32,
    ];
    let sides = |b: &ConsoleBuffer| ([b.sync[0], b.access[0]], [b.sync[1], b.access[1]]);
    forget_rings();
    let ring = |n: usize| (0x7e57_2000 + n * 0x100) as *mut c_void;
    for n in 0..3 {
        assert_eq!(register_ring(ring(n) as usize, 0x1000 * n as u64), Ok(()));
    }
    assert_eq!(register_ring(ring(1) as usize, 0x9000), Ok(()), "the same buffer again");
    assert_eq!(register_ring(ring(3) as usize, 0), Err(RINGS_FULL));
    assert_eq!(ring_address(ring(1) as usize), Some(0x9000));
    assert_eq!((ring_address(ring(3) as usize), ring_address(0)), (None, None));

    // Into the state, on to another reader's wait, and out: every state after
    // is the next state before.
    let chain = [barrier(ring(0), uav, indirect), barrier(ring(0), indirect, indirect), barrier(ring(0), indirect, uav)];
    for b in &chain {
        assert_eq!(widens(b, true), Ok(true));
    }
    let host = chain.map(|b| sides(&super::barrier_groups::host_buffer(&b)));
    assert_eq!(host, [(uav, wide), (wide, wide), (wide, uav)]);

    // Not the ring, or not its argument state: the title's record.
    for other in [barrier(ring(3), uav, indirect), barrier(ring(0), uav, uav)] {
        assert_eq!(widens(&other, true), Ok(false));
        assert_eq!(sides(&super::barrier_groups::host_buffer(&other)), sides(&other));
    }
    let split = [indirect[0] | D3D12_BARRIER_SYNC_SPLIT.0 as u32, indirect[1]];
    assert_eq!(widens(&barrier(ring(0), uav, split), true), Err(RING_SPLIT));
    assert_eq!(widens(&chain[0], false), Err(RING_COMPUTE));

    // The slot's check carries both answers.
    let group = |b: &ConsoleBuffer| ConsoleGroup { kind: super::barrier_groups::GROUP_BUFFER, count: 1, barriers: std::ptr::from_ref(b).cast() };
    // SAFETY: each group names its own live record.
    let check = |b: &ConsoleBuffer, direct| unsafe { super::barrier_groups::check(&[group(b)], direct) };
    assert!(check(&chain[0], true).expect("passes").ring);
    assert!(!check(&barrier(ring(3), uav, indirect), true).expect("passes").ring);
    assert_eq!(check(&chain[0], false).err().map(|r| r.shape), Some(RING_COMPUTE));
    forget_rings();
}

#[test]
fn the_ring_bound_holds_only_inside_its_execute() {
    use super::indirect_mesh::{host_records, ring_bound, with_host_records};
    assert_eq!(ring_bound(), None);
    let inside = with_ring_record(5, || (ring_bound(), host_records(), with_host_records(ring_bound), ring_bound()));
    assert_eq!(inside, (Some(5), true, None, Some(5)));
    assert_eq!((ring_bound(), host_records()), (None, false));
}
