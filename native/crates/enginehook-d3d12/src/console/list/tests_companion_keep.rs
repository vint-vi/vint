//! WARP, by readback: a UAV pass that writes half of a D32S8 target leaves the
//! other half as the title's clear left it (`UavCompanion::Depth`), and the
//! overwriting kinds land exactly what their pass wrote.

use enginehook_contract::plan::UavCompanion;
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_D32_FLOAT, DXGI_FORMAT_D32_FLOAT_S8X24_UINT, DXGI_SAMPLE_DESC};
use windows::core::Interface;

use super::barrier_groups::ConsoleTexture;
use super::barrier_table::LAYOUT_UA;
use crate::texture::tests_first_use::depth;
use crate::texture::{companion, create_texture, discard};

/// The title's clear, what an earlier frame left in the companion, and what
/// the pass writes.
const CLEARED: f32 = 1.0;
const EARLIER: f32 = 0.5;
const WRITTEN: f32 = 0.0;
const STENCIL: u8 = 7;

const DEPTH_WRITE: u32 = D3D12_BARRIER_LAYOUT_DEPTH_STENCIL_WRITE.0 as u32;
const COPY_SOURCE: u32 = D3D12_BARRIER_LAYOUT_COPY_SOURCE.0 as u32;
/// (sync, access) of each side.
const UAV: (u32, u32) = (D3D12_BARRIER_SYNC_ALL_SHADING.0 as u32 | D3D12_BARRIER_SYNC_CLEAR_UNORDERED_ACCESS_VIEW.0 as u32, D3D12_BARRIER_ACCESS_UNORDERED_ACCESS.0 as u32);
const DS: (u32, u32) = (D3D12_BARRIER_SYNC_DEPTH_STENCIL.0 as u32, D3D12_BARRIER_ACCESS_DEPTH_STENCIL_WRITE.0 as u32);
const COPY: (u32, u32) = (D3D12_BARRIER_SYNC_COPY.0 as u32, D3D12_BARRIER_ACCESS_COPY_SOURCE.0 as u32);

