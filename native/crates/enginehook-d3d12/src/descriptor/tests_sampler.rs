//! Slot `0x1E8` sampler decode. Device-free.

use super::targets::TargetRange;
use super::sampler::*;
use enginehook_contract::sampler as table;

/// The builder's desc for a title state: address bytes `+1..+3`, bias `+4`,
/// aniso `+8 & 0x1F`, compare `+9`, D3D12 filter word `+0xA`, border `+0xC`,
/// LODs `+0x1C/+0x20`.
fn built(filter: u32, address: [u32; 3], aniso: u32, compare: u32, bias: f32) -> ConsoleSamplerDesc {
    let xy = |bit: u32| if filter & 0x40 != 0 { 3 } else if filter & bit != 0 { 1 } else { 2 };
    let mode = [0, 0, 1, 2][(filter >> 7) as usize & 3];
    ConsoleSamplerDesc {
        filter_mag: xy(0x4),
        filter_min: xy(0x10),
        filter_mip: if filter & 0x1 != 0 { 2 } else { 1 },
        filter_z: if filter & 0x4 != 0 { 2 } else { 1 },
        filter_mode: mode,
        address_u: address[0],
        address_v: address[1],
        address_w: address[2],
        min_lod: 0.0,
        max_lod: 12.0,
        mip_lod_bias_secondary: bias,
        max_anisotropy: aniso,
        comparison_func: if filter & 0x80 != 0 { compare } else { 1 },
        border_color: [0.25, 0.5, 0.75, 1.0],
        ..Default::default()
    }
}

#[test]
fn the_ui_linear_wrap_sampler_is_min_mag_mip_linear() {
    // State `00 01 01 01 | 0.0 | 01 01 15 00 | 0 x4 | 0.0 | 12.0`.
    let native = sampler_desc(&built(0x15, [1, 1, 1], 1, 1, 0.0), false).unwrap();
    assert_eq!(native.Filter.0, 0x15);
    assert_eq!([native.AddressU.0, native.AddressV.0, native.AddressW.0], [1, 1, 1]);
    assert_eq!(native.ComparisonFunc.0, 1);
    assert_eq!(native.MaxLOD, 12.0);
    assert_eq!(native.BorderColor, [0.25, 0.5, 0.75, 1.0]);
}

#[test]
fn point_linear_anisotropic_and_reduction_filters_round_trip() {
    // Same mag/min linearity (the console's Z filter then matches).
    for filter in [0x00, 0x01, 0x14, 0x15, 0x55, 0x100, 0x115, 0x180, 0x195, 0x1D5, 0x155] {
        let aniso = if filter & 0x40 != 0 { 16 } else { 1 };
        let native = sampler_desc(&built(filter, [3, 3, 3], aniso, 1, 0.0), false).unwrap();
        assert_eq!(native.Filter.0 as u32, filter, "filter {filter:#x}");
    }
    // A comparison filter keeps its function.
    for filter in [0x80, 0x95, 0xD5] {
        let aniso = if filter & 0x40 != 0 { 8 } else { 1 };
        let native = sampler_desc(&built(filter, [3, 3, 3], aniso, 4, 0.0), false).unwrap();
        assert_eq!(native.Filter.0 as u32, filter, "filter {filter:#x}");
        assert_eq!(native.ComparisonFunc.0, 4);
    }
}

#[test]
fn the_bias_is_primary_plus_secondary() {
    let mut desc = built(0x15, [1, 1, 1], 1, 1, -1.5);
    desc.mip_lod_bias = 0.25;
    assert_eq!(sampler_desc(&desc, false).unwrap().MipLODBias, -1.25);
}

