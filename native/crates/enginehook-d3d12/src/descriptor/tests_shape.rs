//! The view decode table ([`super::shape`]): every dimension of every view
//! kind decodes its array, mip and plane words into the span the D3D12 desc
//! names; the format family and buffer arms; the refusal of every inexact
//! shape. Device-free.

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

use super::super::compat::{self, check};
use super::*;

/// Fills the union's words with `10, 11, 12, ..` so a decoded field names
/// the word it came from.
fn numbered<D: ViewDesc>(mut d: D) -> D {
    let at = d.union_mut();
    for i in 0..D::WORDS {
        // SAFETY: `i` words inside the union.
        unsafe { at.add(usize::from(i)).write(10 + u32::from(i)) };
    }
    d
}

fn srv(dimension: i32) -> D3D12_SHADER_RESOURCE_VIEW_DESC {
    numbered(D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        ViewDimension: D3D12_SRV_DIMENSION(dimension),
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        ..Default::default()
    })
}

fn uav(dimension: i32) -> D3D12_UNORDERED_ACCESS_VIEW_DESC {
    numbered(D3D12_UNORDERED_ACCESS_VIEW_DESC { Format: DXGI_FORMAT_R8G8B8A8_UNORM, ViewDimension: D3D12_UAV_DIMENSION(dimension), ..Default::default() })
}

fn rtv(dimension: i32) -> D3D12_RENDER_TARGET_VIEW_DESC {
    numbered(D3D12_RENDER_TARGET_VIEW_DESC { Format: DXGI_FORMAT_R8G8B8A8_UNORM, ViewDimension: D3D12_RTV_DIMENSION(dimension), ..Default::default() })
}

fn dsv(dimension: i32) -> D3D12_DEPTH_STENCIL_VIEW_DESC {
    numbered(D3D12_DEPTH_STENCIL_VIEW_DESC { Format: DXGI_FORMAT_D32_FLOAT, ViewDimension: D3D12_DSV_DIMENSION(dimension), ..Default::default() })
}

/// (resource, ms, mip first, mip count, slice first, slice count, plane).
type Want = (i32, bool, u32, u32, u32, u32, u32);

fn got(s: Span) -> Want {
    (s.resource, s.multisampled, s.mip_first, s.mip_count, s.slice_first, s.slice_count, s.plane)
}

const A: u32 = REST;

#[test]
fn every_srv_dimension_names_its_array_mips_and_plane() {
    let want: [(i32, Want); 10] = [
        (1, (RES_BUFFER, false, 0, 1, 0, A, 0)),
        (2, (RES_1D, false, 10, 11, 0, A, 0)),
        (3, (RES_1D, false, 10, 11, 12, 13, 0)),
        (4, (RES_2D, false, 10, 11, 0, A, 12)),
        (5, (RES_2D, false, 10, 11, 12, 13, 14)),
        (6, (RES_2D, true, 0, 1, 0, A, 0)),
        (7, (RES_2D, true, 0, 1, 10, 11, 0)),
        (8, (RES_3D, false, 10, 11, 0, A, 0)),
        (9, (RES_2D, false, 10, 11, 0, 6, 0)),
        (10, (RES_2D, false, 10, 11, 12, 13 * 6, 0)),
    ];
    for (dimension, w) in want {
        assert_eq!(span(&srv(dimension)).map(got), Some(w), "srv dimension {dimension}");
    }
    // Every remaining cube stays every remaining slice.
    let mut cubes = srv(10);
    cubes.Anonymous.TextureCubeArray.NumCubes = REST;
    assert_eq!(span(&cubes).unwrap().slice_count, REST);
    assert_eq!(span(&srv(0)), None);
    assert_eq!(span(&srv(11)), None, "the acceleration structure names no resource");
}

#[test]
fn every_uav_and_rtv_dimension_names_one_mip_its_slices_and_plane() {
    let want: [(i32, Want); 8] = [
        (1, (RES_BUFFER, false, 0, 1, 0, A, 0)),
        (2, (RES_1D, false, 10, 1, 0, A, 0)),
        (3, (RES_1D, false, 10, 1, 11, 12, 0)),
        (4, (RES_2D, false, 10, 1, 0, A, 11)),
        (5, (RES_2D, false, 10, 1, 11, 12, 13)),
        (6, (RES_2D, true, 0, 1, 0, A, 0)),
        (7, (RES_2D, true, 0, 1, 10, 11, 0)),
        (8, (RES_3D, false, 10, 1, 11, 12, 0)),
    ];
    for (dimension, w) in want {
        assert_eq!(span(&uav(dimension)).map(got), Some(w), "uav dimension {dimension}");
        if dimension != 1 {
            assert_eq!(span(&rtv(dimension)).map(got), Some(w), "rtv dimension {dimension}");
        }
    }
    assert_eq!(span(&rtv(1)).map(|s| s.resource), Some(RES_BUFFER));
    for bad in [0, 9, -1] {
        assert_eq!(span(&uav(bad)), None);
        assert_eq!(span(&rtv(bad)), None);
    }
}

