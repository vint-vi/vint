//! The title's view builders through the view decode: one row per desc shape
//! the engine's SRV, UAV, RTV, DSV, acceleration-structure and node view
//! builders can produce. Each row runs through the production decode
//! ([`super::shape`], [`super::view`], [`super::node_view`],
//! [`super::view_word`]) and must decode; the names the rows settle are listed
//! in the census. Device-free.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUFFER_SRV, D3D12_BUFFER_SRV_FLAGS, D3D12_BUFFER_UAV, D3D12_BUFFER_UAV_FLAGS, D3D12_DEPTH_STENCIL_VIEW_DESC,
    D3D12_DSV_DIMENSION, D3D12_DSV_FLAGS, D3D12_RENDER_TARGET_VIEW_DESC, D3D12_RTV_DIMENSION,
    D3D12_SHADER_RESOURCE_VIEW_DESC, D3D12_SHADER_RESOURCE_VIEW_DESC_0, D3D12_SRV_DIMENSION,
    D3D12_UAV_DIMENSION, D3D12_UNORDERED_ACCESS_VIEW_DESC, D3D12_UNORDERED_ACCESS_VIEW_DESC_0,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use super::shape::{dsv_desc, rtv_desc, srv_desc, uav_desc};
use super::{node_view, view, view_word};

/// The engine's default mapping (`5768`, the request word `2`).
const DEFAULT: u32 = 0x1688;

/// `(request & ~0x1000) ^ 0x1924`.
fn mapping(request: u32) -> u32 {
    (request & !0x1000) ^ 0x1924
}

fn srv(format: i32, dimension: i32, mapping: u32) -> D3D12_SHADER_RESOURCE_VIEW_DESC {
    D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT(format),
        ViewDimension: D3D12_SRV_DIMENSION(dimension),
        Shader4ComponentMapping: mapping,
        ..Default::default()
    }
}

fn buffer_srv(format: i32, count: u32, stride: u32, flags: i32) -> D3D12_SHADER_RESOURCE_VIEW_DESC {
    D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT(format),
        ViewDimension: D3D12_SRV_DIMENSION(1),
        Shader4ComponentMapping: DEFAULT,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_SRV {
                FirstElement: 0,
                NumElements: count,
                StructureByteStride: stride,
                Flags: D3D12_BUFFER_SRV_FLAGS(flags),
            },
        },
    }
}

fn uav(format: i32, dimension: i32) -> D3D12_UNORDERED_ACCESS_VIEW_DESC {
    D3D12_UNORDERED_ACCESS_VIEW_DESC { Format: DXGI_FORMAT(format), ViewDimension: D3D12_UAV_DIMENSION(dimension), ..Default::default() }
}

fn buffer_uav(format: i32, count: u32, stride: u32, flags: i32) -> D3D12_UNORDERED_ACCESS_VIEW_DESC {
    D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT(format),
        ViewDimension: D3D12_UAV_DIMENSION(1),
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_UAV {
                FirstElement: 0,
                NumElements: count,
                StructureByteStride: stride,
                CounterOffsetInBytes: 0,
                Flags: D3D12_BUFFER_UAV_FLAGS(flags),
            },
        },
    }
}

/// Every SRV dimension 2..10, with the default mapping and every mapping the
/// title's requests carry (3886, 804, 2048 and 2852, all from its DDS loader).
#[test]
fn texture_srv_builders_decode_every_dimension_and_request_mapping() {
    let mappings = [DEFAULT, mapping(3886), mapping(804), mapping(2048), mapping(2852)];
    for dimension in 2..=10 {
        for &m in &mappings {
            assert!(srv_desc(&srv(28, dimension, m)).is_ok(), "dimension {dimension} mapping {m:#x}");
        }
    }
    // Depth remaps of texture_update (20 -> 21/22, 40 -> 41, 55 -> 56,
    // 118 -> 119/120): the plane formats decode to their host formats.
    for format in [21, 22, 41, 56, 119, 120] {
        assert!(srv_desc(&srv(format, 4, DEFAULT)).is_ok(), "format {format}");
    }
}

/// The buffer SRV builders.
#[test]
fn buffer_and_null_srv_builders_decode_and_word() {
    for desc in [buffer_srv(57, 8, 0, 0), buffer_srv(39, 8, 0, 1), buffer_srv(0, 8, 2044, 0), buffer_srv(42, 8, 0, 0)] {
        let mut native = srv_desc(&desc).unwrap();
        assert!(view_word::srv_word(&mut native, false).is_ok());
    }
    for dimension in [1, 2, 4, 8, 9] {
        let mut desc = srv(42, dimension, DEFAULT);
        if dimension == 1 {
            desc = buffer_srv(42, 0, 0, 0);
        }
        assert!(srv_desc(&desc).is_ok(), "null view dimension {dimension}");
    }
}