/// The secondary bias is the console's s1.4 field (`D3DFloatToSigned_1_4`):
/// sixteenths truncated toward zero, magnitude saturated at 31/16. The
/// upscaler's global bias `log2(render / display) - 1` reaches the
/// saturation below half scale (ultra performance: `log2(1/3) - 1`).
#[test]
fn the_secondary_bias_is_the_consoles_s1_4_field() {
    let cases = [
        (0.0, 0.0),
        (-1.5, -1.5),
        (0.7, 0.6875),
        (-0.7, -0.6875),
        (0.03, 0.0),
        (1.9375, 1.9375),
        (-2.0, -1.9375),
        ((1.0f32 / 3.0).log2() - 1.0, -1.9375),
        (5.0, 1.9375),
        (f32::NEG_INFINITY, -1.9375),
    ];
    for (value, console) in cases {
        assert_eq!(secondary_bias(value), Ok(console), "{value}");
        let native = sampler_desc(&built(0x15, [1, 1, 1], 1, 1, value), false).unwrap();
        assert_eq!(native.MipLODBias, console, "{value}");
    }
    assert_eq!(secondary_bias(f32::NAN), Err(SAMPLER_LOD_BIAS_SECONDARY));
}

#[test]
fn aniso_point_takes_one_tap_only_without_anisotropy() {
    // A point filter is `ANISO_POINT` (2); with a ratio of 1 it is a point tap.
    assert_eq!(sampler_desc(&built(0x00, [1, 1, 1], 1, 1, 0.0), false).unwrap().Filter.0, 0);
    assert_eq!(sampler_desc(&built(0x00, [1, 1, 1], 0, 1, 0.0), false).unwrap().Filter.0, 0);
    assert_eq!(sampler_desc(&built(0x00, [1, 1, 1], 4, 1, 0.0), false), Err(table::ANISO_POINT));
}

#[test]
fn mixed_mag_min_filters_refuse_the_console_z_filter() {
    // The builder's Z follows mag; the desktop's third axis follows mag/min.
    for filter in [0x04, 0x05, 0x10, 0x11] {
        assert_eq!(sampler_desc(&built(filter, [1, 1, 1], 1, 1, 0.0), false), Err(table::Z_FILTER), "{filter:#x}");
    }
    let mut none = built(0x04, [1, 1, 1], 1, 1, 0.0);
    none.filter_z = 0;
    assert_eq!(sampler_desc(&none, false).unwrap().Filter.0, 0x04);
    none.filter_z = 3;
    assert_eq!(sampler_desc(&none, false), Err(table::Z_FILTER));
}

#[test]
fn anisotropy_shapes_are_named() {
    // Anisotropic with a point mip: the desktop filter on a device that takes
    // it (OPTIONS19), the named refusal on one that does not.
    assert_eq!(sampler_desc(&built(0x54, [1, 1, 1], 8, 1, 0.0), true).unwrap().Filter.0, 0x54);
    assert_eq!(sampler_desc(&built(0x1D4, [1, 1, 1], 8, 1, 0.0), true).unwrap().Filter.0, 0x1D4);
    assert_eq!(sampler_desc(&built(0x54, [1, 1, 1], 8, 1, 0.0), false), Err(table::ANISO_MIP_POINT_UNSUPPORTED));
    assert_eq!(sampler_desc(&built(0x55, [1, 1, 1], 0, 1, 0.0), false), Err(table::ANISOTROPY));
    assert_eq!(sampler_desc(&built(0x55, [1, 1, 1], 17, 1, 0.0), false), Err(table::ANISOTROPY));
    let mut half = built(0x55, [1, 1, 1], 8, 1, 0.0);
    half.filter_min = 1;
    assert_eq!(sampler_desc(&half, false), Err(table::XY_FILTER));
    half.filter_min = 4;
    assert_eq!(sampler_desc(&half, false), Err(table::XY_FILTER));
}

