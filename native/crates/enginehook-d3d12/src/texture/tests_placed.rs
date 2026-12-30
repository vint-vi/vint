//! The streamed slot textures of the live stop (~2 s after the title menu's Enter):
//! the engine's slot construct books R8G8B8A8_UNORM 32x16 and then R16G16B16A16_UNORM
//! 128x4 (bind SRV, one mip, `Decode::Detile`, `InitialLayout::Common`, no cast). The
//! second placed create came back refused with the device already removed
//! (`DXGI_ERROR_INVALID_CALL`).
//!
//! Each test enables or needs a process-wide state, so each runs alone:
//! `cargo test -p enginehook-d3d12 --lib texture::tests_placed::<name> -- --ignored`.

use std::sync::Arc;

use enginehook_contract::plan::{Decode, Dimension, InitialLayout, Purpose, TextureFlags, TexturePlan, TextureShape};
use enginehook_contract::texture::Swizzle;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use super::tests_layout::{debug_device, messages};
use super::*;

/// The slot plan `textures::slot::slot_plan` builds for a bind-SRV record.
fn slot(format: u32, width: u32, height: u32) -> TexturePlan {
    TexturePlan {
        shape: TextureShape { dimension: Dimension::Texture2D, width, height, depth_or_array: 1, mips: 1, samples: 1 },
        format,
        flags: TextureFlags::default(),
        purpose: Purpose::GpuOnly,
        decode: Decode::Detile { swizzle: Swizzle::LINEAR },
        cast: 0,
        layout: InitialLayout::Common,
        clear: None,
    }
}

fn allocator(device: &ID3D12Device) -> Arc<Allocator> {
    use crate::device::DeviceInfo;
    use crate::resource::alloc::AllocatorConfig;
    let facts = DeviceInfo::from_device(device).unwrap();
    Arc::new(Allocator::new(device.clone(), &facts, AllocatorConfig { block_bytes: 16 << 20 }).unwrap())
}

fn srv_heap(device: &ID3D12Device) -> ID3D12DescriptorHeap {
    let desc = D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, NumDescriptors: 4, ..Default::default() };
    unsafe { device.CreateDescriptorHeap(&desc) }.unwrap()
}

fn srv(format: DXGI_FORMAT) -> D3D12_SHADER_RESOURCE_VIEW_DESC {
    D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: format,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, ..Default::default() },
        },
    }
}

/// Both slot plans of the live stop place and take their SRV on the debug
/// layer (GPU validation on) with no message and the device alive: the
/// placed create's arguments (DEFAULT heap, 64 KiB offset, `COMMON`
/// enhanced-barrier layout, no castable list) are valid.
#[test]
#[ignore = "enables the process-wide debug layer: run alone"]
fn the_live_slot_plans_place_clean_on_the_debug_layer() {
    let (device, info) = debug_device();
    let allocator = allocator(&device);
    let heap = srv_heap(&device);
    let size = unsafe { device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) } as usize;
    let base = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
    let mut held = Vec::new();
    for (i, (format, w, h)) in [(28u32, 32u32, 16u32), (11, 128, 4)].into_iter().enumerate() {
        let p = slot(format, w, h);
        assert_eq!(layout::host_layout(&p), D3D12_BARRIER_LAYOUT_COMMON);
        let host = create_texture(&allocator, &p).unwrap_or_else(|r| panic!("{p:?}: {}", r.name()));
        let at = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: base.ptr + i * size };
        unsafe { device.CreateShaderResourceView(host.resource(), Some(&srv(DXGI_FORMAT(format as i32))), at) };
        held.push(host);
    }
    assert_eq!(messages(&info), Vec::<String>::new(), "create + SRV");
    assert!(unsafe { device.GetDeviceRemovedReason() }.is_ok(), "the device is alive");
}

