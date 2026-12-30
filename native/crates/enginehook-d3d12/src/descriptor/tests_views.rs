//! Device-free tests of the view descs and the RTV/DSV handle identity.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUFFER_SRV, D3D12_BUFFER_SRV_FLAGS, D3D12_BUFFER_UAV, D3D12_BUFFER_UAV_FLAGS,
    D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_DEPTH_STENCIL_VIEW_DESC, D3D12_DSV_DIMENSION, D3D12_DSV_FLAGS,
    D3D12_RENDER_TARGET_VIEW_DESC, D3D12_RTV_DIMENSION, D3D12_SHADER_RESOURCE_VIEW_DESC,
    D3D12_SHADER_RESOURCE_VIEW_DESC_0, D3D12_SRV_DIMENSION, D3D12_UAV_DIMENSION,
    D3D12_UNORDERED_ACCESS_VIEW_DESC, D3D12_UNORDERED_ACCESS_VIEW_DESC_0,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use super::targets::{self, TargetKind, TargetPlan, TargetRange};
use super::view::*;

/// The engine's default mapping.
const IDENTITY_MAPPING: u32 = 0x1688;

fn srv(format: i32, dimension: i32) -> D3D12_SHADER_RESOURCE_VIEW_DESC {
    D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT(format),
        ViewDimension: D3D12_SRV_DIMENSION(dimension),
        Shader4ComponentMapping: IDENTITY_MAPPING,
        ..Default::default()
    }
}

#[test]
fn engine_desc_layouts_are_the_desktop_ones() {
    // Offsets the engine writes.
    assert_eq!(std::mem::size_of::<D3D12_SHADER_RESOURCE_VIEW_DESC>(), 40);
    assert_eq!(std::mem::offset_of!(D3D12_SHADER_RESOURCE_VIEW_DESC, Anonymous), 16);
    assert_eq!(std::mem::size_of::<D3D12_UNORDERED_ACCESS_VIEW_DESC>(), 40);
    assert_eq!(std::mem::offset_of!(D3D12_UNORDERED_ACCESS_VIEW_DESC, Anonymous), 8);
    assert_eq!(std::mem::size_of::<D3D12_RENDER_TARGET_VIEW_DESC>(), 24);
    assert_eq!(std::mem::offset_of!(D3D12_RENDER_TARGET_VIEW_DESC, Anonymous), 8);
    assert_eq!(std::mem::size_of::<D3D12_DEPTH_STENCIL_VIEW_DESC>(), 24);
    assert_eq!(std::mem::offset_of!(D3D12_DEPTH_STENCIL_VIEW_DESC, Anonymous), 12);
}

#[test]
fn srv_maps_console_depth_formats_and_keeps_desktop_formats() {
    // 120 (console stencil plane of D16S8) -> 22 X32_TYPELESS_G8X24_UINT,
    // 119 (its depth plane) -> 21 R32_FLOAT_X8X24_TYPELESS (host D32S8).
    assert_eq!(srv_desc(&srv(120, 4)).unwrap().Format, DXGI_FORMAT(22));
    assert_eq!(srv_desc(&srv(119, 4)).unwrap().Format, DXGI_FORMAT(21));
    // 28 R8G8B8A8_UNORM passes through.
    assert_eq!(srv_desc(&srv(28, 4)).unwrap().Format, DXGI_FORMAT(28));
    assert_eq!(srv_desc(&srv(0, 4)).err().unwrap(), VIEW_FORMAT);
}

#[test]
fn srv_dimension_and_mapping_are_checked() {
    assert_eq!(srv_desc(&srv(28, 0)).err().unwrap(), VIEW_DIMENSION);
    assert_eq!(srv_desc(&srv(28, 11)).err().unwrap(), VIEW_DIMENSION);
    let mut desc = srv(28, 9);
    assert!(srv_desc(&desc).is_ok());
    desc.Shader4ComponentMapping = 0x0688; // bit 12 missing
    assert_eq!(srv_desc(&desc).err().unwrap(), VIEW_MAPPING);
    desc.Shader4ComponentMapping = 0x1000 | 7; // component 7 undefined
    assert_eq!(srv_desc(&desc).err().unwrap(), VIEW_MAPPING);
}

