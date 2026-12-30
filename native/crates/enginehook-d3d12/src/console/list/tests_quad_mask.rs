//! `OMSetSampleMaskX` (`+0x470`) and `SetPixelShaderDepthForceZOrderX`
//! (`+0x258`) on a live list: the plain pipeline for `-1`, the masked variant
//! and its root constant for a partial mask, drawn and read back.

use super::tests::{as_this, drop_proven, live_list, test_device};
use super::*;
use crate::pipeline::variant::masked_tests::{masked_parts, plan};
use crate::pipeline::{
    MaskedVariant, Pipeline, PipelineObject, RootSignatureObject, ShaderBytecode, ShaderContainer, ShaderStage,
};
use windows::Win32::Graphics::Direct3D12::{
    ID3D12CommandQueue, ID3D12DescriptorHeap, ID3D12Fence, ID3D12GraphicsCommandList, ID3D12Resource, D3D12_COMMAND_QUEUE_DESC,
    D3D12_CPU_PAGE_PROPERTY_UNKNOWN, D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
    D3D12_FENCE_FLAG_NONE, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT,
    D3D12_HEAP_TYPE_READBACK, D3D12_MEMORY_POOL_UNKNOWN, D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_BARRIER_0, D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
    D3D12_RESOURCE_BARRIER_FLAG_NONE, D3D12_RESOURCE_BARRIER_TYPE_TRANSITION, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
    D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_RENDER_TARGET,
    D3D12_RESOURCE_TRANSITION_BARRIER, D3D12_SUBRESOURCE_FOOTPRINT, D3D12_TEXTURE_COPY_LOCATION,
    D3D12_TEXTURE_COPY_LOCATION_0, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
    D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, D3D12_TEXTURE_LAYOUT_ROW_MAJOR, D3D12_VIEWPORT,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};
use windows::core::Interface;

#[test]
fn the_quad_mask_folds_bit_zero_of_each_lane() {
    assert_eq!(quad_mask::fold(u64::MAX), 0b1111);
    assert_eq!(quad_mask::fold(0xffff_ffff_0000_ffff), 0b1101, "pixel 1 (x1 y0) off");
    assert_eq!(quad_mask::fold(0x0000_ffff_ffff_ffff), 0b0111, "pixel 3 (x1 y1) off");
    assert_eq!(quad_mask::fold(0xffff_ffff_ffff_0000), 0b1110, "pixel 0 off");
    assert_eq!(quad_mask::fold(0xffff_0000_ffff_ffff), 0b1011, "pixel 2 off");
    // Only bit 0 of a lane is the 1x pixel's sample.
    assert_eq!(quad_mask::fold(0x0001_0001_0001_0001), 0b1111);
    assert_eq!(quad_mask::fold(0xfffe_fffe_fffe_fffe), 0);
}

type SampleMask = extern "system" fn(This, u64) -> HRESULT;
type ZOrder = extern "system" fn(This, i32) -> HRESULT;
type SetObject = extern "system" fn(This, This);

pub(super) fn sample_mask(this: This, mask: u64) -> HRESULT {
    let set: SampleMask = slot(console_slot::SAMPLE_MASK);
    set(this, mask)
}

pub(super) const SIZE: u32 = 8;

pub(crate) fn texture(device: &ID3D12Device) -> ID3D12Resource {
    let props = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(SIZE),
        Height: SIZE,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        ..Default::default()
    };
    let mut out: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_RENDER_TARGET, None, &mut out)
    }
    .expect("a render target");
    out.expect("a render target")
}

pub(super) fn readback(device: &ID3D12Device, bytes: u64) -> ID3D12Resource {
    let props = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_READBACK,
        CPUPageProperty: D3D12_CPU_PAGE_PROPERTY_UNKNOWN,
        MemoryPoolPreference: D3D12_MEMORY_POOL_UNKNOWN,
        ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_UNKNOWN,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut out: Option<ID3D12Resource> = None;
    unsafe { device.CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut out) }
        .expect("a readback buffer");
    out.expect("a readback buffer")
}

pub(super) fn transition(resource: &ID3D12Resource, before: i32, after: i32) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: unsafe { std::mem::transmute_copy(resource) },
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATES(before),
                StateAfter: windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATES(after),
            }),
        },
    }
}