/// One frame of `kind`: the companion holds an earlier frame's texels, the
/// title clears the depth, enters the UAV layout, writes the first `written`
/// columns and leaves. Returns the depth of a texel in each half and the
/// stencil of the last one (0 for a target without one).
fn one_frame(kind: UavCompanion, written: u32) -> (f32, f32, u8) {
    let device = crate::texture::gpu_detile::tests::warp_device();
    let up = crate::resource::tests::bound_uploader(&device);
    let mut plan = depth();
    plan.flags.uav_companion = kind;
    plan.format = kind.target_format().unwrap();
    let has_stencil = plan.format == 19;
    let planes = 1 + usize::from(has_stencil);
    let (width, height) = (plan.shape.width, plan.shape.height);
    let host = create_texture(&crate::texture::tests_cpu::allocator_on(&device), &plan).unwrap();
    let value = discard::record(&up, host.resource(), &plan).unwrap().unwrap();
    crate::resource::tests::wait_fence(&up, value);
    let target = host.resource();
    let companions = companion::of(target.as_raw()).expect("published");
    // SAFETY: plain creates and records on live resources; the CPU waits the
    // fence before it reads or releases anything.
    unsafe {
        let heap = |ty, flags| -> ID3D12DescriptorHeap {
            let desc = D3D12_DESCRIPTOR_HEAP_DESC { Type: ty, NumDescriptors: 1, Flags: flags, ..Default::default() };
            device.CreateDescriptorHeap(&desc).unwrap()
        };
        let dsvs = heap(D3D12_DESCRIPTOR_HEAP_TYPE_DSV, D3D12_DESCRIPTOR_HEAP_FLAG_NONE);
        let dsv = dsvs.GetCPUDescriptorHandleForHeapStart();
        let dsv_desc = D3D12_DEPTH_STENCIL_VIEW_DESC {
            Format: if has_stencil { DXGI_FORMAT_D32_FLOAT_S8X24_UINT } else { DXGI_FORMAT_D32_FLOAT },
            ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2D,
            ..Default::default()
        };
        device.CreateDepthStencilView(target, Some(&dsv_desc), dsv);
        // The clear reads its view from a CPU-only heap and its table from the bound one.
        let cpu = heap(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, D3D12_DESCRIPTOR_HEAP_FLAG_NONE);
        let gpu = heap(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE);
        let companion = ID3D12Resource::from_raw_borrowed(&companions.depth).unwrap();
        let uav = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: DXGI_FORMAT(companion::COMPANION_FORMAT as i32),
            ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
            ..Default::default()
        };
        for views in [&cpu, &gpu] {
            device.CreateUnorderedAccessView(companion, None, Some(&uav), views.GetCPUDescriptorHandleForHeapStart());
        }

        let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap();
        let list: ID3D12GraphicsCommandList7 =
            device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).unwrap();
        list.SetDescriptorHeaps(&[Some(gpu.clone())]);
        let title = |from: (u32, u32), to: (u32, u32), layout: [u32; 2]| ConsoleTexture {
            sync: [from.0, to.0],
            access: [from.1, to.1],
            layout,
            resource: target.as_raw(),
            range: [u32::MAX, 0, 0, 0, 0, 0],
            flags: 0,
        };
        let enter = || super::barrier_companion::record(&list, &title(DS, UAV, [DEPTH_WRITE, LAYOUT_UA]), companions);
        let leave = || super::barrier_companion::record(&list, &title(UAV, DS, [LAYOUT_UA, DEPTH_WRITE]), companions);
        let write = |value: f32, columns: u32| {
            let rect = RECT { left: 0, top: 0, right: columns as i32, bottom: height as i32 };
            list.ClearUnorderedAccessViewFloat(
                gpu.GetGPUDescriptorHandleForHeapStart(),
                cpu.GetCPUDescriptorHandleForHeapStart(),
                companion,
                &[value; 4],
                &[rect],
            );
        };
        // The created layout is the UAV one: the earlier frame.
        write(EARLIER, width);
        leave();
        // The frame under test.
        let clear = if has_stencil { D3D12_CLEAR_FLAG_DEPTH | D3D12_CLEAR_FLAG_STENCIL } else { D3D12_CLEAR_FLAG_DEPTH };
        list.ClearDepthStencilView(dsv, clear, CLEARED, STENCIL, None);
        enter();
        write(WRITTEN, written);
        leave();
        super::barrier_groups::emit_textures(&list, &[title(DS, COPY, [DEPTH_WRITE, COPY_SOURCE])]);

        let desc = target.GetDesc();
        let mut footprints = [D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(); 2];
        let mut total = 0;
        device.GetCopyableFootprints(&desc, 0, planes as u32, 0, Some(footprints.as_mut_ptr()), None, None, Some(&mut total));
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
        let readback = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
        let mut read: Option<ID3D12Resource> = None;
        device
            .CreateCommittedResource(&readback, D3D12_HEAP_FLAG_NONE, &buffer, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut read)
            .unwrap();
        let read = read.unwrap();
        for (plane, footprint) in footprints[..planes].iter().enumerate() {
            let to = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::transmute_copy(&read),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: *footprint },
            };
            let from = super::barrier_companion::location(target.as_raw(), plane as u32);
            list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
        }
        list.Close().unwrap();
        let queue: ID3D12CommandQueue = device
            .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
            .unwrap();
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
        queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
        queue.Signal(&fence, 1).unwrap();
        // A null event waits on this thread.
        fence.SetEventOnCompletion(1, windows::Win32::Foundation::HANDLE::default()).unwrap();
        device.GetDeviceRemovedReason().unwrap();
        let mut mapped = std::ptr::null_mut();
        read.Map(0, None, Some(&mut mapped)).unwrap();
        let bytes = mapped.cast::<u8>();
        let (z, s) = (&footprints[0], &footprints[1]);
        let last_row = u64::from(height - 1);
        let z_at = |x: u32| bytes.add((z.Offset + last_row * u64::from(z.Footprint.RowPitch) + u64::from(x) * 4) as usize).cast::<f32>().read();
        let s_at = if has_stencil {
            bytes.add((s.Offset + last_row * u64::from(s.Footprint.RowPitch) + u64::from(width - 1)) as usize).read()
        } else {
            0
        };
        (z_at(0), z_at(width - 1), s_at)
    }
}

#[test]
fn a_pass_that_writes_half_the_texels_keeps_the_cleared_depth_of_the_others() {
    let half = depth().shape.width / 2;
    assert_eq!(one_frame(UavCompanion::Depth, half), (WRITTEN, CLEARED, STENCIL));
}

/// The overwriting kind takes nothing in: right for a pass that writes every
/// texel, and stale texels wherever a pass does not. That is why its create
/// must state it.
#[test]
fn an_overwriting_pass_lands_whole_and_keeps_nothing() {
    let width = depth().shape.width;
    assert_eq!(one_frame(UavCompanion::DepthOverwritten, width), (WRITTEN, WRITTEN, STENCIL));
    assert_eq!(one_frame(UavCompanion::DepthOverwritten, width / 2).1, EARLIER);
}

/// The same two kinds of the output-size D32 target, one plane.
#[test]
fn the_output_size_depth_keeps_or_overwrites_as_its_kind_says() {
    let width = depth().shape.width;
    assert_eq!(one_frame(UavCompanion::Depth32, width / 2), (WRITTEN, CLEARED, 0));
    assert_eq!(one_frame(UavCompanion::Depth32Overwritten, width), (WRITTEN, WRITTEN, 0));
    assert_eq!(one_frame(UavCompanion::Depth32Overwritten, width / 2).1, EARLIER);
}

/// The held kind starts its pass from what its own UAVs left, with no copy:
/// the title's clear of the target is not seen (the create states that nothing
/// but those UAVs writes it). The loading kind takes the clear in.
#[test]
fn a_held_pass_starts_from_what_its_own_uavs_left() {
    let half = depth().shape.width / 2;
    let (first, last, _) = one_frame(UavCompanion::DepthStencilHeld, half);
    assert_eq!((first, last), (WRITTEN, EARLIER));
    assert_eq!(one_frame(UavCompanion::DepthStencil, half), (WRITTEN, CLEARED, STENCIL));
}