/// The engine's kind-`0xC4` desc: format 0, dimension 11, mapping 0x1688,
/// location = the TLAS node.
fn rtas(location: u64) -> D3D12_SHADER_RESOURCE_VIEW_DESC {
    let mut desc = srv(0, DIMENSION_RTAS);
    desc.Anonymous.RaytracingAccelerationStructure.Location = location;
    desc
}

#[test]
fn rtas_srv_takes_the_node_location_with_no_resource() {
    let desc = rtas_srv_desc(&rtas(0x7_0000_0100), true).expect("the engine's TLAS view");
    // SAFETY: the dimension names the acceleration-structure arm.
    assert_eq!(unsafe { desc.Anonymous.RaytracingAccelerationStructure.Location }, 0x7_0000_0100);
    assert_eq!(desc.ViewDimension.0, DIMENSION_RTAS);
}

#[test]
fn rtas_srv_refuses_a_resource_a_format_or_a_bad_location() {
    assert_eq!(rtas_srv_desc(&rtas(0x100), false).err().unwrap(), RTAS_SHAPE);
    let mut typed = rtas(0x100);
    typed.Format = DXGI_FORMAT(28);
    assert_eq!(rtas_srv_desc(&typed, true).err().unwrap(), RTAS_SHAPE);
    assert_eq!(rtas_srv_desc(&rtas(0), true).err().unwrap(), RTAS_LOCATION);
    assert_eq!(rtas_srv_desc(&rtas(0x180), true).err().unwrap(), RTAS_LOCATION);
    let mut mapped = rtas(0x100);
    mapped.Shader4ComponentMapping = 0x0688;
    assert_eq!(rtas_srv_desc(&mapped, true).err().unwrap(), VIEW_MAPPING);
}

#[test]
fn buffer_srv_takes_the_raw_flag_only() {
    // R32_TYPELESS, BUFFER, raw.
    let mut desc = srv(39, 1);
    desc.Anonymous = D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
        Buffer: D3D12_BUFFER_SRV {
            FirstElement: 4,
            NumElements: 16,
            StructureByteStride: 0,
            Flags: D3D12_BUFFER_SRV_FLAGS(1),
        },
    };
    assert!(srv_desc(&desc).is_ok());
    desc.Anonymous.Buffer.Flags = D3D12_BUFFER_SRV_FLAGS(2);
    assert_eq!(srv_desc(&desc).err().unwrap(), VIEW_FLAGS);
}

#[test]
fn uav_refuses_a_counter_offset_and_unknown_dimensions() {
    let mut desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT(41),
        ViewDimension: D3D12_UAV_DIMENSION(4),
        ..Default::default()
    };
    assert!(uav_desc(&desc).is_ok());
    desc.ViewDimension = D3D12_UAV_DIMENSION(9);
    assert_eq!(uav_desc(&desc).err().unwrap(), VIEW_DIMENSION);
    desc.ViewDimension = D3D12_UAV_DIMENSION(1);
    desc.Anonymous = D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
        Buffer: D3D12_BUFFER_UAV {
            FirstElement: 0,
            NumElements: 4,
            StructureByteStride: 0,
            CounterOffsetInBytes: 16,
            Flags: D3D12_BUFFER_UAV_FLAGS(0),
        },
    };
    assert_eq!(uav_desc(&desc).err().unwrap(), UAV_COUNTER);
}