#[test]
fn every_dsv_dimension_names_one_mip_and_its_slices() {
    let want: [(i32, Want); 6] = [
        (1, (RES_1D, false, 10, 1, 0, A, 0)),
        (2, (RES_1D, false, 10, 1, 11, 12, 0)),
        (3, (RES_2D, false, 10, 1, 0, A, 0)),
        (4, (RES_2D, false, 10, 1, 11, 12, 0)),
        (5, (RES_2D, true, 0, 1, 0, A, 0)),
        (6, (RES_2D, true, 0, 1, 10, 11, 0)),
    ];
    for (dimension, w) in want {
        assert_eq!(span(&dsv(dimension)).map(got), Some(w), "dsv dimension {dimension}");
    }
    assert_eq!(span(&dsv(7)), None);
}

#[test]
fn every_row_reads_inside_its_union() {
    fn inside<D: ViewDesc>(table: &[Option<Row>]) {
        for row in table.iter().flatten() {
            for w in [row.mip_first, row.mip_count, row.slice_first, row.slice_count, row.plane] {
                assert!(w == NO || w < D::WORDS, "{:?} word {w} of {}", D::KIND, D::WORDS);
            }
        }
    }
    inside::<D3D12_SHADER_RESOURCE_VIEW_DESC>(&SRV);
    inside::<D3D12_UNORDERED_ACCESS_VIEW_DESC>(&UAV);
    inside::<D3D12_RENDER_TARGET_VIEW_DESC>(&RTV);
    inside::<D3D12_DEPTH_STENCIL_VIEW_DESC>(&DSV);
}

#[test]
fn the_all_slices_mask_resolves_in_every_array_row() {
    let res = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        DepthOrArraySize: 32,
        MipLevels: 10,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        ..Default::default()
    };
    // The live stop shape (format 98 BC7, 2D array, 0xFFF slices on 32).
    let mut s = srv(5);
    s.Anonymous.Texture2DArray = D3D12_TEX2D_ARRAY_SRV { MostDetailedMip: 0, MipLevels: 10, FirstArraySlice: 0, ArraySize: ALL_SLICES, ..Default::default() };
    all_slices(&mut s, &res);
    assert_eq!(unsafe { s.Anonymous.Texture2DArray.ArraySize }, 32);
    let mut r = rtv(5);
    r.Anonymous.Texture2DArray = D3D12_TEX2D_ARRAY_RTV { MipSlice: 0, FirstArraySlice: 2, ArraySize: ALL_SLICES, PlaneSlice: 0 };
    all_slices(&mut r, &res);
    assert_eq!(unsafe { r.Anonymous.Texture2DArray.ArraySize }, 30);
    assert_eq!(check(&res, &span(&r).unwrap()), Ok(()));
    let mut d = dsv(4);
    d.Anonymous.Texture2DArray = D3D12_TEX2D_ARRAY_DSV { MipSlice: 0, FirstArraySlice: 0, ArraySize: ALL_SLICES };
    all_slices(&mut d, &res);
    assert_eq!(unsafe { d.Anonymous.Texture2DArray.ArraySize }, 32);
    // A 3D view's W slices are not an array count.
    let mut w = uav(8);
    w.Anonymous.Texture3D = D3D12_TEX3D_UAV { MipSlice: 0, FirstWSlice: 0, WSize: ALL_SLICES };
    all_slices(&mut w, &res);
    assert_eq!(unsafe { w.Anonymous.Texture3D.WSize }, ALL_SLICES);
}

fn tex(format: DXGI_FORMAT, samples: u32) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: 64,
        Height: 64,
        DepthOrArraySize: 4,
        MipLevels: 1,
        Format: format,
        SampleDesc: DXGI_SAMPLE_DESC { Count: samples, Quality: 0 },
        ..Default::default()
    }
}

