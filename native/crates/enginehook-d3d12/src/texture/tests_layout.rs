//! The one barrier model against the debug layer: textures created through
//! [`create_texture`] in the engine's initial layouts, the first-use discard
//! ([`layout::first_use`]), the title's first barrier from the created
//! layout, and the uploader's copy bracket, executed on a debug device (GPU
//! validation on). Any error or warning other than the barrier-only-list
//! hint fails. The debug layer is process-wide, so the test runs alone:
//! `cargo test -p enginehook-d3d12 --lib texture::tests_layout -- --ignored`.

use std::sync::Arc;

use enginehook_contract::plan::{Decode, Dimension, InitialLayout, Purpose, TextureFlags, TexturePlan, TextureShape};
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D12::*;

use super::*;

/// `ExecuteCommandLists` of a list holding only barriers: a hint.
const ONLY_BARRIERS: i32 = 1356;

pub(super) fn debug_device() -> (ID3D12Device, ID3D12InfoQueue) {
    enginehook_contract::test_card::warp().gpu_validation().device_and_messages()
}

/// `GetResourceAllocationInfo` refused 4 KiB placement: the allocator asks for it
/// (`resource/alloc/heaps.rs`) and places at 64 KiB on this answer.
const SMALL_PROBE_REFUSED: i32 = 1380;

pub(super) fn messages(queue: &ID3D12InfoQueue) -> Vec<String> {
    let mut out = Vec::new();
    for index in 0..unsafe { queue.GetNumStoredMessages() } {
        let mut len = 0usize;
        let _ = unsafe { queue.GetMessage(index, None, &mut len) };
        let mut storage = vec![0u64; len.div_ceil(8)];
        let message = storage.as_mut_ptr().cast::<D3D12_MESSAGE>();
        if unsafe { queue.GetMessage(index, Some(message), &mut len) }.is_ok() {
            let message = unsafe { &*message };
            if message.ID.0 == ONLY_BARRIERS || message.ID.0 == SMALL_PROBE_REFUSED || message.Severity.0 > D3D12_MESSAGE_SEVERITY_WARNING.0 {
                continue;
            }
            let text =
                unsafe { std::slice::from_raw_parts(message.pDescription, message.DescriptionByteLength.saturating_sub(1)) };
            out.push(format!("id={} {}", message.ID.0, String::from_utf8_lossy(text)));
        }
    }
    unsafe { queue.ClearStoredMessages() };
    out
}

fn plan(format: u32, flags: TextureFlags, layout: InitialLayout) -> TexturePlan {
    TexturePlan {
        shape: TextureShape { dimension: Dimension::Texture2D, width: 256, height: 256, depth_or_array: 1, mips: 1, samples: 1 },
        format,
        flags,
        purpose: Purpose::GpuOnly,
        decode: Decode::None,
        cast: 0,
        layout,
        clear: None,
    }
}

/// RGBA8, R32G8X24_TYPELESS (the depth host format).
const RGBA8: u32 = 28;
const DEPTH: u32 = 19;

