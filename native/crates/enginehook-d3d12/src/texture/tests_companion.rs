//! The two-plane UAV companion copies against the debug layer: a D32S8 host
//! target (`R32G8X24_TYPELESS`) cleared through its DSV, both planes copied
//! into an R32_FLOAT and an R8_UINT companion (the enter copy of a
//! preserving companion), copied back (the leave copy), and the planes read
//! back. Any error or warning other than the barrier-only-list hint fails.
//! The debug layer is process-wide, so the test runs alone:
//! `cargo test -p enginehook-d3d12 --lib texture::tests_companion -- --ignored`.

use std::sync::Arc;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::core::Interface;

use super::*;

const ONLY_BARRIERS: i32 = 1356;
/// `ClearDepthStencilView` without a clear value at create: a speed hint.
const CLEAR_HINT: i32 = 821;
const SIZE: u32 = 64;

fn debug_device() -> (ID3D12Device, ID3D12InfoQueue) {
    enginehook_contract::test_card::warp().gpu_validation().device_and_messages()
}

fn messages(queue: &ID3D12InfoQueue) -> Vec<String> {
    let mut out = Vec::new();
    for index in 0..unsafe { queue.GetNumStoredMessages() } {
        let mut len = 0usize;
        let _ = unsafe { queue.GetMessage(index, None, &mut len) };
        let mut storage = vec![0u64; len.div_ceil(8)];
        let message = storage.as_mut_ptr().cast::<D3D12_MESSAGE>();
        if unsafe { queue.GetMessage(index, Some(message), &mut len) }.is_ok() {
            let message = unsafe { &*message };
            if message.ID.0 == ONLY_BARRIERS || message.ID.0 == CLEAR_HINT || message.Severity.0 > D3D12_MESSAGE_SEVERITY_WARNING.0 {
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

fn tex(format: DXGI_FORMAT, flags: D3D12_RESOURCE_FLAGS) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(SIZE),
        Height: SIZE,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: flags,
        ..Default::default()
    }
}

fn sub(resource: &ID3D12Resource, index: u32) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        pResource: std::mem::ManuallyDrop::new(Some(resource.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: index },
    }
}

fn readback(device: &ID3D12Device, len: u64) -> ID3D12Resource {
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: len,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut out: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut out)
    }
    .unwrap();
    out.unwrap()
}

