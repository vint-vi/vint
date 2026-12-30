//! [`super::compat`]: view descs against their resource, device-free. The
//! runtime agreement on a real device is `texture/tests_placed.rs`.

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use super::compat::*;

fn tex2d(format: DXGI_FORMAT, mips: u16, array: u16, samples: u32) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: 32,
        Height: 16,
        DepthOrArraySize: array,
        MipLevels: mips,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: samples, Quality: 0 },
        ..Default::default()
    }
}

fn srv2d(format: DXGI_FORMAT, first: u32, levels: u32) -> D3D12_SHADER_RESOURCE_VIEW_DESC {
    D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: format,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: first, MipLevels: levels, ..Default::default() },
        },
    }
}

fn srv(res: &D3D12_RESOURCE_DESC, view: &D3D12_SHADER_RESOURCE_VIEW_DESC) -> Result<(), &'static str> {
    check(res, &srv_span(view).unwrap())
}

/// The live stop: the slot construct's `MipLevels 15` on the one-mip slot.
#[test]
fn the_construct_mip_count_past_a_one_mip_slot_is_named() {
    let res = tex2d(DXGI_FORMAT_R8G8B8A8_UNORM, 1, 1, 1);
    assert_eq!(srv(&res, &srv2d(DXGI_FORMAT_R8G8B8A8_UNORM, 0, 15)), Err(MIPS));
    assert_eq!(srv(&res, &srv2d(DXGI_FORMAT_R8G8B8A8_UNORM, 0, 1)), Ok(()));
    assert_eq!(srv(&res, &srv2d(DXGI_FORMAT_R8G8B8A8_UNORM, 0, u32::MAX)), Ok(()));
    assert_eq!(srv(&res, &srv2d(DXGI_FORMAT_R8G8B8A8_UNORM, 1, u32::MAX)), Err(MIPS));
    assert_eq!(srv(&res, &srv2d(DXGI_FORMAT_R8G8B8A8_UNORM, 0, 0)), Err(MIPS));
    let six = tex2d(DXGI_FORMAT_R8G8B8A8_UNORM, 6, 1, 1);
    assert_eq!(srv(&six, &srv2d(DXGI_FORMAT_R8G8B8A8_UNORM, 2, 4)), Ok(()));
    assert_eq!(srv(&six, &srv2d(DXGI_FORMAT_R8G8B8A8_UNORM, 2, 5)), Err(MIPS));
}

#[test]
fn formats_outside_the_family_and_element_size_are_named() {
    let res = tex2d(DXGI_FORMAT_R16G16B16A16_UNORM, 1, 1, 1);
    assert_eq!(srv(&res, &srv2d(DXGI_FORMAT_R8G8B8A8_UNORM, 0, 1)), Err(FORMAT));
    assert_eq!(srv(&res, &srv2d(DXGI_FORMAT_R16G16B16A16_FLOAT, 0, 1)), Ok(()));
    // Same element size: a castable format the resource may carry.
    assert_eq!(srv(&res, &srv2d(DXGI_FORMAT_R32G32_UINT, 0, 1)), Ok(()));
    // A depth-stencil resource: its own family only.
    let ds = tex2d(DXGI_FORMAT_R24G8_TYPELESS, 1, 1, 1);
    assert_eq!(srv(&ds, &srv2d(DXGI_FORMAT_R24_UNORM_X8_TYPELESS, 0, 1)), Ok(()));
    assert_eq!(srv(&ds, &srv2d(DXGI_FORMAT_R8G8B8A8_UNORM, 0, 1)), Err(FORMAT));
    // A format with no row is not compared.
    assert_eq!(srv(&res, &srv2d(DXGI_FORMAT_NV12, 0, 1)), Ok(()));
}

#[test]
fn dimensions_slices_planes_and_samples_are_named() {
    let res = tex2d(DXGI_FORMAT_R8G8B8A8_UNORM, 1, 4, 1);
    let mut view = srv2d(DXGI_FORMAT_R8G8B8A8_UNORM, 0, 1);
    view.ViewDimension = D3D12_SRV_DIMENSION_TEXTURE3D;
    assert_eq!(srv(&res, &view), Err(DIMENSION));
    view.ViewDimension = D3D12_SRV_DIMENSION_TEXTURE2DARRAY;
    view.Anonymous.Texture2DArray =
        D3D12_TEX2D_ARRAY_SRV { MostDetailedMip: 0, MipLevels: 1, FirstArraySlice: 2, ArraySize: 2, ..Default::default() };
    assert_eq!(srv(&res, &view), Ok(()));
    view.Anonymous.Texture2DArray.ArraySize = 3;
    assert_eq!(srv(&res, &view), Err(ARRAY));
    view.ViewDimension = D3D12_SRV_DIMENSION_TEXTURECUBE;
    assert_eq!(srv(&res, &view), Err(ARRAY));
    let mut plane = srv2d(DXGI_FORMAT_R8G8B8A8_UNORM, 0, 1);
    plane.Anonymous.Texture2D.PlaneSlice = 1;
    assert_eq!(srv(&res, &plane), Err(PLANE));
    let ds = tex2d(DXGI_FORMAT_R24G8_TYPELESS, 1, 1, 1);
    plane.Format = DXGI_FORMAT_X24_TYPELESS_G8_UINT;
    assert_eq!(srv(&ds, &plane), Ok(()));
    let ms = tex2d(DXGI_FORMAT_R8G8B8A8_UNORM, 1, 1, 4);
    assert_eq!(srv(&ms, &srv2d(DXGI_FORMAT_R8G8B8A8_UNORM, 0, 1)), Err(SAMPLES));
    let mut msv = srv2d(DXGI_FORMAT_R8G8B8A8_UNORM, 0, 0);
    msv.ViewDimension = D3D12_SRV_DIMENSION_TEXTURE2DMS;
    assert_eq!(srv(&ms, &msv), Ok(()));
    let buffer = D3D12_RESOURCE_DESC { Dimension: D3D12_RESOURCE_DIMENSION_BUFFER, ..res };
    assert_eq!(srv(&buffer, &srv2d(DXGI_FORMAT_R8G8B8A8_UNORM, 0, 1)), Err(DIMENSION));
}