#[test]
#[ignore = "enables the process-wide debug layer: run alone"]
fn the_layout_model_runs_clean_on_the_debug_layer() {
    let (device, info) = debug_device();
    let allocator = {
        use crate::device::DeviceInfo;
        use crate::resource::alloc::AllocatorConfig;
        let facts = DeviceInfo::from_device(&device).unwrap();
        Arc::new(Allocator::new(device.clone(), &facts, AllocatorConfig { block_bytes: 16 << 20 }).unwrap())
    };
    let rt = TextureFlags { render_target: true, ..Default::default() };
    let ds = TextureFlags { depth_stencil: true, ..Default::default() };
    let ds_only = TextureFlags { depth_stencil: true, deny_shader_resource: true, ..Default::default() };
    let companion = TextureFlags { depth_stencil: true, uav_companion: enginehook_contract::plan::UavCompanion::Depth, ..Default::default() };
    // (plan, the title's first barrier's after layout)
    let cases = [
        (plan(RGBA8, rt, InitialLayout::ShaderResource), D3D12_BARRIER_LAYOUT_RENDER_TARGET),
        (plan(RGBA8, rt, InitialLayout::RenderTarget), D3D12_BARRIER_LAYOUT_SHADER_RESOURCE),
        (plan(DEPTH, ds, InitialLayout::ShaderResource), D3D12_BARRIER_LAYOUT_DEPTH_STENCIL_WRITE),
        (plan(DEPTH, ds_only, InitialLayout::DepthStencilWrite), D3D12_BARRIER_LAYOUT_DEPTH_STENCIL_READ),
        // The companion case: host depth in COPY_DEST, the leave barrier's target half.
        (plan(DEPTH, companion, InitialLayout::UnorderedAccess), D3D12_BARRIER_LAYOUT_DEPTH_STENCIL_WRITE),
    ];
    let queue: ID3D12CommandQueue = unsafe {
        device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
    }
    .unwrap();
    let alloc: ID3D12CommandAllocator = unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.unwrap();
    let list: ID3D12GraphicsCommandList7 =
        unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None) }.unwrap();
    let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    let mut textures = Vec::new();
    for (p, _) in &cases {
        textures.push(create_texture(&allocator, p).unwrap_or_else(|r| panic!("{p:?}: {}", r.name())));
    }
    // A sampled texture the uploader fills twice (first from UNDEFINED, then
    // from its created layout), as `record_copies` brackets it.
    let sampled = create_texture(&allocator, &plan(RGBA8, TextureFlags::default(), InitialLayout::ShaderResource)).unwrap();
    assert_eq!(messages(&info), Vec::<String>::new(), "create");
    for (host, (p, first_after)) in textures.iter().zip(&cases) {
        let r = host.resource();
        let rest = layout::host_layout(p);
        let (init, used) = layout::first_use(r, layout::write_layout(p).unwrap(), rest);
        for barrier in &init[..used] {
            layout::record(&list, std::slice::from_ref(barrier));
        }
        // The title's first barrier names the created layout as its before.
        let title = layout::barrier(r, rest, *first_after, layout::ALL, D3D12_TEXTURE_BARRIER_FLAG_NONE);
        layout::record(&list, &[title]);
    }
    for start in [None, Some(sampled.layout())] {
        let (to_copy, back) = upload_barriers(sampled.resource(), true, 0, 1, start, sampled.layout());
        layout::record(&list, &to_copy);
        layout::record(&list, &back);
    }
    unsafe { list.Close() }.unwrap();
    unsafe { queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]) };
    unsafe { queue.Signal(&fence, 1) }.unwrap();
    while unsafe { fence.GetCompletedValue() } < 1 {
        std::thread::yield_now();
    }
    assert_eq!(messages(&info), Vec::<String>::new(), "record and execute");
    assert_eq!(layout::host_layout(&cases[4].0), D3D12_BARRIER_LAYOUT_COPY_DEST);
}

/// The light grid's two CPU fills in `COMMON` (`tests_cpu::light_grid_fills`)
/// on a debug device: every `LayoutBefore` matches the layout the texture is
/// in (GPU-based validation).
#[test]
#[ignore = "process-wide debug layer: run alone"]
fn the_light_grid_fills_pass_the_debug_layer() {
    let (device, info) = debug_device();
    let _ = super::tests_cpu::light_grid_fills(&device);
    assert_eq!(messages(&info), Vec::<String>::new(), "fills and engine barriers");
}

/// A companion that holds its content between two uses is created where a
/// leave puts it, unless the title starts the target in its UAV layout.
#[test]
fn a_held_companion_is_created_where_a_leave_leaves_it() {
    use enginehook_contract::plan::UavCompanion;
    let of = |kind, layout| {
        let flags = TextureFlags { depth_stencil: true, uav_companion: kind, ..Default::default() };
        super::layout::companion_layout(&plan(19, flags, layout))
    };
    assert_eq!(of(UavCompanion::DepthStencilHeld, InitialLayout::DepthStencilWrite), D3D12_BARRIER_LAYOUT_COPY_SOURCE);
    assert_eq!(of(UavCompanion::DepthStencilHeld, InitialLayout::UnorderedAccess), D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS);
    assert_eq!(of(UavCompanion::DepthStencil, InitialLayout::DepthStencilWrite), D3D12_BARRIER_LAYOUT_COMMON);
}
