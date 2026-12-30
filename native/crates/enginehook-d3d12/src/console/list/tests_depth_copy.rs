//! The title's depth copy as a native one ([`super::depth_copy`]): the shape
//! check, the barrier translation of a copied target and, on WARP, the texels
//! and the slices left alone, with a target of the source's size and a larger one.

use std::ffi::c_void;

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_D16_UNORM, DXGI_FORMAT_R16_TYPELESS, DXGI_FORMAT_R32_TYPELESS, DXGI_SAMPLE_DESC};
use windows::core::Interface;

use super::barrier_groups::{ConsoleTexture, emit_textures};
use super::depth_copy::{DepthCopy, THROUGH_BYTES, Way, check, emit, emit_through, take, told, with};
use super::*;

const SIZE: u32 = 384;

fn desc(size: u32, slices: u16) -> D3D12_RESOURCE_DESC {
    desc2([size, size], slices)
}

fn desc2([width, height]: [u32; 2], slices: u16) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: u64::from(width),
        Height: height,
        DepthOrArraySize: slices,
        MipLevels: 1,
        Format: DXGI_FORMAT_R16_TYPELESS,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
        ..Default::default()
    }
}

fn copy(slices: u32, mask: Option<u8>) -> DepthCopy {
    let (source, target, through) = (0x1000 as *mut c_void, 0x2000 as *mut c_void, std::ptr::null_mut());
    DepthCopy { source, target, width: SIZE, height: SIZE, slices, mask, through }
}

#[test]
fn only_the_one_to_one_copy_is_taken() {
    let six = desc(SIZE, 6);
    let groups = [12, 12, 6];
    assert_eq!(check(&copy(6, None), groups, &six, &six), Ok(Way::Whole));
    assert_eq!(check(&copy(6, Some(0b10_1101)), groups, &six, &six), Ok(Way::Whole));
    assert_eq!(check(&copy(2, None), [12, 12, 2], &six, &six), Ok(Way::Whole));
    assert_eq!(check(&copy(6, None), groups, &desc(2 * SIZE, 6), &six), Err("depth-copy-size"));
    let own = DepthCopy { target: 0x1000 as *mut c_void, ..copy(6, None) };
    assert_eq!(check(&own, groups, &six, &six), Err("depth-copy-pair"));
    let half = DepthCopy { width: SIZE / 2, ..copy(6, None) };
    assert_eq!(check(&half, [6, 12, 6], &six, &six), Err("depth-copy-size"));
    assert_eq!(check(&copy(7, None), [12, 12, 7], &six, &six), Err("depth-copy-slices"));
    assert_eq!(check(&copy(0, None), [12, 12, 0], &six, &six), Err("depth-copy-slices"));
    assert_eq!(check(&copy(6, None), [12, 11, 6], &six, &six), Err("depth-copy-groups"));
}

/// Every pair of a small tier's map and the next tier's, as the title sizes
/// them, goes through the buffer and fits it.
#[test]
fn a_larger_target_goes_through_the_buffer() {
    let pairs = [
        ([128, 128], [256, 256], 6),
        ([512, 384], [768, 768], 1),
        ([256, 256], [512, 512], 3),
        ([512, 512], [1024, 1024], 1),
        ([256, 256], [768, 768], 6),
        ([512, 512], [1024, 1024], 3),
        ([1024, 1024], [2048, 2048], 1),
    ];
    for ([width, height], to, slices) in pairs {
        let copy = DepthCopy { width, height, through: 0x3000 as *mut c_void, ..copy(slices, None) };
        let groups = [width / 32, height / 32, slices];
        let (small, large) = (desc2([width, height], slices as u16), desc2(to, slices as u16));
        let Ok(Way::Through(rows)) = check(&copy, groups, &small, &large) else { panic!("{width}x{height} to {to:?}") };
        assert_eq!([rows.width, rows.height], to);
        assert!(rows.pitch >= 2 * to[0] && rows.pitch % 256 == 0 && rows.slice % 512 == 0);
        assert!(rows.slice * u64::from(slices) <= THROUGH_BYTES);
        let unbooked = DepthCopy { through: std::ptr::null_mut(), ..copy };
        assert_eq!(check(&unbooked, groups, &small, &large), Err("depth-copy-buffer"));
        let back = DepthCopy { width: to[0], height: to[1], ..copy };
        assert_eq!(check(&back, [to[0] / 32, to[1] / 32, slices], &large, &small), Err("depth-copy-size"));
    }
    let through = |size| DepthCopy { width: size, height: size, through: 0x3000 as *mut c_void, ..copy(1, None) };
    assert_eq!(check(&through(2048), [64, 64, 1], &desc(2048, 1), &desc(4096, 1)), Err("depth-copy-buffer"));
    assert_eq!(check(&through(100), [4, 4, 1], &desc(100, 1), &desc(200, 1)), Err("depth-copy-edge"));
    let float = |size| D3D12_RESOURCE_DESC { Format: DXGI_FORMAT_R32_TYPELESS, ..desc(size, 1) };
    assert_eq!(check(&through(256), [8, 8, 1], &float(256), &float(512)), Err("depth-copy-format"));
}

