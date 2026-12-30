//! The stand-in rule and its consumers, in either flavour: the tests of a
//! table take the NVIDIA rows, the tests of a whole path expect what the build
//! under test does. WARP takes formats an NVIDIA card refuses, so what a card
//! says is given, not asked.

use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;

use super::*;
use crate::descriptor::compat;
use crate::texture::gpu_detile::tests::warp_device;

const ROWS: &[(u32, u32)] = &gpu_build::NVIDIA_STAND_INS;

/// What a card with every use but `one` and `two` answers.
fn without(one: D3D12_FORMAT_SUPPORT1, two: D3D12_FORMAT_SUPPORT2) -> D3D12_FEATURE_DATA_FORMAT_SUPPORT {
    D3D12_FEATURE_DATA_FORMAT_SUPPORT {
        Support1: D3D12_FORMAT_SUPPORT1(!one.0),
        Support2: D3D12_FORMAT_SUPPORT2(!two.0),
        ..Default::default()
    }
}

/// A card that has no typed unordered access of the three formats.
fn nvidia(format: i32) -> D3D12_FEATURE_DATA_FORMAT_SUPPORT {
    if matches!(format, 86 | 115 | 67) {
        without(D3D12_FORMAT_SUPPORT1_TYPED_UNORDERED_ACCESS_VIEW, D3D12_FORMAT_SUPPORT2_UAV_TYPED_LOAD)
    } else {
        without(D3D12_FORMAT_SUPPORT1(0), D3D12_FORMAT_SUPPORT2(0))
    }
}

fn desc(format: i32, flags: D3D12_RESOURCE_FLAGS) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: 64,
        Height: 64,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT(format),
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: flags,
        ..Default::default()
    }
}

#[test]
fn only_the_nvidia_flavour_changes_a_targets_format() {
    for format in 0..=132u32 {
        let (host, srgb) = match format {
            86 | 115 => (28, 28),
            67 => (10, 10),
            29 => (29, 27),
            91 => (91, 90),
            93 => (93, 92),
            other => (other, other),
        };
        let want = if gpu_build::NVIDIA {
            (host, srgb)
        } else if gpu_build::INTEL && format == 67 {
            // The one format Intel's cards have no target of; sRGB stays.
            (10, 10)
        } else {
            (format, format)
        };
        assert_eq!((of(format), written(of(format))), want, "{format}");
        // A stand-in has no stand-in: the rule may be applied twice (a list
        // this build recorded is read back through it).
        assert_eq!(of(of(format)), of(format));
    }
}

#[test]
fn a_view_takes_the_format_its_texture_was_made_in() {
    for (title, host) in gpu_build::NVIDIA_STAND_INS.map(|(a, b)| (a as i32, b as i32)) {
        for kind in [Kind::Rtv, Kind::Uav, Kind::Srv] {
            assert_eq!(view_in(ROWS, kind, Some(host), title), Ok(host));
            assert_eq!(view_in(ROWS, kind, Some(host), host), Ok(host));
        }
        // A sampled texture keeps its format, and so do its views.
        assert_eq!(view_in(ROWS, Kind::Srv, Some(title), title), Ok(title));
        assert_eq!(view_in(ROWS, Kind::Srv, None, title), Ok(title));
        // A write the card has no form of never reaches it.
        assert_eq!(view_in(ROWS, Kind::Uav, None, title), Ok(host));
        assert_eq!(view_in(ROWS, Kind::Rtv, Some(title), title), Err(VIEW_REFUSED));
        assert_eq!(view_in(ROWS, Kind::Uav, Some(title), title), Err(VIEW_REFUSED));
    }
    // The title's one cast is read only: R32_UINT seen as R9G9B9E5.
    assert_eq!(view_in(ROWS, Kind::Srv, Some(42), 67), Ok(67));
    assert_eq!(view_in(ROWS, Kind::Uav, Some(42), 42), Ok(42));
}

/// Intel's one row leaves the two formats its cards do take as they are.
#[test]
fn intels_row_stands_in_for_the_shared_exponent_format_alone() {
    let rows: &[(u32, u32)] = &gpu_build::INTEL_STAND_INS;
    assert_eq!([67, 86, 115, 29].map(|format| stand_in(rows, format)), [10, 86, 115, 29]);
    assert_eq!(view_in(rows, Kind::Rtv, Some(10), 67), Ok(10));
    assert_eq!(view_in(rows, Kind::Rtv, Some(67), 67), Err(VIEW_REFUSED));
    assert_eq!(view_in(rows, Kind::Srv, Some(67), 67), Ok(67));
    assert_eq!(view_in(rows, Kind::Uav, Some(86), 86), Ok(86));
    assert_eq!(copies_in(rows, 10, 67), Err(COPY));
    assert_eq!(copies_in(rows, 28, 86), Ok(()));
}