/// The UAV builders.
#[test]
fn uav_builders_decode_and_word() {
    for dimension in [2, 4, 5, 8] {
        for format in [28, 56, 41, 62, 42] {
            assert!(uav_desc(&uav(format, dimension)).is_ok(), "dimension {dimension} format {format}");
        }
    }
    for desc in [buffer_uav(39, 8, 0, 1), buffer_uav(0, 2, 20, 0), buffer_uav(42, 8, 0, 0), buffer_uav(57, 8, 0, 0)] {
        let mut native = uav_desc(&desc).unwrap();
        assert!(view_word::uav_word(&mut native, false).is_ok());
    }
}

#[test]
fn target_builders_decode() {
    for dimension in [2, 4, 5, 6, 7, 8] {
        let desc = D3D12_RENDER_TARGET_VIEW_DESC { Format: DXGI_FORMAT(28), ViewDimension: D3D12_RTV_DIMENSION(dimension), ..Default::default() };
        assert!(rtv_desc(&desc).is_ok(), "rtv dimension {dimension}");
    }
    for dimension in [3, 4, 5, 6] {
        for format in [20, 40, 55, 118] {
            for flags in 0..=3 {
                let desc = D3D12_DEPTH_STENCIL_VIEW_DESC {
                    Format: DXGI_FORMAT(format),
                    ViewDimension: D3D12_DSV_DIMENSION(dimension),
                    Flags: D3D12_DSV_FLAGS(flags),
                    ..Default::default()
                };
                assert!(dsv_desc(&desc).is_ok(), "dsv dimension {dimension} format {format} flags {flags}");
            }
        }
    }
}

/// The one acceleration-structure view: format 0, dimension 11, the default
/// mapping, a null resource.
#[test]
fn the_rtas_builder_decodes() {
    let mut desc = srv(0, view::DIMENSION_RTAS, DEFAULT);
    desc.Anonymous.RaytracingAccelerationStructure.Location = 0x1_0000;
    assert!(view::rtas_srv_desc(&desc, true).is_ok());
}

/// Inside the arena, so the node path decodes it.
#[test]
fn the_frame_constants_node_view_decodes_on_the_arena() {
    let desc = buffer_srv(0, 1, 2044, 0);
    let width = 0x0AE0_0000;
    for offset in [0x80u64, 0x1_0000, 0x0A00_0000 - 0x800] {
        let (arm, bytes, index) = node_view::native_arm(&desc, offset).unwrap();
        assert_eq!(index, 0);
        let (native, word, _) = view::node_srv_desc(DEFAULT, arm, bytes, width).unwrap();
        assert_eq!(native.Format, DXGI_FORMAT(39), "structured views are raw on the host");
        assert_eq!(word & 0x03FF_FFFF, 2044);
    }
}

/// Every static call passes a stride with format 0, or format 0x27 (raw), or a
/// typed format with stride 0.
#[test]
fn the_set_buffer_helper_rows_decode_on_the_arena() {
    let strides = [
        0x4, 0x8, 0xc, 0x10, 0x14, 0x18, 0x1c, 0x20, 0x28, 0x2c, 0x30, 0x34, 0x3c, 0x40, 0x54, 0x5c, 0x64, 0x70, 0x78,
        0x80, 0xb0, 0x150, 0x174, 0x1c8,
    ];
    let width = 0x0AE0_0000;
    for stride in strides {
        let desc = buffer_srv(0, 4, stride, 0);
        let (arm, bytes, _) = node_view::native_arm(&desc, 0x1_0000).unwrap();
        assert!(view::node_srv_desc(DEFAULT, arm, bytes, width).is_ok(), "stride {stride:#x}");
    }
    for (format, flags) in [(0x27, 1), (0x2a, 0), (0x02, 0), (0x36, 0), (0x3e, 0), (0x39, 0)] {
        let desc = buffer_srv(format, 4, 0, flags);
        let (arm, bytes, _) = node_view::native_arm(&desc, 0x1_0000).unwrap();
        assert!(view::node_srv_desc(DEFAULT, arm, bytes, width).is_ok(), "format {format:#x}");
    }
}