#[test]
fn a_refused_pair_prints_both_shapes() {
    let mips = D3D12_RESOURCE_DESC { MipLevels: 3, ..desc2([1024, 512], 6) };
    assert_eq!(
        told("depth-copy-pair", &desc(512, 1), &mips),
        "depth-copy-pair source=[512x512x1 mips=1 format=53 samples=1 dimension=3] \
         target=[1024x512x6 mips=3 format=53 samples=1 dimension=3]"
    );
}

#[test]
fn a_named_copy_is_taken_once() {
    let named = copy(6, None);
    with(named, || {
        assert_eq!(take(), Some(named));
        assert_eq!(take(), None);
    });
    assert_eq!(take(), None);
}

/// Either side in the UAV layout becomes the copy destination of the target
/// itself; the other side, range and flags stay the title's.
#[test]
fn a_copied_target_is_a_copy_destination_where_the_title_names_a_uav() {
    let (ua, depth) = (D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS.0 as u32, D3D12_BARRIER_LAYOUT_DEPTH_STENCIL_WRITE.0 as u32);
    let dest = D3D12_BARRIER_LAYOUT_COPY_DEST.0 as u32;
    let title = ConsoleTexture {
        sync: [0x20, 0x1000],
        access: [0x40, 0x10],
        layout: [depth, ua],
        resource: 0x2000 as *mut c_void,
        range: [3, 0, 0, 0, 0, 0],
        flags: 0,
    };
    let enter = super::barrier_companion::copied(&title);
    assert_eq!(enter.layout, [depth, dest]);
    assert_eq!(enter.sync, [0x20, D3D12_BARRIER_SYNC_COPY.0 as u32]);
    assert_eq!(enter.access, [0x40, D3D12_BARRIER_ACCESS_COPY_DEST.0 as u32]);
    assert_eq!((enter.range, enter.flags, enter.resource), (title.range, 0, title.resource));
    let leave = super::barrier_companion::copied(&ConsoleTexture {
        sync: [0x1000, 0x20],
        access: [0x10, 0x40],
        layout: [ua, depth],
        ..title
    });
    assert_eq!((leave.layout, leave.sync[0]), ([dest, depth], D3D12_BARRIER_SYNC_COPY.0 as u32));
}

/// A masked copy writes the named slices and leaves the others.
#[test]
fn a_masked_copy_writes_its_slices_and_keeps_the_others() {
    copied(&crate::texture::gpu_detile::tests::warp_device(), [SIZE, SIZE], [SIZE, SIZE], 6, Some(0b10_0110));
}

/// Into a larger map the source keeps its size and place, and the texels
/// around it stay as they were.
#[test]
fn a_larger_target_keeps_the_texels_around_the_copy() {
    larger(&crate::texture::gpu_detile::tests::warp_device());
}

fn larger(device: &ID3D12Device) {
    copied(device, [128, 128], [256, 256], 6, Some(0b10_0110));
    copied(device, [512, 384], [768, 768], 1, None);
    copied(device, [512, 512], [1024, 1024], 1, None);
}

/// The same on a debug WARP device: the layer has nothing to say about the
/// copies (821 is its advice on this test's own clears). Run it alone
/// (`-- --ignored`).
#[test]
#[ignore = "own debug WARP device: run it alone"]
fn a_larger_target_is_valid_for_the_debug_layer() {
    let (device, info) = crate::texture::tests_first_use::debug_warp();
    larger(&device);
    let mut said = crate::texture::tests_first_use::problems(&info);
    said.retain(|m| !m.starts_with("id=821 "));
    assert!(said.is_empty(), "{said:#?}");
}