#[test]
#[ignore = "enables the process-wide debug layer: run alone"]
fn both_planes_copy_to_and_from_their_companions_on_the_debug_layer() {
    let (device, info) = debug_device();
    let allocator = {
        use crate::device::DeviceInfo;
        use crate::resource::alloc::AllocatorConfig;
        let facts = DeviceInfo::from_device(&device).unwrap();
        Arc::new(Allocator::new(device.clone(), &facts, AllocatorConfig { block_bytes: 16 << 20 }).unwrap())
    };
    let target = allocator
        .create_placed_texture(&tex(DXGI_FORMAT_R32G8X24_TYPELESS, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL), D3D12_BARRIER_LAYOUT_DEPTH_STENCIL_WRITE, None, None)
        .unwrap();
    let depth = allocator
        .create_placed_texture(&tex(DXGI_FORMAT_R32_FLOAT, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS), D3D12_BARRIER_LAYOUT_COMMON, None, None)
        .unwrap();
    let stencil = allocator
        .create_placed_texture(&tex(DXGI_FORMAT_R8_UINT, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS), D3D12_BARRIER_LAYOUT_COMMON, None, None)
        .unwrap();
    let (t, d, s) = (&target.resource, &depth.resource, &stencil.resource);
    let heap: ID3D12DescriptorHeap = unsafe {
        device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_DSV, NumDescriptors: 1, ..Default::default() })
    }
    .unwrap();
    let dsv = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
    let view = D3D12_DEPTH_STENCIL_VIEW_DESC {
        Format: DXGI_FORMAT_D32_FLOAT_S8X24_UINT,
        ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2D,
        ..Default::default()
    };
    unsafe { device.CreateDepthStencilView(t, Some(&view), dsv) };
    let queue: ID3D12CommandQueue = unsafe {
        device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
    }
    .unwrap();
    let alloc: ID3D12CommandAllocator = unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.unwrap();
    let list: ID3D12GraphicsCommandList7 =
        unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None) }.unwrap();
    let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    use layout::{ALL, barrier, record};
    let none = D3D12_TEXTURE_BARRIER_FLAG_NONE;
    let (dsw, src, dst, ua, undefined) = (
        D3D12_BARRIER_LAYOUT_DEPTH_STENCIL_WRITE,
        D3D12_BARRIER_LAYOUT_COPY_SOURCE,
        D3D12_BARRIER_LAYOUT_COPY_DEST,
        D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS,
        D3D12_BARRIER_LAYOUT_UNDEFINED,
    );
    record(&list, &[barrier(t, undefined, dsw, ALL, D3D12_TEXTURE_BARRIER_FLAG_DISCARD)]);
    unsafe { list.ClearDepthStencilView(dsv, D3D12_CLEAR_FLAG_DEPTH | D3D12_CLEAR_FLAG_STENCIL, 0.25, 3, None) };
    // Enter (preserving): target -> COPY_SOURCE, companions -> COPY_DEST, copy in.
    record(&list, &[barrier(t, dsw, src, ALL, none), barrier(d, undefined, dst, ALL, none), barrier(s, undefined, dst, ALL, none)]);
    unsafe {
        list.CopyTextureRegion(&sub(d, 0), 0, 0, 0, &sub(t, 0), None);
        list.CopyTextureRegion(&sub(s, 0), 0, 0, 0, &sub(t, 1), None);
    }
    record(&list, &[barrier(t, src, dst, ALL, none), barrier(d, dst, ua, ALL, none), barrier(s, dst, ua, ALL, none)]);
    // Leave: companions -> COPY_SOURCE, copy out, target -> DEPTH_STENCIL_WRITE.
    record(&list, &[barrier(d, ua, src, ALL, none), barrier(s, ua, src, ALL, none)]);
    unsafe {
        list.CopyTextureRegion(&sub(t, 0), 0, 0, 0, &sub(d, 0), None);
        list.CopyTextureRegion(&sub(t, 1), 0, 0, 0, &sub(s, 0), None);
    }
    record(&list, &[barrier(t, dst, dsw, ALL, none)]);
    // Read both target planes back.
    record(&list, &[barrier(t, dsw, src, ALL, none)]);
    let desc = unsafe { t.GetDesc() };
    let mut prints = [D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); 2];
    let mut total = 0u64;
    unsafe { device.GetCopyableFootprints(&desc, 0, 2, 0, Some(prints.as_mut_ptr()), None, None, Some(&mut total)) };
    let buffer = readback(&device, total);
    for (index, print) in prints.iter().enumerate() {
        let to = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::ManuallyDrop::new(Some(buffer.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: *print },
        };
        unsafe { list.CopyTextureRegion(&to, 0, 0, 0, &sub(t, index as u32), None) };
    }
    unsafe { list.Close() }.unwrap();
    unsafe { queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]) };
    unsafe { queue.Signal(&fence, 1) }.unwrap();
    while unsafe { fence.GetCompletedValue() } < 1 {
        std::thread::yield_now();
    }
    assert_eq!(messages(&info), Vec::<String>::new(), "record and execute");
    let mut at: *mut core::ffi::c_void = std::ptr::null_mut();
    unsafe { buffer.Map(0, None, Some(&mut at)) }.unwrap();
    let bytes = unsafe { std::slice::from_raw_parts(at.cast::<u8>(), total as usize) };
    let d0 = prints[0].Offset as usize;
    let s0 = prints[1].Offset as usize;
    assert_eq!(f32::from_le_bytes(bytes[d0..d0 + 4].try_into().unwrap()), 0.25, "depth plane after the round trip");
    assert_eq!(bytes[s0], 3, "stencil plane after the round trip");
    unsafe { buffer.Unmap(0, None) };
    for placed in [target, depth, stencil] {
        allocator.free_placed(placed).unwrap();
    }
}