/// Draws one full-screen triangle through the console slots with `mask`
/// (after a `-1`, as the engine starts) and answers which pixels were written.
fn draw_masked(mask: u64) -> Vec<bool> {
    // The engine's order: mask first (default), then root signature and
    // pipeline, then the per-draw mask.
    draw_with(|this, bind| {
        assert_eq!(sample_mask(this, u64::MAX), S_OK);
        bind(this);
        assert_eq!(sample_mask(this, mask), S_OK);
        assert_eq!(sample_mask(this, mask), S_OK, "the per-draw re-send is a compare");
    })
}

/// The same draw after the calls of `calls`, which is handed the bind of the
/// root signature and the pipeline.
pub(super) fn draw_with(calls: impl FnOnce(This, &dyn Fn(This))) -> Vec<bool> {
    let device = test_device();
    let (root, index, vs, ps, plain) = masked_parts(&device);
    let root_object = Box::into_raw(Box::new(RootSignatureObject::new(crate::pipeline::RootSignature::borrowed(root.raw()), index, crate::pipeline::NO_WORDS_PARAM, crate::pipeline::TableCbvParams::EMPTY)));
    let stages = [
        ShaderBytecode { stage: ShaderStage::Vertex, bytes: &vs, container: ShaderContainer::HostDxil },
        ShaderBytecode { stage: ShaderStage::Pixel, bytes: &ps, container: ShaderContainer::HostDxil },
    ];
    let plain_stages = [
        ShaderBytecode { stage: ShaderStage::Vertex, bytes: &vs, container: ShaderContainer::HostDxil },
        ShaderBytecode { stage: ShaderStage::Pixel, bytes: &plain, container: ShaderContainer::HostDxil },
    ];
    // The base pipeline's pixel program draws every pixel and never reads the
    // constant: a dropped pixel proves the masked variant was bound.
    let base = Pipeline::create_graphics(&device, &plan(&root, &plain_stages, 1)).expect("base");
    let variant = MaskedVariant::from_host_stages(&device, &plan(&root, &stages, 1));
    let object = Box::into_raw(Box::new(PipelineObject::graphics(base, false, variant)));

    let target = texture(&device);
    let mut heap: Option<ID3D12DescriptorHeap> = None;
    let heap_desc = D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV, NumDescriptors: 1, ..Default::default() };
    heap = Some(unsafe { device.CreateDescriptorHeap(&heap_desc) }.expect("rtv heap")).or(heap);
    let heap = heap.expect("rtv heap");
    let rtv = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
    unsafe { device.CreateRenderTargetView(&target, None, rtv) };

    let (list, _allocator) = live_list(&device);
    let this = as_this(list);
    let native = native_of(list);
    let set_root: SetObject = slot(console_slot::SET_GRAPHICS_ROOT_SIGNATURE);
    let set_pipeline: SetObject = slot(console_slot::SET_PIPELINE_STATE);
    let draw: extern "system" fn(This, u32, u32, u32, u32) = slot(console_slot::DRAW_INSTANCED);
    let z_order: ZOrder = slot(console_slot::SET_PIXEL_SHADER_DEPTH_FORCE_Z_ORDER_X);
    let viewport = D3D12_VIEWPORT { Width: SIZE as f32, Height: SIZE as f32, MaxDepth: 1.0, ..Default::default() };
    let scissor = windows::Win32::Foundation::RECT { left: 0, top: 0, right: SIZE as i32, bottom: SIZE as i32 };
    unsafe {
        native.ClearRenderTargetView(rtv, &[0.0; 4], None);
        native.OMSetRenderTargets(1, Some(&rtv), false, None);
        native.RSSetViewports(&[viewport]);
        native.RSSetScissorRects(&[scissor]);
        native.IASetPrimitiveTopology(windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    }
    calls(this, &|this| {
        set_root(this, root_object.cast());
        set_pipeline(this, object.cast());
        assert_eq!(z_order(this, 0), S_OK, "matches the pipeline's flag");
    });
    draw(this, 3, 1, 0, 0);
    assert!(!unsafe { &*list }.faulted());
    assert!(unsafe { &*object }.masked().created(), "the variant is built with its base");

    let lit = read_back(&device, list, &target).iter().map(|pixel| pixel[0] != 0).collect();
    drop_proven(list);
    drop(unsafe { Box::from_raw(object) });
    drop(unsafe { Box::from_raw(root_object) });
    lit
}