#[test]
fn samples_must_agree_both_ways() {
    let one = tex(DXGI_FORMAT_R8G8B8A8_UNORM, 1);
    let four = tex(DXGI_FORMAT_R8G8B8A8_UNORM, 4);
    let mut ms = srv(6);
    ms.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
    assert_eq!(check(&four, &span(&ms).unwrap()), Ok(()));
    assert_eq!(check(&one, &span(&ms).unwrap()), Err(compat::SAMPLES), "a multisampled view of one sample");
    let mut single = srv(4);
    single.Anonymous.Texture2D = D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, ..Default::default() };
    assert_eq!(check(&four, &span(&single).unwrap()), Err(compat::SAMPLES));
}

#[test]
fn a_depth_stencil_plane_format_reads_its_own_plane() {
    let ds = tex(DXGI_FORMAT_R32G8X24_TYPELESS, 1);
    let view = |format: DXGI_FORMAT, plane: u32| {
        let mut d = srv(4);
        d.Format = format;
        d.Anonymous.Texture2D = D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, PlaneSlice: plane, ResourceMinLODClamp: 0.0 };
        check(&ds, &span(&d).unwrap())
    };
    assert_eq!(view(DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS, 0), Ok(()));
    assert_eq!(view(DXGI_FORMAT_X32_TYPELESS_G8X24_UINT, 1), Ok(()));
    assert_eq!(view(DXGI_FORMAT_X32_TYPELESS_G8X24_UINT, 0), Err(compat::PLANE));
    assert_eq!(view(DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS, 1), Err(compat::PLANE));
    assert_eq!(view(DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS, 2), Err(compat::PLANE));
    let d24 = tex(DXGI_FORMAT_R24G8_TYPELESS, 1);
    let mut d = srv(4);
    d.Format = DXGI_FORMAT_X24_TYPELESS_G8_UINT;
    d.Anonymous.Texture2D = D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, PlaneSlice: 1, ResourceMinLODClamp: 0.0 };
    assert_eq!(check(&d24, &span(&d).unwrap()), Ok(()));
    // A single-plane resource has plane 0 only.
    let colour = tex(DXGI_FORMAT_R8G8B8A8_UNORM, 1);
    d.Format = DXGI_FORMAT_R8G8B8A8_UNORM;
    assert_eq!(check(&colour, &span(&d).unwrap()), Err(compat::PLANE));
}

fn buffer_srv(format: i32, stride: u32, flags: i32) -> D3D12_SHADER_RESOURCE_VIEW_DESC {
    D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT(format),
        ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_SRV { FirstElement: 0, NumElements: 4, StructureByteStride: stride, Flags: D3D12_BUFFER_SRV_FLAGS(flags) },
        },
    }
}