/// The D16S8 plan (`UavCompanion::DepthStencil`, host R32G8X24_TYPELESS)
/// through [`create_texture`]: both companions are placed and published, the
/// engine's plane UAVs land on them, and the target's DSV (118 -> 20) and
/// plane SRVs (119 -> 21, 120 -> 22) are valid on the host texture; the drop
/// unpublishes the pair.
#[test]
#[ignore = "enables the process-wide debug layer: run alone"]
fn a_d16s8_plan_books_both_companions_and_its_views_on_the_debug_layer() {
    use enginehook_contract::plan::{Decode, Dimension, InitialLayout, Purpose, TextureFlags, TexturePlan, TextureShape, UavCompanion};
    use enginehook_contract::texture::host_format;
    let (device, info) = debug_device();
    let allocator = {
        use crate::device::DeviceInfo;
        use crate::resource::alloc::AllocatorConfig;
        let facts = DeviceInfo::from_device(&device).unwrap();
        Arc::new(Allocator::new(device.clone(), &facts, AllocatorConfig { block_bytes: 16 << 20 }).unwrap())
    };
    let plan = TexturePlan {
        shape: TextureShape { dimension: Dimension::Texture2D, width: SIZE, height: SIZE, depth_or_array: 1, mips: 1, samples: 1 },
        format: UavCompanion::DepthStencil.target_format().unwrap(),
        flags: TextureFlags { depth_stencil: true, uav_companion: UavCompanion::DepthStencil, ..Default::default() },
        purpose: Purpose::GpuOnly,
        decode: Decode::None,
        cast: 0,
        layout: InitialLayout::ShaderResource,
        clear: None,
    };
    let host = create_texture(&allocator, &plan).unwrap_or_else(|r| panic!("{}", r.name()));
    let target = host.resource().as_raw();
    let pair = companion::of(target).expect("the pair is published");
    assert!(!pair.depth.is_null() && !pair.stencil.is_null() && pair.planes() == 2);
    let heap: ID3D12DescriptorHeap = unsafe {
        device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, NumDescriptors: 4, ..Default::default() })
    }
    .unwrap();
    let step = unsafe { device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) } as usize;
    let base = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
    let at = |i: usize| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: base.ptr + i * step };
    for (i, (format, plane)) in [(56, 0u32), (62, 1)].into_iter().enumerate() {
        let raw = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: DXGI_FORMAT(format),
            ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_UAV { MipSlice: 0, PlaneSlice: plane } },
        };
        let (resource, desc) = crate::descriptor::view::companion_uav_desc(&raw, &pair).unwrap();
        let resource = unsafe { ID3D12Resource::from_raw_borrowed(&resource) }.unwrap();
        unsafe { device.CreateUnorderedAccessView(resource, None, Some(&desc), at(i)) };
    }
    for (i, (console, plane)) in [(119u32, 0u32), (120, 1)].into_iter().enumerate() {
        let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT(host_format(console).unwrap() as i32),
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, PlaneSlice: plane, ResourceMinLODClamp: 0.0 },
            },
        };
        unsafe { device.CreateShaderResourceView(host.resource(), Some(&desc), at(2 + i)) };
    }
    let dsv_heap: ID3D12DescriptorHeap = unsafe {
        device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_DSV, NumDescriptors: 1, ..Default::default() })
    }
    .unwrap();
    let view = D3D12_DEPTH_STENCIL_VIEW_DESC {
        Format: DXGI_FORMAT(host_format(118).unwrap() as i32),
        ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2D,
        ..Default::default()
    };
    unsafe { device.CreateDepthStencilView(host.resource(), Some(&view), dsv_heap.GetCPUDescriptorHandleForHeapStart()) };
    assert_eq!(messages(&info), Vec::<String>::new(), "create and views");
    drop(host);
    assert!(companion::of(target).is_none(), "the drop unpublishes the pair");
}

/// The D16 light-depth slot array (`UavCompanion::Depth16`: host R16_TYPELESS, 6
/// slices) through [`create_texture`]: the R16_UNORM companion is published
/// with 6 slices, the engine's R16_UNORM array UAV lands on it, the target's
/// D16 DSV and R16_UNORM array SRV are valid, and every slice copies in and
/// out of the companion (depth 0.25 read back from the last slice).
#[test]
#[ignore = "enables the process-wide debug layer: run alone"]
fn a_d16_array_plan_copies_every_slice_through_its_companion_on_the_debug_layer() {
    one_plane_round_trip(6, enginehook_contract::plan::UavCompanion::Depth16, DXGI_FORMAT_D16_UNORM, &16384u16.to_le_bytes());
}