#[test]
fn rtv_and_dsv_descs_are_checked() {
    let rtv = D3D12_RENDER_TARGET_VIEW_DESC {
        Format: DXGI_FORMAT(10),
        ViewDimension: D3D12_RTV_DIMENSION(4),
        ..Default::default()
    };
    assert!(rtv_desc(&rtv).is_ok());
    let bad = D3D12_RENDER_TARGET_VIEW_DESC {
        ViewDimension: D3D12_RTV_DIMENSION(0),
        ..rtv
    };
    assert_eq!(rtv_desc(&bad).err().unwrap(), VIEW_DIMENSION);

    // Compact +0x3F 118 -> host 20 (D32_FLOAT_S8X24_UINT), read-only depth +
    // stencil.
    let dsv = D3D12_DEPTH_STENCIL_VIEW_DESC {
        Format: DXGI_FORMAT(118),
        ViewDimension: D3D12_DSV_DIMENSION(3),
        Flags: D3D12_DSV_FLAGS(3),
        ..Default::default()
    };
    assert_eq!(dsv_desc(&dsv).unwrap().Format, DXGI_FORMAT(20));
    let flags = D3D12_DEPTH_STENCIL_VIEW_DESC {
        Flags: D3D12_DSV_FLAGS(4),
        ..dsv
    };
    assert_eq!(dsv_desc(&flags).err().unwrap(), VIEW_FLAGS);
    let dimension = D3D12_DEPTH_STENCIL_VIEW_DESC {
        ViewDimension: D3D12_DSV_DIMENSION(7),
        ..dsv
    };
    assert_eq!(dsv_desc(&dimension).err().unwrap(), VIEW_DIMENSION);
}

#[test]
fn target_plan_needs_a_link_sized_power_of_two_increment() {
    assert_eq!(TargetPlan::new(4096, 2).unwrap_err(), targets::TARGET_INCREMENT);
    assert_eq!(TargetPlan::new(4096, 24).unwrap().increment(), 24);
    assert_eq!(TargetPlan::new(0, 32).unwrap_err(), targets::TARGET_SPAN);
    let plan = TargetPlan::new(4096, 32).unwrap();
    assert_eq!(plan.span(), 4096 * 32);
    assert_eq!(plan.engine_block().len() * 8, plan.span());
}

#[test]
fn target_range_translates_by_one_offset() {
    let range = TargetRange {
        engine_start: 0x10_0000,
        native_start: 0x7000_0000,
        span: 4 * 32,
        increment: 32,
    };
    assert_eq!(range.native(0x10_0000), Some(0x7000_0000));
    assert_eq!(range.native(0x10_0000 + 3 * 32), Some(0x7000_0000 + 3 * 32));
    assert_eq!(range.native(0x10_0000 + 4 * 32), None);
    assert_eq!(range.native(0x10_0000 + 8), None);
    assert_eq!(range.native(0x0F_FFE0), None);
}

/// The DSV increment on RDNA3 is 224: handles on its boundaries translate,
/// others do not (live stop `descriptor-dsv-destination` dst = start + 224).
#[test]
fn target_range_takes_a_non_power_of_two_increment() {
    let range = TargetRange { engine_start: 0x10_0000, native_start: 0x7000_0000, span: 2048 * 224, increment: 224 };
    assert_eq!(range.native(0x10_0000 + 224), Some(0x7000_0000 + 224));
    assert_eq!(range.native(0x10_0000 + 2047 * 224), Some(0x7000_0000 + 2047 * 224));
    assert_eq!(range.native(0x10_0000 + 32), None);
    assert_eq!(range.native(0x10_0000 + 2048 * 224), None);
}

#[test]
fn a_dsv_heap_publishes_once_and_retires() {
    // The DSV slot is used only by this test in this crate's unit tests.
    let block = TargetPlan::new(8, 32).unwrap().engine_block();
    let engine_start = block.as_ptr() as usize;
    let range = TargetRange {
        engine_start,
        native_start: 0x5000,
        span: 8 * 32,
        increment: 32,
    };
    targets::publish(TargetKind::Dsv, range).unwrap();
    assert_eq!(targets::publish(TargetKind::Dsv, range).unwrap_err(), targets::TARGET_SECOND);
    let handle = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: engine_start + 64 };
    assert_eq!(super::heaps::native_dsv(handle).map(|h| h.ptr), Some(0x5000 + 64));
    targets::retire(TargetKind::Dsv, engine_start);
    assert_eq!(super::heaps::native_dsv(handle), None);
    targets::publish(TargetKind::Dsv, range).unwrap();
    targets::retire(TargetKind::Dsv, engine_start);
}

