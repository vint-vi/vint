//! The first-use discard of a placed RT/DS on the uploader's batch
//! ([`super::discard`]): recorded once at create, never for another plan,
//! at a value every engine queue's upload wait covers, and its layouts legal
//! for a compute queue that uses the texture after it.

use std::sync::Arc;

use enginehook_contract::plan::{Decode, Dimension, InitialLayout, Purpose, TextureFlags, TexturePlan, TextureShape};
use enginehook_contract::proof::DIRECT_ROUTE;
use windows::core::Interface;
use windows::Win32::Foundation::WAIT_OBJECT_0;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

use super::*;

const RGBA8: u32 = 28;
const DEPTH: u32 = 19;

fn plan(format: u32, flags: TextureFlags, layout: InitialLayout) -> TexturePlan {
    TexturePlan {
        shape: TextureShape { dimension: Dimension::Texture2D, width: 64, height: 64, depth_or_array: 1, mips: 1, samples: 1 },
        format,
        flags,
        purpose: Purpose::GpuOnly,
        decode: Decode::None,
        cast: 0,
        layout,
        clear: None,
    }
}

fn plain_device() -> ID3D12Device {
    enginehook_contract::test_card::warp().device()
}

fn allocator(device: &ID3D12Device) -> Arc<Allocator> {
    use crate::device::DeviceInfo;
    use crate::resource::alloc::AllocatorConfig;
    let facts = DeviceInfo::from_device(device).unwrap();
    Arc::new(Allocator::new(device.clone(), &facts, AllocatorConfig { block_bytes: 16 << 20 }).unwrap())
}

fn queue(device: &ID3D12Device, kind: D3D12_COMMAND_LIST_TYPE) -> ID3D12CommandQueue {
    // SAFETY: a plain queue create.
    unsafe { device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: kind, ..Default::default() }) }.unwrap()
}

fn fence(device: &ID3D12Device) -> ID3D12Fence {
    // SAFETY: a plain fence create.
    unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap()
}

fn reached(fence: &ID3D12Fence, value: u64, ms: u32) -> bool {
    // SAFETY: a fresh event handed to the fence and waited on once.
    unsafe {
        let event = CreateEventW(None, false, false, None).unwrap();
        fence.SetEventOnCompletion(value, event).unwrap();
        WaitForSingleObject(event, ms) == WAIT_OBJECT_0
    }
}

#[test]
fn only_a_target_records_its_discard_once_on_the_open_upload_batch() {
    let device = plain_device();
    let allocator = allocator(&device);
    let up = crate::resource::tests::bound_uploader(&device);
    let sampled = plan(RGBA8, TextureFlags::default(), InitialLayout::ShaderResource);
    let host = create_texture(&allocator, &sampled).unwrap();
    assert_eq!(discard::record(&up, host.resource(), &sampled), Ok(None), "no RT/DS: nothing to initialise");
    assert_eq!(up.open_value(), 0, "and no batch opened for it");

    let rt = TextureFlags { render_target: true, unordered_access: true, ..Default::default() };
    let ds = TextureFlags { depth_stencil: true, ..Default::default() };
    let target = plan(RGBA8, rt, InitialLayout::UnorderedAccess);
    let depth = plan(DEPTH, ds, InitialLayout::ShaderResource);
    let t = create_texture(&allocator, &target).unwrap();
    let d = create_texture(&allocator, &depth).unwrap();
    let first = discard::record(&up, t.resource(), &target).unwrap().expect("an RT is initialised");
    assert_eq!(first, up.open_value() | DIRECT_ROUTE, "on the open batch, at its value");
    let second = discard::record(&up, d.resource(), &depth).unwrap().expect("a DS is initialised");
    assert_eq!(second, first, "the same batch: no submission per discard");
    // What every engine queue runs after:
    // the batch is submitted and its value covered.
    let target_value = up.submit_open().unwrap();
    assert!(up.proof_of(first).1 <= target_value, "an engine submission after the create waits the discard");
    assert_eq!(up.open_value(), 0, "submitted once; nothing left for a later list to record");
    assert!(reached(up.proof_of(first).0, up.proof_of(first).1, 5_000));
}

