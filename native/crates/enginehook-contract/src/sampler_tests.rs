use super::*;

fn filter(mag: Xy, min: Xy, mip: Mip) -> Filter {
    Filter { mag, min, mip, z: Z::None, reduction: Reduction::Lerp, comparison: false, max_anisotropy: 1 }
}

/// Every value of every console enumeration has a row: a decode, or the
/// named refusal one past the last value.
#[test]
fn every_console_enum_value_has_a_row() {
    for v in 0..4 {
        assert!(xy(v).is_ok());
    }
    assert_eq!(xy(4), Err(XY_FILTER));
    for v in 0..3 {
        assert!(mip(v).is_ok() && z(v).is_ok() && reduction(v).is_ok());
    }
    assert_eq!(mip(3), Err(MIP_FILTER));
    assert_eq!(z(3), Err(Z_FILTER));
    assert_eq!(reduction(3), Err(FILTER_MODE));
    for v in 1..=8 {
        assert_eq!(comparison(v), Ok(v));
    }
    assert_eq!(comparison(0), Err(COMPARISON_FUNC));
    assert_eq!(comparison(9), Err(COMPARISON_FUNC));
}

#[test]
fn address_modes_are_the_five_d3d12_values() {
    for v in 1..=5 {
        assert_eq!(console_address(v), Ok(v), "{v} is the D3D12 value");
    }
    for v in [0, 6, 7, 8, 9] {
        assert_eq!(console_address(v), Err(ADDRESS_MODE));
    }
}

#[test]
fn a_bias_outside_the_range_is_refused() {
    assert_eq!(host_bias(-16.0), Ok(-16.0));
    assert_eq!(host_bias(15.99), Ok(15.99));
    assert_eq!(host_bias(16.0), Err(LOD_BIAS));
    assert_eq!(host_bias(f32::NAN), Err(LOD_BIAS));
}

/// The basic filters round-trip the D3D12 encoding for every reduction.
#[test]
fn basic_filters_and_reductions_round_trip() {
    for (red, bits) in [(Reduction::Lerp, 0), (Reduction::Min, 2), (Reduction::Max, 3)] {
        for word in [0x00, 0x01, 0x04, 0x05, 0x10, 0x11, 0x14, 0x15] {
            let lin = |bit: u32| if word & bit != 0 { Xy::Linear } else { Xy::Point };
            let mip = if word & 1 != 0 { Mip::Linear } else { Mip::Point };
            let f = Filter { reduction: red, ..filter(lin(0x4), lin(0x10), mip) };
            assert_eq!(host_filter(&f).unwrap().word, word | bits << REDUCTION_SHIFT);
        }
    }
    let cmp = Filter { comparison: true, ..filter(Xy::Linear, Xy::Linear, Mip::Point) };
    assert_eq!(host_filter(&cmp).unwrap().word, 0x94);
    assert_eq!(host_filter(&Filter { reduction: Reduction::Min, ..cmp }), Err(FILTER_MODE));
}

#[test]
fn anisotropic_rows() {
    let aniso = |mip, ratio| Filter { max_anisotropy: ratio, ..filter(Xy::AnisoLinear, Xy::AnisoLinear, mip) };
    assert_eq!(host_filter(&aniso(Mip::Linear, 16)).unwrap().word, ANISOTROPIC);
    assert_eq!(host_filter(&aniso(Mip::Point, 8)).unwrap().word, ANISOTROPIC_MIP_POINT);
    let none = host_filter(&aniso(Mip::None, 8)).unwrap();
    assert_eq!((none.word, none.base_level_only), (ANISOTROPIC_MIP_POINT, true));
    assert_eq!(host_filter(&aniso(Mip::Linear, 0)), Err(ANISOTROPY));
    assert_eq!(host_filter(&aniso(Mip::Linear, 17)), Err(ANISOTROPY));
    let half = Filter { max_anisotropy: 8, ..filter(Xy::AnisoLinear, Xy::Linear, Mip::Linear) };
    assert_eq!(host_filter(&half), Err(XY_FILTER));
    // Aniso point: one point tap at ratio 1, refused above.
    let ap = |ratio| Filter { max_anisotropy: ratio, ..filter(Xy::AnisoPoint, Xy::AnisoPoint, Mip::Point) };
    assert_eq!(host_filter(&ap(1)).unwrap().word, 0);
    assert_eq!(host_filter(&ap(4)), Err(ANISO_POINT));
    // The device row: the same word, or the refusal without OPTIONS19.
    assert_eq!(device_filter(0x154, true), Ok(0x154));
    assert_eq!(device_filter(0x154, false), Err(ANISO_MIP_POINT_UNSUPPORTED));
    assert_eq!(device_filter(0x55, false), Ok(0x55));
}

#[test]
fn mip_none_reads_the_base_level_and_z_follows_mag_min() {
    let f = host_filter(&filter(Xy::Linear, Xy::Linear, Mip::None)).unwrap();
    assert_eq!((f.word, f.base_level_only), (0x14, true));
    let with_z = |mag, min, z| host_filter(&Filter { z, ..filter(mag, min, Mip::Point) });
    assert!(with_z(Xy::Point, Xy::Point, Z::Point).is_ok());
    assert!(with_z(Xy::Linear, Xy::Linear, Z::Linear).is_ok());
    assert!(with_z(Xy::Linear, Xy::Point, Z::None).is_ok());
    assert_eq!(with_z(Xy::Linear, Xy::Point, Z::Linear), Err(Z_FILTER));
    assert_eq!(with_z(Xy::Point, Xy::Point, Z::Linear), Err(Z_FILTER));
}