/// Without the debug layer, a void view create the runtime rejects (an SRV
/// whose format is not in the resource's format family) removes the device:
/// the release removal arrives with no failed call to name it, and the next
/// host call that returns an HRESULT (a placed create) is the first to see
/// it. Run alone: no debug layer may be enabled in the process.
#[test]
#[ignore = "removes its device: run alone"]
fn a_rejected_view_removes_the_device_without_the_debug_layer() {
    let device = crate::resource::tests::ring_test_device();
    let allocator = allocator(&device);
    let heap = srv_heap(&device);
    let host = create_texture(&allocator, &slot(11, 128, 4)).unwrap();
    let at = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
    unsafe { device.CreateShaderResourceView(host.resource(), Some(&srv(DXGI_FORMAT_R8G8B8A8_UNORM)), at) };
    let removed = unsafe { device.GetDeviceRemovedReason() };
    let placed = create_texture(&allocator, &slot(11, 128, 4));
    eprintln!("removed={removed:?} next placed create ok={}", placed.is_ok());
    assert_eq!(removed.map_err(|e| e.code().0 as u32), Err(0x887A_0001), "DXGI_ERROR_INVALID_CALL");
    assert!(placed.is_err(), "the next placed create is the first call to see it");
    assert_eq!(crate::removal::report(&device, "test") as u32, 0x887A_0001);
}

/// On the one-mip slot texture the runtime rejects it, and without the debug
/// layer the void create removes the device (the live stop:
/// `last_view="srv" format=28 dimension=4`). Run alone.
#[test]
#[ignore = "removes its device: run alone"]
fn the_construct_view_past_the_slot_mip_chain_removes_the_device() {
    let device = crate::resource::tests::ring_test_device();
    let allocator = allocator(&device);
    let heap = srv_heap(&device);
    let host = create_texture(&allocator, &slot(28, 32, 16)).unwrap();
    let at = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
    let mut desc = srv(DXGI_FORMAT_R8G8B8A8_UNORM);
    desc.Anonymous.Texture2D.MipLevels = 15;
    unsafe { device.CreateShaderResourceView(host.resource(), Some(&desc), at) };
    let removed = unsafe { device.GetDeviceRemovedReason() };
    eprintln!("removed={removed:?}");
    assert_eq!(removed.map_err(|e| e.code().0 as u32), Err(0x887A_0001), "DXGI_ERROR_INVALID_CALL");
}

/// The view check (`descriptor::compat`) and the debug layer agree on the
/// slot texture: every desc the check refuses the runtime rejects, every desc
/// it passes the runtime takes with no message (a cross-family format of the
/// same element size is the one known pass the runtime may still reject).
/// Run alone.
#[test]
#[ignore = "enables the process-wide debug layer: run alone"]
fn the_view_check_agrees_with_the_debug_layer_on_the_slot_texture() {
    use crate::descriptor::compat;
    let (device, info) = debug_device();
    let allocator = allocator(&device);
    let heap = srv_heap(&device);
    let host = create_texture(&allocator, &slot(28, 32, 16)).unwrap();
    let res = unsafe { host.resource().GetDesc() };
    let at = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
    let mut cases = Vec::new();
    for (first, levels) in [(0, 1), (0, u32::MAX), (0, 15), (1, 1), (0, 2)] {
        let mut d = srv(DXGI_FORMAT_R8G8B8A8_UNORM);
        d.Anonymous.Texture2D.MostDetailedMip = first;
        d.Anonymous.Texture2D.MipLevels = levels;
        cases.push(d);
    }
    cases.push(srv(DXGI_FORMAT_R16G16B16A16_UNORM));
    // Not compared: B8G8R8A8 on R8G8B8A8 is valid only with a castable list,
    // which `GetDesc` does not return; the check passes the same element size.
    let mut plane = srv(DXGI_FORMAT_R8G8B8A8_UNORM);
    plane.Anonymous.Texture2D.PlaneSlice = 1;
    cases.push(plane);
    for d in cases {
        let ours = compat::check(&res, &compat::srv_span(&d).unwrap());
        unsafe { device.CreateShaderResourceView(host.resource(), Some(&d), at) };
        let runtime = messages(&info);
        eprintln!("ours={ours:?} runtime={runtime:?}");
        assert_eq!(ours.is_err(), !runtime.is_empty(), "{ours:?} vs {runtime:?}");
    }
}