/// Copies `target` out, closes the list, runs it and answers its pixels.
pub(super) fn read_back(device: &ID3D12Device, list: *mut ConsoleList, target: &ID3D12Resource) -> Vec<[u8; 4]> {
    let native = native_of(list);
    let row_pitch = 256u32;
    let out = readback(device, u64::from(row_pitch * SIZE));
    let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
        Offset: 0,
        Footprint: D3D12_SUBRESOURCE_FOOTPRINT { Format: DXGI_FORMAT_R8G8B8A8_UNORM, Width: SIZE, Height: SIZE, Depth: 1, RowPitch: row_pitch },
    };
    unsafe {
        native.ResourceBarrier(&[transition(target, D3D12_RESOURCE_STATE_RENDER_TARGET.0, D3D12_RESOURCE_STATE_COPY_SOURCE.0)]);
        let dst = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&out),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
        };
        let src = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(target),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        native.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
    }
    unsafe { &mut *list }.close_native().expect("the recorded list closes");
    let queue: ID3D12CommandQueue =
        unsafe { device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()) }.expect("a direct queue");
    let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.expect("a fence");
    // One at a time: two queues that execute draws together end the process
    // inside WARP's pixel shader compiler, with plain D3D12 alone
    // (`test_process::plain_draws_on_two_queues_at_once`).
    static ONE_EXECUTE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let one = ONE_EXECUTE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    unsafe {
        queue.ExecuteCommandLists(&[Some(native.cast().expect("a command list"))]);
        queue.Signal(&fence, 1).expect("signal");
        while fence.GetCompletedValue() < 1 {
            std::thread::yield_now();
        }
    }
    drop(one);
    crate::texture::gpu_detile::tests::print_debug_messages(device);
    let mut pixels = Vec::new();
    unsafe {
        let mut data = std::ptr::null_mut();
        out.Map(0, None, Some(&mut data)).expect("map");
        for y in 0..SIZE {
            for x in 0..SIZE {
                let at = data.cast::<u8>().add((y * row_pitch + x * 4) as usize);
                pixels.push(at.cast::<[u8; 4]>().read_unaligned());
            }
        }
        out.Unmap(0, None);
    }
    pixels
}

/// The host list behind a console list.
pub(super) fn native_of(list: *mut ConsoleList) -> ID3D12GraphicsCommandList {
    match unsafe { &*list }.native() {
        Some(ListHandle::Direct(direct)) => direct.raw().clone(),
        _ => panic!("a direct list"),
    }
}

pub(super) fn slot<T>(offset: usize) -> T {
    let entry = TABLE.0[at(offset)];
    assert!(!entry.is_null(), "slot {offset:#x} has an entry");
    unsafe { std::mem::transmute_copy(&entry) }
}

#[test]
fn the_default_mask_draws_every_pixel_with_the_plain_pipeline() {
    assert!(draw_masked(u64::MAX).iter().all(|&on| on));
}

/// The flush sends a draw's mask after its pipeline: the mask a bind finds is
/// the last draw's.
#[test]
fn a_bind_under_the_last_draws_mask_takes_the_variant_only_at_a_masked_draw() {
    let partial = 0xffff_ffff_0000_ffffu64;
    let kept = draw_with(|this, bind| {
        assert_eq!(sample_mask(this, partial), S_OK);
        bind(this);
    });
    assert!(kept.iter().any(|&on| !on), "still partial at the draw: the variant");
    let plain = draw_with(|this, bind| {
        assert_eq!(sample_mask(this, partial), S_OK);
        bind(this);
        assert_eq!(sample_mask(this, u64::MAX), S_OK);
    });
    assert!(plain.iter().all(|&on| on), "full at the draw: the base");
    let other = draw_with(|this, bind| {
        assert_eq!(sample_mask(this, 0x0000_ffff_ffff_ffff), S_OK);
        bind(this);
        assert_eq!(sample_mask(this, partial), S_OK);
    });
    assert_eq!(other, kept, "another partial mask: the variant with the new one");
}

#[test]
fn a_partial_mask_draws_only_its_pixels_of_each_quad() {
    for mask in [0xffff_ffff_0000_ffffu64, 0x0000_ffff_ffff_ffff, 0xffff_0000_0000_ffff] {
        let bits = quad_mask::fold(mask);
        let lit = draw_masked(mask);
        for (n, &on) in lit.iter().enumerate() {
            let (x, y) = (n as u32 % SIZE, n as u32 / SIZE);
            let want = bits >> ((x & 1) | (y & 1) << 1) & 1 == 1;
            assert_eq!(on, want, "mask {mask:#018x}: pixel ({x}, {y})");
        }
    }
}