/// The output-size D32 target (`UavCompanion::Depth32`: host R32_TYPELESS, one
/// slice) through the same sequence, with 2D views: D32 DSV, R32_FLOAT SRV and
/// UAV, the plane copied in and out (depth 0.25 read back).
#[test]
#[ignore = "enables the process-wide debug layer: run alone"]
fn a_d32_plan_copies_its_plane_through_its_companion_on_the_debug_layer() {
    one_plane_round_trip(1, enginehook_contract::plan::UavCompanion::Depth32, DXGI_FORMAT_D32_FLOAT, &0.25f32.to_le_bytes());
}

/// A one-plane loading kind: create, views, enter and leave copies of every
/// slice, and `quarter` (0.25 in the target's format) read back from the last.
fn one_plane_round_trip(slices: u32, kind: enginehook_contract::plan::UavCompanion, dsv_format: DXGI_FORMAT, quarter: &[u8]) {
    use enginehook_contract::plan::{Decode, Dimension, InitialLayout, Purpose, TextureFlags, TexturePlan, TextureShape};
    let (device, info) = debug_device();
    let allocator = {
        use crate::device::DeviceInfo;
        use crate::resource::alloc::AllocatorConfig;
        let facts = DeviceInfo::from_device(&device).unwrap();
        Arc::new(Allocator::new(device.clone(), &facts, AllocatorConfig { block_bytes: 16 << 20 }).unwrap())
    };
    let color = DXGI_FORMAT(kind.companion_format().unwrap() as i32);
    let plan = TexturePlan {
        shape: TextureShape { dimension: Dimension::Texture2D, width: SIZE, height: SIZE, depth_or_array: slices as u16, mips: 1, samples: 1 },
        format: kind.target_format().unwrap(),
        flags: TextureFlags { depth_stencil: true, uav_companion: kind, ..Default::default() },
        purpose: Purpose::GpuOnly,
        decode: Decode::None,
        cast: 0,
        layout: InitialLayout::ShaderResource,
        clear: None,
    };
    let host = create_texture(&allocator, &plan).unwrap_or_else(|r| panic!("{}", r.name()));
    let t = host.resource().clone();
    let pair = companion::of(t.as_raw()).expect("the pair is published");
    assert_eq!((pair.planes(), pair.slices), (1, slices));
    let c = unsafe { ID3D12Resource::from_raw_borrowed(&pair.depth) }.unwrap().clone();
    let views: ID3D12DescriptorHeap = unsafe {
        device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, NumDescriptors: 2, ..Default::default() })
    }
    .unwrap();
    let step = unsafe { device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) } as usize;
    let base = unsafe { views.GetCPUDescriptorHandleForHeapStart() };
    let raw = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: color,
        ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2DARRAY,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Texture2DArray: D3D12_TEX2D_ARRAY_UAV { MipSlice: 0, FirstArraySlice: 0, ArraySize: slices, PlaneSlice: 0 },
        },
    };
    let raw = if kind.arrays() {
        raw
    } else {
        D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: color,
            ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_UAV { MipSlice: 0, PlaneSlice: 0 } },
        }
    };
    let (at, desc) = crate::descriptor::view::companion_uav_desc(&raw, &pair).unwrap();
    assert_eq!(at, pair.depth);
    unsafe { device.CreateUnorderedAccessView(&c, None, Some(&desc), base) };
    let srv = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: color,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2DARRAY,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2DArray: D3D12_TEX2D_ARRAY_SRV { MostDetailedMip: 0, MipLevels: 1, FirstArraySlice: 0, ArraySize: slices, PlaneSlice: 0, ResourceMinLODClamp: 0.0 },
        },
    };
    unsafe { device.CreateShaderResourceView(&t, Some(&srv), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: base.ptr + step }) };
    let dsv_heap: ID3D12DescriptorHeap = unsafe {
        device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_DSV, NumDescriptors: 1, ..Default::default() })
    }
    .unwrap();
    let dsv = unsafe { dsv_heap.GetCPUDescriptorHandleForHeapStart() };
    let view = D3D12_DEPTH_STENCIL_VIEW_DESC {
        Format: dsv_format,
        ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2DARRAY,
        Anonymous: D3D12_DEPTH_STENCIL_VIEW_DESC_0 { Texture2DArray: D3D12_TEX2D_ARRAY_DSV { MipSlice: 0, FirstArraySlice: 0, ArraySize: slices } },
        ..Default::default()
    };
    unsafe { device.CreateDepthStencilView(&t, Some(&view), dsv) };
    assert_eq!(messages(&info), Vec::<String>::new(), "create and views");
    let queue: ID3D12CommandQueue = unsafe {
        device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
    }
    .unwrap();
    let alloc: ID3D12CommandAllocator = unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.unwrap();
    let list: ID3D12GraphicsCommandList7 =
        unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None) }.unwrap();
    let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    use layout::{ALL, barrier, record};
    let none = D3D12_TEXTURE_BARRIER_FLAG_NONE;
    let (sr, dsw, src, dst, ua, undefined) = (
        D3D12_BARRIER_LAYOUT_SHADER_RESOURCE,
        D3D12_BARRIER_LAYOUT_DEPTH_STENCIL_WRITE,
        D3D12_BARRIER_LAYOUT_COPY_SOURCE,
        D3D12_BARRIER_LAYOUT_COPY_DEST,
        D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS,
        D3D12_BARRIER_LAYOUT_UNDEFINED,
    );
    record(&list, &[barrier(&t, sr, dsw, ALL, none)]);
    unsafe { list.ClearDepthStencilView(dsv, D3D12_CLEAR_FLAG_DEPTH, 0.25, 0, None) };
    // Enter (loading): every slice into the companion.
    record(&list, &[barrier(&t, dsw, src, ALL, none), barrier(&c, undefined, dst, ALL, none)]);
    for s in 0..slices {
        unsafe { list.CopyTextureRegion(&sub(&c, s), 0, 0, 0, &sub(&t, s), None) };
    }
    record(&list, &[barrier(&t, src, dst, ALL, none), barrier(&c, dst, ua, ALL, none)]);
    // Leave: every slice back.
    record(&list, &[barrier(&c, ua, src, ALL, none)]);
    for s in 0..slices {
        unsafe { list.CopyTextureRegion(&sub(&t, s), 0, 0, 0, &sub(&c, s), None) };
    }
    record(&list, &[barrier(&t, dst, src, ALL, none)]);
    let desc = unsafe { t.GetDesc() };
    let last = slices - 1;
    let mut print = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut total = 0u64;
    unsafe { device.GetCopyableFootprints(&desc, last, 1, 0, Some(&mut print), None, None, Some(&mut total)) };
    let buffer = readback(&device, total);
    let to = D3D12_TEXTURE_COPY_LOCATION {
        pResource: std::mem::ManuallyDrop::new(Some(buffer.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: print },
    };
    unsafe { list.CopyTextureRegion(&to, 0, 0, 0, &sub(&t, last), None) };
    unsafe { list.Close() }.unwrap();
    unsafe { queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]) };
    unsafe { queue.Signal(&fence, 1) }.unwrap();
    while unsafe { fence.GetCompletedValue() } < 1 {
        std::thread::yield_now();
    }
    assert_eq!(messages(&info), Vec::<String>::new(), "record and execute");
    let mut at: *mut core::ffi::c_void = std::ptr::null_mut();
    unsafe { buffer.Map(0, None, Some(&mut at)) }.unwrap();
    let texel = unsafe { std::slice::from_raw_parts(at.cast::<u8>(), quarter.len()) }.to_vec();
    unsafe { buffer.Unmap(0, None) };
    assert_eq!(texel, quarter, "0.25 in the last slice after the round trip");
    let target = t.as_raw();
    drop((c, t));
    drop(host);
    assert!(companion::of(target).is_none(), "the drop unpublishes the pair");
}