/// WARP: slice `s` of the source is cleared to its own depth, its top-left
/// quarter to another; the target is cleared to 1. Copies, reads the target
/// back and compares it.
fn copied(device: &ID3D12Device, from: [u32; 2], to: [u32; 2], slices: u32, mask: Option<u8>) {
    let heap = |kind| D3D12_HEAP_PROPERTIES { Type: kind, ..Default::default() };
    let device10: ID3D12Device10 = device.cast().unwrap();
    let write = D3D12_BARRIER_LAYOUT_DEPTH_STENCIL_WRITE;
    let texture = |size| -> ID3D12Resource {
        let d = desc2(size, slices as u16);
        let d = D3D12_RESOURCE_DESC1 {
            Dimension: d.Dimension,
            Width: d.Width,
            Height: d.Height,
            DepthOrArraySize: d.DepthOrArraySize,
            MipLevels: 1,
            Format: d.Format,
            SampleDesc: d.SampleDesc,
            Flags: d.Flags,
            ..Default::default()
        };
        let mut out = None;
        unsafe {
            device10.CreateCommittedResource3(&heap(D3D12_HEAP_TYPE_DEFAULT), D3D12_HEAP_FLAG_NONE, &d, write, None, None, None, &mut out)
        }
        .unwrap();
        out.unwrap()
    };
    let (source, target) = (texture(from), texture(to));
    let views: ID3D12DescriptorHeap = unsafe {
        device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_DSV, NumDescriptors: 1, ..Default::default() })
    }
    .unwrap();
    let dsv = unsafe { views.GetCPUDescriptorHandleForHeapStart() };
    let queue: ID3D12CommandQueue = unsafe {
        device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
    }
    .unwrap();
    let allocator: ID3D12CommandAllocator = unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.unwrap();
    let list: ID3D12GraphicsCommandList7 =
        unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None) }.unwrap();
    let clear = |resource: &ID3D12Resource, slice: u32, depth: f32, part: Option<&[RECT]>| unsafe {
        let view = D3D12_DEPTH_STENCIL_VIEW_DESC {
            Format: DXGI_FORMAT_D16_UNORM,
            ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2DARRAY,
            Anonymous: D3D12_DEPTH_STENCIL_VIEW_DESC_0 {
                Texture2DArray: D3D12_TEX2D_ARRAY_DSV { MipSlice: 0, FirstArraySlice: slice, ArraySize: 1 },
            },
            ..Default::default()
        };
        device.CreateDepthStencilView(resource, Some(&view), dsv);
        list.ClearDepthStencilView(dsv, D3D12_CLEAR_FLAG_DEPTH, depth, 0, part);
    };
    let quarter = RECT { left: 0, top: 0, right: from[0] as i32 / 2, bottom: from[1] as i32 / 2 };
    let depth_of = |slice: u32, inner: bool| (slice as f32 + if inner { 0.5 } else { 0.0 }) / 8.0;
    for slice in 0..slices {
        clear(&source, slice, depth_of(slice, false), None);
        clear(&source, slice, depth_of(slice, true), Some(&[quarter]));
        clear(&target, slice, 1.0, None);
    }
    let through: Option<ID3D12Resource> = (from != to).then(|| {
        let d = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: THROUGH_BYTES,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let mut out = None;
        unsafe {
            device.CreateCommittedResource(&heap(D3D12_HEAP_TYPE_DEFAULT), D3D12_HEAP_FLAG_NONE, &d, D3D12_RESOURCE_STATE_COMMON, None, &mut out)
        }
        .unwrap();
        out.unwrap()
    });
    let move_to = |resource: &ID3D12Resource, sync: [i32; 2], access: [i32; 2], layout: [i32; 2]| {
        let barrier = ConsoleTexture {
            sync: sync.map(|v| v as u32),
            access: access.map(|v| v as u32),
            layout: layout.map(|v| v as u32),
            resource: resource.as_raw(),
            range: [u32::MAX, 0, 0, 0, 0, 0],
            flags: 0,
        };
        emit_textures(&list, &[barrier]);
    };
    let (depth, copying) = (D3D12_BARRIER_SYNC_DEPTH_STENCIL.0, D3D12_BARRIER_SYNC_COPY.0);
    let written = D3D12_BARRIER_ACCESS_DEPTH_STENCIL_WRITE.0;
    move_to(
        &source,
        [depth, D3D12_BARRIER_SYNC_ALL_SHADING.0],
        [written, D3D12_BARRIER_ACCESS_SHADER_RESOURCE.0],
        [write.0, D3D12_BARRIER_LAYOUT_SHADER_RESOURCE.0],
    );
    let (dest, reading) = (D3D12_BARRIER_ACCESS_COPY_DEST.0, D3D12_BARRIER_ACCESS_COPY_SOURCE.0);
    move_to(&target, [depth, copying], [written, dest], [write.0, D3D12_BARRIER_LAYOUT_COPY_DEST.0]);
    let named = DepthCopy {
        source: source.as_raw(),
        target: target.as_raw(),
        width: from[0],
        height: from[1],
        slices,
        mask,
        through: through.as_ref().map_or(std::ptr::null_mut(), Interface::as_raw),
    };
    let written = |slice: u32| mask.is_none_or(|mask| mask >> slice & 1 != 0);
    let groups = [from[0].div_ceil(32), from[1].div_ceil(32), slices];
    let count = match unsafe { check(&named, groups, &source.GetDesc(), &target.GetDesc()) }.unwrap() {
        Way::Whole => emit(&list, &named),
        Way::Through(rows) => emit_through(&list, &named, &rows),
    };
    assert_eq!(count, (0..slices).filter(|slice| written(*slice)).count() as u64);
    move_to(
        &target,
        [copying, copying],
        [dest, reading],
        [D3D12_BARRIER_LAYOUT_COPY_DEST.0, D3D12_BARRIER_LAYOUT_COPY_SOURCE.0],
    );
    let one = desc2(to, slices as u16);
    let mut footprints = [D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); 6];
    let mut total = 0;
    unsafe { device.GetCopyableFootprints(&one, 0, slices, 0, Some(footprints.as_mut_ptr()), None, None, Some(&mut total)) };
    let buffer = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: total,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut read: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource(&heap(D3D12_HEAP_TYPE_READBACK), D3D12_HEAP_FLAG_NONE, &buffer, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut read)
    }
    .unwrap();
    let read = read.unwrap();
    for (slice, footprint) in footprints[..slices as usize].iter().enumerate() {
        let rows = D3D12_TEXTURE_COPY_LOCATION {
            // SAFETY: a borrowed interface without a reference count change.
            pResource: unsafe { std::mem::transmute_copy(&read) },
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: *footprint },
        };
        let at = super::barrier_companion::location(target.as_raw(), slice as u32);
        unsafe { list.CopyTextureRegion(&rows, 0, 0, 0, &at, None) };
    }
    unsafe {
        list.Close().unwrap();
        queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
        queue.Signal(&fence, 1).unwrap();
        fence.SetEventOnCompletion(1, windows::Win32::Foundation::HANDLE::default()).unwrap();
        device.GetDeviceRemovedReason().unwrap();
    }
    let mut mapped = std::ptr::null_mut();
    unsafe { read.Map(0, None, Some(&mut mapped)) }.unwrap();
    let last = |size: [u32; 2]| [size[0] - 1, size[1] - 1];
    let half = [from[0] / 2, from[1] / 2];
    let mut texels = vec![[0, 0], last(half), half, [half[0], 0], [0, half[1]], last(from), last(to), [last(to)[0], 0], [0, last(to)[1]]];
    if from != to {
        texels.extend([from, [from[0], 0], [0, from[1]], [from[0], last(from)[1]], [last(from)[0], from[1]]]);
    }
    for (slice, footprint) in (0..slices).zip(&footprints) {
        for &[x, y] in &texels {
            let depth = if written(slice) && x < from[0] && y < from[1] {
                depth_of(slice, x < half[0] && y < half[1])
            } else {
                1.0
            };
            let wanted = (depth * 65535.0).round() as u16;
            let at = footprint.Offset + u64::from(y * footprint.Footprint.RowPitch + 2 * x);
            let texel = unsafe { mapped.cast::<u8>().add(at as usize).cast::<u16>().read() };
            assert!(texel.abs_diff(wanted) <= 1, "{from:?} to {to:?}, slice {slice} ({x},{y}): {texel} for {wanted}");
        }
    }
}