#[test]
fn structured_buffer_views_keep_unknown_with_a_stride() {
    let buffer = |stride| D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
        Buffer: D3D12_BUFFER_SRV { FirstElement: 0, NumElements: 8, StructureByteStride: stride, Flags: D3D12_BUFFER_SRV_FLAGS(0) },
    };
    let mut desc = srv(0, 1);
    desc.Anonymous = buffer(16);
    assert_eq!(srv_desc(&desc).unwrap().Format, DXGI_FORMAT(0));
    desc.Format = DXGI_FORMAT(28);
    assert_eq!(srv_desc(&desc).err().unwrap(), VIEW_STRUCTURED_FORMAT);
    desc = srv(0, 1);
    desc.Anonymous = buffer(0);
    assert_eq!(srv_desc(&desc).err().unwrap(), VIEW_FORMAT);
    let fields = srv_fields(core::ptr::null_mut(), &desc);
    assert!(fields.iter().any(|(k, _)| *k == "stride"));
    let mut uav = D3D12_UNORDERED_ACCESS_VIEW_DESC { ViewDimension: D3D12_UAV_DIMENSION(1), ..Default::default() };
    uav.Anonymous = D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
        Buffer: D3D12_BUFFER_UAV { NumElements: 8, StructureByteStride: 4, ..Default::default() },
    };
    assert_eq!(uav_desc(&uav).unwrap().Format, DXGI_FORMAT(0));
}

fn plane_uav(format: i32, mip: u32, plane: u32) -> D3D12_UNORDERED_ACCESS_VIEW_DESC {
    D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT(format),
        ViewDimension: D3D12_UAV_DIMENSION(4),
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Texture2D: windows::Win32::Graphics::Direct3D12::D3D12_TEX2D_UAV { MipSlice: mip, PlaneSlice: plane },
        },
    }
}

/// The engine's plane UAVs of a depth target with companions: D32S8 depth =
/// R32_FLOAT plane 0; D16S8 depth = R16_UNORM plane 0, stencil = R8_UINT plane
/// 1. Each lands on its companion, plane 0, in the companion's format;
/// anything else is `descriptor-uav-companion-shape`.
#[test]
fn plane_uavs_land_on_their_companions() {
    use crate::texture::companion::Companions;
    use enginehook_contract::plan::UavCompanion;
    let (depth, stencil) = (0x1000 as *mut core::ffi::c_void, 0x2000 as *mut core::ffi::c_void);
    let d32s8 = Companions { depth, stencil: std::ptr::null_mut(), kind: UavCompanion::Depth, slices: 1 };
    let d16s8 = Companions { depth, stencil, kind: UavCompanion::DepthStencil, slices: 1 };
    let plane = |d: &D3D12_UNORDERED_ACCESS_VIEW_DESC| unsafe { d.Anonymous.Texture2D.PlaneSlice };

    let (at, desc) = companion_uav_desc(&plane_uav(41, 0, 0), &d32s8).unwrap();
    assert_eq!((at, desc.Format.0, plane(&desc)), (depth, 41, 0));
    let overwritten = Companions { kind: UavCompanion::DepthOverwritten, ..d32s8 };
    let (at, desc) = companion_uav_desc(&plane_uav(41, 0, 0), &overwritten).unwrap();
    assert_eq!((at, desc.Format.0, plane(&desc)), (depth, 41, 0));
    let d32 = Companions { kind: UavCompanion::Depth32, ..d32s8 };
    let (at, desc) = companion_uav_desc(&plane_uav(41, 0, 0), &d32).unwrap();
    assert_eq!((at, desc.Format.0, plane(&desc)), (depth, 41, 0));
    assert_eq!(companion_uav_desc(&plane_uav(62, 0, 1), &d32).err(), Some(UAV_COMPANION_SHAPE), "no stencil plane");
    let overwritten = Companions { kind: UavCompanion::Depth32Overwritten, ..d32s8 };
    let (at, desc) = companion_uav_desc(&plane_uav(41, 0, 0), &overwritten).unwrap();
    assert_eq!((at, desc.Format.0, plane(&desc)), (depth, 41, 0));
    let (at, desc) = companion_uav_desc(&plane_uav(56, 0, 0), &d16s8).unwrap();
    assert_eq!((at, desc.Format.0, plane(&desc)), (depth, 41, 0), "R16_UNORM lands as R32_FLOAT");
    let (at, desc) = companion_uav_desc(&plane_uav(62, 0, 1), &d16s8).unwrap();
    assert_eq!((at, desc.Format.0, plane(&desc)), (stencil, 62, 0), "stencil plane 1 -> companion plane 0");

    for (raw, pair) in [
        (plane_uav(56, 0, 0), &d32s8),
        (plane_uav(41, 0, 0), &d16s8),
        (plane_uav(62, 0, 1), &d32s8),
        (plane_uav(41, 1, 0), &d32s8),
        (plane_uav(56, 0, 1), &d16s8),
        (D3D12_UNORDERED_ACCESS_VIEW_DESC { ViewDimension: D3D12_UAV_DIMENSION(5), ..plane_uav(41, 0, 0) }, &d32s8),
    ] {
        assert_eq!(companion_uav_desc(&raw, pair).err(), Some(UAV_COMPANION_SHAPE));
    }
}