#[test]
fn a_copy_between_two_texel_sizes_is_refused_by_name() {
    for (title, host) in gpu_build::NVIDIA_STAND_INS.map(|(a, b)| (a as i32, b as i32)) {
        assert_eq!(copies_in(ROWS, host, title), Err(COPY));
        assert_eq!(copies_in(ROWS, title, host), Err(COPY));
        assert_eq!(copies_in(ROWS, host, host), Ok(()));
        assert_eq!(copies_in(ROWS, title, title), Ok(()));
    }
    assert_eq!(copies_in(ROWS, 0, 0), Ok(()));
    assert_eq!(copies_in(ROWS, 41, 42), Ok(()));
}

#[test]
fn the_start_line_names_each_refused_use_and_its_stand_in() {
    assert_eq!(refused_formats(ROWS, nvidia), "67:uav+load>10,86:uav+load>28");
    assert_eq!(refused_formats(ROWS, |_| without(D3D12_FORMAT_SUPPORT1(0), D3D12_FORMAT_SUPPORT2(0))), "none");
    // What every Arc answers for `R9G9B9E5`, and the Intel flavour's one row.
    let intel = |format| match format {
        67 => without(D3D12_FORMAT_SUPPORT1_RENDER_TARGET | D3D12_FORMAT_SUPPORT1_BLENDABLE, D3D12_FORMAT_SUPPORT2_UAV_TYPED_LOAD),
        _ => without(D3D12_FORMAT_SUPPORT1(0), D3D12_FORMAT_SUPPORT2(0)),
    };
    assert_eq!(refused_formats(&gpu_build::INTEL_STAND_INS, intel), "67:rt+blend+load>10");
    let no_target = |format| match format {
        87 => without(D3D12_FORMAT_SUPPORT1_RENDER_TARGET, D3D12_FORMAT_SUPPORT2(0)),
        20 => without(D3D12_FORMAT_SUPPORT1_DEPTH_STENCIL, D3D12_FORMAT_SUPPORT2(0)),
        _ => without(D3D12_FORMAT_SUPPORT1(0), D3D12_FORMAT_SUPPORT2(0)),
    };
    assert_eq!(refused_formats(ROWS, no_target), "20:ds,87:rt");
}

#[test]
fn a_stop_names_the_refused_use() {
    let (rt, uav, ds) = (
        D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
    );
    let none = D3D12_FEATURE_DATA_FORMAT_SUPPORT::default();
    assert_eq!(refused_in(&desc(86, rt | uav), nvidia), Some(NO_UNORDERED));
    assert_eq!(refused_in(&desc(86, rt), nvidia), None);
    assert_eq!(refused_in(&desc(86, rt), |_| none), Some(NO_TARGET));
    assert_eq!(refused_in(&desc(86, rt | uav), |_| none), Some(NO_TARGET_NO_UNORDERED));
    assert_eq!(refused_in(&desc(20, ds), |_| none), Some(NO_DEPTH));
    // A typeless texture's uses are its views'; a sampled one asks nothing.
    assert_eq!(refused_in(&desc(27, rt | uav), |_| none), None);
    assert_eq!(refused_in(&desc(86, D3D12_RESOURCE_FLAG_NONE), |_| none), None);
}

/// Every title view of a target passes `compat::resolve`: it answers the
/// format the texture has, and the device takes the three views.
#[test]
fn the_views_of_a_made_target_agree_with_it() {
    let device = warp_device();
    for title in [86u32, 115, 67, 29] {
        let made = written(of(title)) as i32;
        let flags = D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET | D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
        let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let mut texture: Option<ID3D12Resource> = None;
        // SAFETY: a live device, complete descriptions, a valid out slot.
        unsafe {
            device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc(made, flags), D3D12_RESOURCE_STATE_COMMON, None, &mut texture)
        }
        .expect("the target");
        let texture = texture.expect("the target");
        let format = DXGI_FORMAT(title as i32);
        let mut rtv = D3D12_RENDER_TARGET_VIEW_DESC { Format: format, ViewDimension: D3D12_RTV_DIMENSION_TEXTURE2D, ..Default::default() };
        let mut srv = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: format,
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() } },
        };
        let mut uav = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: DXGI_FORMAT(crate::descriptor::shape::uav_texture_format(title as i32)),
            ViewDimension: D3D12_UAV_DIMENSION_TEXTURE2D,
            ..Default::default()
        };
        compat::resolve(Some(&texture), &mut rtv).expect("rtv");
        compat::resolve(Some(&texture), &mut srv).expect("srv");
        compat::resolve(Some(&texture), &mut uav).expect("uav");
        let view = of(title) as i32;
        assert_eq!((rtv.Format.0, srv.Format.0), (view, view), "{title}");
        assert_eq!(uav.Format.0, if title == 29 { 28 } else { view });
    }
}