fn uav(format: DXGI_FORMAT) -> D3D12_UNORDERED_ACCESS_VIEW_DESC {
    D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: format,
        ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_UAV { MipSlice: 0, PlaneSlice: 0 } },
    }
}

/// The title's linear views of sRGB targets. With typed format casting (the open requires it) both
/// are clean and the view check passes them.
///
/// The same set's UAV in the record's own format is not a D3D12 view: the format reports no
/// typed-UAV support, and the runtime rejects the create ("cannot be used with a Typed Unordered
/// Access View") and removes the device (hardware). It is created last and its rejection is
/// asserted: the title reaches this create at boot and the port has no answer for it yet. Run
/// alone.
#[test]
#[ignore = "enables the process-wide debug layer: run alone"]
fn the_titles_linear_views_of_an_srgb_target_on_the_debug_layer() {
    use crate::descriptor::compat;
    let (device, info) = debug_device();
    let mut options3 = D3D12_FEATURE_DATA_D3D12_OPTIONS3::default();
    unsafe {
        device.CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS3,
            (&mut options3 as *mut D3D12_FEATURE_DATA_D3D12_OPTIONS3).cast(),
            std::mem::size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS3>() as u32,
        )
    }
    .unwrap();
    assert!(options3.CastingFullyTypedFormatSupported.as_bool(), "typed format casting");
    let allocator = allocator(&device);
    let heap = srv_heap(&device);
    let size = unsafe { device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) } as usize;
    let base = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
    let at = |i: usize| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: base.ptr + i * size };
    let mut plan = slot(29, 2048, 2048);
    plan.flags = TextureFlags { render_target: true, unordered_access: true, ..TextureFlags::default() };
    let host = create_texture(&allocator, &plan).unwrap_or_else(|r| panic!("{plan:?}: {}", r.name()));
    let res = unsafe { host.resource().GetDesc() };
    assert_eq!(messages(&info), Vec::<String>::new(), "the sRGB RT+UAV create");
    let linear_srv = srv(DXGI_FORMAT_R8G8B8A8_UNORM);
    let linear_uav = uav(DXGI_FORMAT_R8G8B8A8_UNORM);
    assert!(compat::check(&res, &compat::srv_span(&linear_srv).unwrap()).is_ok());
    assert!(compat::check(&res, &compat::uav_span(&linear_uav).unwrap()).is_ok());
    unsafe { device.CreateShaderResourceView(host.resource(), Some(&linear_srv), at(0)) };
    assert_eq!(messages(&info), Vec::<String>::new(), "UNORM SRV of the sRGB target");
    unsafe { device.CreateUnorderedAccessView(host.resource(), None, Some(&linear_uav), at(1)) };
    assert_eq!(messages(&info), Vec::<String>::new(), "UNORM UAV of the sRGB target");
    let mut support = D3D12_FEATURE_DATA_FORMAT_SUPPORT { Format: DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, ..Default::default() };
    unsafe {
        device.CheckFeatureSupport(
            D3D12_FEATURE_FORMAT_SUPPORT,
            (&mut support as *mut D3D12_FEATURE_DATA_FORMAT_SUPPORT).cast(),
            std::mem::size_of::<D3D12_FEATURE_DATA_FORMAT_SUPPORT>() as u32,
        )
    }
    .unwrap();
    assert_eq!(support.Support1.0 & D3D12_FORMAT_SUPPORT1_TYPED_UNORDERED_ACCESS_VIEW.0, 0, "no typed sRGB UAV");
    assert!(unsafe { device.GetDeviceRemovedReason() }.is_ok(), "the device is alive before the sRGB UAV");
    // Last: the rejected create removes the device.
    unsafe {
        device.CreateUnorderedAccessView(host.resource(), None, Some(&uav(DXGI_FORMAT_R8G8B8A8_UNORM_SRGB)), at(2))
    };
    let rejected = messages(&info);
    assert!(
        rejected.iter().any(|m| m.contains("Typed Unordered Access View")),
        "the runtime rejects the sRGB UAV: {rejected:?}"
    );
}