/// A compute queue that GPU-waits the upload value (its submission's upload
/// wait) does not run before the batch carrying the discard: the upload queue
/// is held, the compute signal stays unreached, and passes once released.
#[test]
fn a_compute_submission_after_the_create_runs_after_the_discard() {
    let device = plain_device();
    let allocator = allocator(&device);
    let up = crate::resource::tests::bound_uploader(&device);
    let gate = fence(&device);
    let compute = queue(&device, D3D12_COMMAND_LIST_TYPE_COMPUTE);
    let _release = crate::test_gpu_release::GpuWaitRelease::new(&device).wait(&gate, 1).queue(up.timeline().queue_for_test(crate::resource::upload::Engine::Direct)).queue(&compute);
    up.timeline().hold_for_test(crate::resource::upload::Engine::Direct, &gate, 1);
    let rt = TextureFlags { render_target: true, unordered_access: true, ..Default::default() };
    let target = plan(RGBA8, rt, InitialLayout::UnorderedAccess);
    let t = create_texture(&allocator, &target).unwrap();
    let value = discard::record(&up, t.resource(), &target).unwrap().unwrap();
    up.submit_open().unwrap();
    let (fence_of, waited) = up.proof_of(value);
    let done = fence(&device);
    // SAFETY: live queues and fences; the GPU waits, the CPU does not.
    unsafe {
        compute.Wait(fence_of, waited).unwrap();
        compute.Signal(&done, 1).unwrap();
    }
    assert!(!reached(&done, 1, 100), "the compute queue waits the discard's batch");
    // SAFETY: a live fence, raised from the CPU.
    unsafe { gate.Signal(1) }.unwrap();
    assert!(reached(up.proof_of(value).0, up.proof_of(value).1, 5_000), "the discard ran");
    assert!(reached(&done, 1, 5_000), "then the compute submission");
}

/// The discard on the upload (direct) queue, then the title's first barrier
/// on a compute list from the created layout, on a debug device with GPU
/// validation: no message. Run alone (process-wide debug layer):
/// `cargo test -p enginehook-d3d12 --lib texture::tests_discard -- --ignored`.
#[test]
#[ignore = "enables the process-wide debug layer: run alone"]
fn the_discard_then_a_compute_first_use_runs_clean_on_the_debug_layer() {
    let (device, info) = super::tests_layout::debug_device();
    let allocator = allocator(&device);
    let up = crate::resource::tests::bound_uploader(&device);
    let rt = TextureFlags { render_target: true, unordered_access: true, ..Default::default() };
    let ds = TextureFlags { depth_stencil: true, ..Default::default() };
    // (plan, the compute list's first barrier after layout)
    let cases = [
        (plan(RGBA8, rt, InitialLayout::UnorderedAccess), D3D12_BARRIER_LAYOUT_SHADER_RESOURCE),
        (plan(RGBA8, rt, InitialLayout::ShaderResource), D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS),
        (plan(RGBA8, rt, InitialLayout::Common), D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS),
        (plan(DEPTH, ds, InitialLayout::ShaderResource), D3D12_BARRIER_LAYOUT_COMMON),
    ];
    let textures: Vec<_> = cases.iter().map(|(p, _)| create_texture(&allocator, p).unwrap()).collect();
    let mut last = 0;
    for (host, (p, _)) in textures.iter().zip(&cases) {
        last = discard::record(&up, host.resource(), p).unwrap().unwrap();
    }
    up.submit_open().unwrap();
    let (fence_of, waited) = up.proof_of(last);
    let compute = queue(&device, D3D12_COMMAND_LIST_TYPE_COMPUTE);
    // SAFETY: plain creates; the list is recorded, closed and executed once.
    let alloc: ID3D12CommandAllocator = unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_COMPUTE) }.unwrap();
    let list: ID3D12GraphicsCommandList7 =
        unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_COMPUTE, &alloc, None) }.unwrap();
    for (host, (p, after)) in textures.iter().zip(&cases) {
        let title = layout::barrier(host.resource(), layout::host_layout(p), *after, layout::ALL, D3D12_TEXTURE_BARRIER_FLAG_NONE);
        layout::record(&list, &[title]);
    }
    let done = fence(&device);
    unsafe {
        list.Close().unwrap();
        compute.Wait(fence_of, waited).unwrap();
        compute.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
        compute.Signal(&done, 1).unwrap();
    }
    assert!(reached(&done, 1, 5_000));
    assert_eq!(super::tests_layout::messages(&info), Vec::<String>::new(), "discard and compute first use");
}