#[test]
fn buffer_arms_decode_typed_raw_and_structured() {
    assert_eq!(buffer_element(28, 0, 0), Ok(Element::Typed(4)));
    assert_eq!(buffer_element(6, 0, 0), Ok(Element::Typed(12)));
    assert_eq!(buffer_element(39, 1, 0), Ok(Element::Raw));
    assert_eq!(buffer_element(0, 0, 20), Ok(Element::Structured(20)));
    assert_eq!(buffer_element(42, 1, 0), Err(VIEW_RAW));
    assert_eq!(buffer_element(39, 1, 8), Err(VIEW_RAW));
    assert_eq!(buffer_element(28, 0, 8), Err(VIEW_STRUCTURED_FORMAT));
    assert_eq!(buffer_element(39, 2, 0), Err(VIEW_FLAGS));
    assert_eq!(buffer_element(71, 0, 0), Err(BUFFER_FORMAT), "BC1");
    assert_eq!(buffer_element(20, 0, 0), Err(BUFFER_FORMAT), "depth-stencil");
    assert_eq!(buffer_element(29, 0, 0), Err(BUFFER_FORMAT), "R8G8B8A8_UNORM_SRGB");
    assert_eq!(buffer_element(39, 0, 0), Err(BUFFER_FORMAT), "R32_TYPELESS without the raw flag");
    for format in 0..=130 {
        if enginehook_contract::texture::is_typeless(format) {
            assert_eq!(element_bytes(format as i32), None, "typeless format {format}");
        }
    }
    // Refused by name in every view kind, not handed to the driver.
    assert_eq!(srv_desc(&buffer_srv(29, 0, 0)).err(), Some(BUFFER_FORMAT));
    assert_eq!(srv_desc(&buffer_srv(39, 0, 0)).err(), Some(BUFFER_FORMAT));
    assert_eq!(srv_desc(&buffer_srv(39, 0, 1)).map(|d| d.Format.0), Ok(39), "raw");
    let typeless = D3D12_UNORDERED_ACCESS_VIEW_DESC { Format: DXGI_FORMAT(27), ViewDimension: D3D12_UAV_DIMENSION_BUFFER, ..Default::default() };
    assert_eq!(uav_desc(&typeless).err(), Some(BUFFER_FORMAT));
    // A typed R32G32B32 buffer SRV is a native view (buffer-view row) ...
    assert_eq!(srv_desc(&buffer_srv(6, 0, 0)).map(|d| d.Format.0), Ok(6));
    // ... but no UAV or RTV format.
    let mut u = D3D12_UNORDERED_ACCESS_VIEW_DESC { Format: DXGI_FORMAT(6), ViewDimension: D3D12_UAV_DIMENSION_BUFFER, ..Default::default() };
    assert_eq!(uav_desc(&u).err(), Some(VIEW_FORMAT));
    u.Format = DXGI_FORMAT(42);
    assert_eq!(uav_desc(&u).map(|d| d.Format.0), Ok(42));
    u.Anonymous.Buffer.CounterOffsetInBytes = 16;
    assert_eq!(uav_desc(&u).err(), Some(UAV_COUNTER));
    let r = D3D12_RENDER_TARGET_VIEW_DESC { Format: DXGI_FORMAT(71), ViewDimension: D3D12_RTV_DIMENSION_BUFFER, ..Default::default() };
    assert_eq!(rtv_desc(&r).err(), Some(BUFFER_FORMAT));
    assert_eq!(srv_desc(&buffer_srv(5, 0, 0)).err(), Some(VIEW_FORMAT), "R32G32B32_TYPELESS is no view format");
    assert_eq!(srv_desc(&buffer_srv(42, 0, 1)).err(), Some(VIEW_RAW));
}

#[test]
fn the_numeric_class_and_elements_match_the_dxgi_buffer_formats() {
    assert_eq!(numeric(42), (true, false));
    assert_eq!(numeric(43), (true, true));
    assert_eq!(numeric(41), (false, false));
    assert_eq!(element_bytes(2), Some(16));
    assert_eq!(element_bytes(61), Some(1));
    assert_eq!(element_bytes(87), None);
    assert_eq!(element_bytes(-1), None);
    assert_eq!(element_bytes(500), None);
    assert_eq!(format_plane(21), Some(0));
    assert_eq!(format_plane(47), Some(1));
    assert_eq!(format_plane(28), None);
}

#[test]
fn dimensions_with_no_row_and_bad_flags_are_named() {
    assert_eq!(srv_desc(&srv(11)).err(), Some(VIEW_DIMENSION));
    assert_eq!(uav_desc(&uav(9)).err(), Some(VIEW_DIMENSION));
    assert_eq!(rtv_desc(&rtv(0)).err(), Some(VIEW_DIMENSION));
    assert_eq!(dsv_desc(&dsv(7)).err(), Some(VIEW_DIMENSION));
    let mut d = dsv(3);
    d.Flags = D3D12_DSV_FLAGS(4);
    assert_eq!(dsv_desc(&d).err(), Some(VIEW_FLAGS));
    for dimension in 1..=6 {
        assert!(dsv_desc(&dsv(dimension)).is_ok(), "dsv {dimension}");
    }
    for dimension in 2..=8 {
        assert!(uav_desc(&uav(dimension)).is_ok(), "uav {dimension}");
        assert!(rtv_desc(&rtv(dimension)).is_ok(), "rtv {dimension}");
    }
    for dimension in 2..=10 {
        assert!(srv_desc(&srv(dimension)).is_ok(), "srv {dimension}");
    }
}

#[test]
fn an_srgb_texture_uav_is_made_in_its_unorm_member() {
    for (srgb, unorm) in [(29, 28), (91, 87), (93, 88)] {
        let mut u = uav(4);
        u.Format = DXGI_FORMAT(srgb);
        assert_eq!(uav_desc(&u).map(|d| d.Format.0), Ok(unorm), "uav {srgb}");
        let mut s = srv(4);
        s.Format = DXGI_FORMAT(srgb);
        assert_eq!(srv_desc(&s).map(|d| d.Format.0), Ok(srgb), "srv {srgb}");
    }
}