fn array_uav(format: i32, mip: u32, first: u32, size: u32, plane: u32) -> D3D12_UNORDERED_ACCESS_VIEW_DESC {
    D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT(format),
        ViewDimension: D3D12_UAV_DIMENSION(5),
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Texture2DArray: windows::Win32::Graphics::Direct3D12::D3D12_TEX2D_ARRAY_UAV {
                MipSlice: mip,
                FirstArraySlice: first,
                ArraySize: size,
                PlaneSlice: plane,
            },
        },
    }
}

/// The D16 light-depth slot arrays (`UavCompanion::Depth16`): the engine's
/// R16_UNORM depth UAV over the whole array (or 2D for one slice) lands on
/// the R16_UNORM companion as is; a partial array, another mip, plane or
/// format, or a 2D view of an array is refused by name.
#[test]
fn d16_array_uavs_land_on_their_companion_whole() {
    use crate::texture::companion::Companions;
    use enginehook_contract::plan::UavCompanion;
    let depth = 0x1000 as *mut core::ffi::c_void;
    let cube = Companions { depth, stencil: std::ptr::null_mut(), kind: UavCompanion::Depth16, slices: 6 };
    let one = Companions { slices: 1, ..cube };
    let (at, desc) = companion_uav_desc(&array_uav(56, 0, 0, 6, 0), &cube).unwrap();
    let t = unsafe { desc.Anonymous.Texture2DArray };
    assert_eq!((at, desc.Format.0, t.FirstArraySlice, t.ArraySize, t.PlaneSlice), (depth, 56, 0, 6, 0));
    let (at, desc) = companion_uav_desc(&plane_uav(56, 0, 0), &one).unwrap();
    assert_eq!((at, desc.Format.0), (depth, 56));
    assert!(companion_uav_desc(&array_uav(56, 0, 0, 1, 0), &one).is_ok(), "a one-slice array view");
    for (raw, pair) in [
        (array_uav(56, 0, 0, 3, 0), &cube),
        (array_uav(56, 0, 1, 5, 0), &cube),
        (array_uav(56, 1, 0, 6, 0), &cube),
        (array_uav(56, 0, 0, 6, 1), &cube),
        (array_uav(41, 0, 0, 6, 0), &cube),
        (plane_uav(56, 0, 0), &cube),
        (array_uav(62, 0, 0, 6, 1), &cube),
    ] {
        assert_eq!(companion_uav_desc(&raw, pair).err(), Some(UAV_COMPANION_SHAPE));
    }
    // A copied target has no companion: the same view shapes, a null resource.
    let copied = Companions { depth: std::ptr::null_mut(), kind: UavCompanion::Depth16Copied, ..cube };
    let (at, desc) = companion_uav_desc(&array_uav(56, 0, 0, 6, 0), &copied).unwrap();
    assert!(at.is_null());
    assert_eq!(desc.Format.0, 56);
    for raw in [array_uav(56, 0, 0, 3, 0), array_uav(41, 0, 0, 6, 0), array_uav(56, 0, 0, 6, 1)] {
        assert_eq!(companion_uav_desc(&raw, &copied).err(), Some(UAV_COMPANION_SHAPE));
    }
    // The D32 kinds take no array view.
    let d32s8 = Companions { kind: UavCompanion::Depth, ..one };
    assert_eq!(companion_uav_desc(&array_uav(41, 0, 0, 1, 0), &d32s8).err(), Some(UAV_COMPANION_SHAPE));
}