#[test]
fn target_and_uav_spans_check_the_mip_slice() {
    let res = tex2d(DXGI_FORMAT_R8G8B8A8_UNORM, 2, 1, 1);
    let mut rtv = D3D12_RENDER_TARGET_VIEW_DESC {
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        ViewDimension: D3D12_RTV_DIMENSION_TEXTURE2D,
        ..Default::default()
    };
    rtv.Anonymous.Texture2D.MipSlice = 1;
    assert_eq!(check(&res, &super::shape::span(&rtv).unwrap()), Ok(()));
    rtv.Anonymous.Texture2D.MipSlice = 2;
    assert_eq!(check(&res, &super::shape::span(&rtv).unwrap()), Err(MIPS));
    let mut uav = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT_R32_UINT,
        ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
        ..Default::default()
    };
    uav.Anonymous.Texture2D.MipSlice = 1;
    assert_eq!(check(&res, &uav_span(&uav).unwrap()), Ok(()));
    let depth = tex2d(DXGI_FORMAT_D32_FLOAT, 1, 1, 1);
    let mut dsv =
        D3D12_DEPTH_STENCIL_VIEW_DESC { Format: DXGI_FORMAT_D32_FLOAT, ViewDimension: D3D12_DSV_DIMENSION_TEXTURE2D, ..Default::default() };
    assert_eq!(check(&depth, &super::shape::span(&dsv).unwrap()), Ok(()));
    dsv.Anonymous.Texture2D.MipSlice = 1;
    assert_eq!(check(&depth, &super::shape::span(&dsv).unwrap()), Err(MIPS));
}

fn srv_array(first: u32, size: u32) -> D3D12_SHADER_RESOURCE_VIEW_DESC {
    D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_BC7_UNORM,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2DARRAY,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2DArray: D3D12_TEX2D_ARRAY_SRV {
                MostDetailedMip: 0,
                MipLevels: 10,
                FirstArraySlice: first,
                ArraySize: size,
                ..Default::default()
            },
        },
    }
}

fn resolved_srv(
    res: &D3D12_RESOURCE_DESC,
    mut d: D3D12_SHADER_RESOURCE_VIEW_DESC,
) -> (u32, Result<(), &'static str>) {
    super::shape::all_slices(&mut d, res);
    // SAFETY: the test desc is a 2D array.
    (
        unsafe { d.Anonymous.Texture2DArray.ArraySize },
        srv(res, &d),
    )
}

/// The live stop: a 32-slice BC7 array viewed with the engine's all-slices mask.
#[test]
fn the_all_slices_mask_is_the_remaining_slices() {
    let res = tex2d(DXGI_FORMAT_BC7_UNORM, 10, 32, 1);
    assert_eq!(resolved_srv(&res, srv_array(0, ALL_SLICES)), (32, Ok(())));
    assert_eq!(resolved_srv(&res, srv_array(4, ALL_SLICES)), (28, Ok(())));
    assert_eq!(resolved_srv(&res, srv_array(0, 33)), (33, Err(ARRAY)));
    assert_eq!(resolved_srv(&res, srv_array(32, ALL_SLICES)).1, Err(ARRAY));
}

#[test]
fn the_all_slices_mask_in_a_cube_array_is_the_remaining_cubes() {
    let res = tex2d(DXGI_FORMAT_BC7_UNORM, 10, 24, 1);
    let mut d = srv_array(0, 0);
    d.ViewDimension = D3D12_SRV_DIMENSION_TEXTURECUBEARRAY;
    d.Anonymous.TextureCubeArray = D3D12_TEXCUBE_ARRAY_SRV {
        MostDetailedMip: 0,
        MipLevels: 10,
        First2DArrayFace: 6,
        NumCubes: ALL_SLICES,
        ..Default::default()
    };
    super::shape::all_slices(&mut d, &res);
    // SAFETY: the test desc is a cube array.
    assert_eq!(unsafe { d.Anonymous.TextureCubeArray.NumCubes }, 3);
    assert_eq!(srv(&res, &d), Ok(()));
}

#[test]
fn the_all_slices_mask_in_a_uav_array_is_the_remaining_slices() {
    let res = tex2d(DXGI_FORMAT_R8G8B8A8_UNORM, 1, 8, 1);
    let mut d = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2DARRAY,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Texture2DArray: D3D12_TEX2D_ARRAY_UAV {
                MipSlice: 0,
                FirstArraySlice: 2,
                ArraySize: ALL_SLICES,
                PlaneSlice: 0,
            },
        },
    };
    super::shape::all_slices(&mut d, &res);
    // SAFETY: the test desc is a 2D array.
    assert_eq!(unsafe { d.Anonymous.Texture2DArray.ArraySize }, 6);
    assert_eq!(check(&res, &uav_span(&d).unwrap()), Ok(()));
}