#[test]
fn every_field_without_a_desktop_value_is_named() {
    let good = || built(0x15, [1, 1, 1], 1, 1, 0.0);
    let cases: [(fn(&mut ConsoleSamplerDesc), &str); 13] = [
        (|d| d.unused_00 = 1, SAMPLER_UNUSED_00),
        (|d| d.filter_mip = 3, table::MIP_FILTER),
        (|d| d.filter_mode = 3, table::FILTER_MODE),
        (|d| d.address_v = 6, table::ADDRESS_MODE),
        (|d| d.address_w = 0, table::ADDRESS_MODE),
        (|d| d.comparison_func = 9, table::COMPARISON_FUNC),
        (|d| d.mip_lod_bias_secondary = f32::NAN, SAMPLER_LOD_BIAS_SECONDARY),
        (|d| d.mip_lod_bias = 16.0, table::LOD_BIAS),
        (|d| d.max_lod = f32::NAN, SAMPLER_LOD),
        (|d| d.unused_38 = 0.5, SAMPLER_UNUSED_38),
        (|d| d.unused_3c = 1, SAMPLER_UNUSED_3C),
        (|d| d.unused_54[1] = 1, SAMPLER_UNUSED_54),
        (|d| d.unused_5c[3] = 1, SAMPLER_UNUSED_5C),
    ];
    assert!(sampler_desc(&good(), false).is_ok());
    for (change, name) in cases {
        let mut desc = good();
        change(&mut desc);
        assert_eq!(sampler_desc(&desc, false), Err(name));
    }
}

#[test]
fn only_a_sampler_heap_slot_is_a_destination() {
    for increment in [16, 32] {
        let range = TargetRange { engine_start: 0x1000, native_start: 0x7000_0000, span: 128 * increment, increment };
        let native = |dst| destination(Some(range), dst).map(|at| at.ptr);
        assert_eq!(native(0x1000 + increment), Ok(0x7000_0000 + increment), "the same index of the native heap");
        assert_eq!(native(0x1000 + 128 * increment), Err(SAMPLER_DESTINATION));
        assert_eq!(native(0x1000 + 8), Err(SAMPLER_DESTINATION));
        assert_eq!(range.native_run(0x1000, 128), Some(0x7000_0000));
        assert_eq!(range.native_run(0x1000 + increment, 128), None, "past the end");
        assert_eq!(range.native_run(0x1000, 0), None);
    }
    assert_eq!(destination(None, 0x1000).err(), Some(SAMPLER_DESTINATION), "no heap");
}

/// Mip NONE reads the view's base level: a point mip with both LOD clamps 0.
#[test]
fn mip_none_is_the_base_level() {
    let mut desc = built(0x15, [1, 1, 1], 1, 1, 0.0);
    desc.filter_mip = 0;
    let native = sampler_desc(&desc, false).unwrap();
    assert_eq!((native.Filter.0, native.MinLOD, native.MaxLOD), (0x14, 0.0, 0.0));
}

// VINT, 2026-12-30. Launcher sampler choices on the native path.
#[test]
fn vint_filter_only_raises_plain_multi_tap_anisotropy() {
    for (filter, level, floor, expected) in [
        (0x55, 4, 0, 4), (0x55, 2, 16, 16), (0x54, 2, 8, 8), (0x55, 8, 4, 8),
        (0x55, 1, 16, 1), (0x15, 1, 16, 1), (0xd5, 4, 16, 4), (0x155, 4, 16, 4), (0x1d5, 4, 16, 4),
    ] {
        let desc = built(filter, [1; 3], level, 4, 0.0);
        let host = configured(&desc, true, floor, table::TextureBias::Off).unwrap();
        assert_eq!(host.MaxAnisotropy, expected, "{filter:#x}");
        assert_eq!(host.Filter.0 as u32, filter);
    }
}

#[test]
fn vint_bias_preserves_primary_and_matches_regular_sharpness() {
    use table::TextureBias::*;
    for (value, policy, expected) in [
        (-1.58, Off, 0.0), (-1.58, Match, -0.58), (-1.58, Full, -1.58),
        (-0.8, Match, 0.0), (0.4, Match, 0.4), (-3.0, Full, -2.0), (-3.0, Console, -1.9375),
    ] {
        let mut desc = built(0x55, [1; 3], 8, 1, value);
        desc.mip_lod_bias = 0.25;
        let host = configured(&desc, false, 0, policy).unwrap();
        assert!((host.MipLODBias - (expected + 0.25)).abs() < 1e-5);
    }
}
