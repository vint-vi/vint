use super::*;

/// The console **UI ramp** view word: the title's view record carries it and
/// no host twin is proven, so it is not a texel format.
const UI_RAMP: u32 = 1;

/// The shared rows own the refusal: `1` is not a 16-byte format, and
/// [`host_format`] inherits that answer from [`format`] instead of keeping a
/// second row. Restoring `1..=4` in either row fails here.
#[test]
fn the_console_ui_ramp_word_has_no_shared_row() {
    assert_eq!(format(UI_RAMP), None, "code 1 must not be a 16-byte format");
    assert_eq!(
        host_format(UI_RAMP),
        None,
        "the host row must inherit the table's refusal for code 1"
    );
}

/// The pipeline's RT/DSV row maps through [`host_format`] and names its
/// refusal `format-unknown`. Code 1 must refuse there, while the proven
/// depth twins keep their rows.
#[test]
fn the_pipeline_rt_row_refuses_the_ui_ramp_and_keeps_the_depth_twins() {
    assert_eq!(host_format(UI_RAMP), None, "the RT/DSV row refuses code 1");
    assert_eq!(host_format(118), Some(20));
    assert_eq!(host_format(119), Some(21));
    assert_eq!(host_format(120), Some(22));
    // The twins still resolve through the shared table, not a second one.
    assert_eq!(format(118).map(|f| (f.bytes, f.stencil)), Some((2, true)));
}

/// The measured 128-bit family keeps its row: refusing code 1 must not
/// delete the formats the engine's table proves (`3` is a page-in format).
#[test]
fn the_measured_128_bit_format_keeps_its_row() {
    assert_eq!(
        format(3),
        Some(Format {
            bytes: 16,
            block: 1,
            stencil: false,
            colour: true,
        })
    );
    assert_eq!(host_format(3), Some(3));
}

/// The 96-bit `R32G32B32` family is a buffer-view format only: typed buffer
/// SRVs take FLOAT/UINT/SINT as they are, the shared texel table (textures,
/// RT/DSV rows, typed UAVs) keeps refusing them, and TYPELESS is no view.
#[test]
fn the_96_bit_family_is_a_buffer_view_format_only() {
    for code in 6..=8 {
        assert_eq!(buffer_view_format(code), Some(code));
        assert_eq!(format(code), None, "no texel row for {code}");
        assert_eq!(host_format(code), None, "no RT/texture row for {code}");
    }
    assert_eq!(buffer_view_format(5), None, "R32G32B32_TYPELESS is no view format");
    assert_eq!(buffer_view_format(UI_RAMP), None);
    assert_eq!(buffer_view_format(2), Some(2));
    assert_eq!(buffer_view_format(118), Some(20), "the shared rows still map");
}

/// The XOR render and depth swizzles keep a 3D texture thin (one depth slice
/// per slice); each mip still halves the depth, and placement is the 2D
/// array's of the same slices. Same rule as `enginehook-formats`.
#[test]
fn thin_3d_mip_chain_halves_its_depth() {
    for swizzle in [Swizzle::SW_64KB_R_X, Swizzle::SW_64KB_Z_X] {
        let base = Desc {
            dimension: Dimension::Tex3d,
            width: 256,
            height: 256,
            depth: 17,
            mips: 7,
            element_bytes: 4,
            block: 1,
            samples: 1,
            swizzle,
        };
        let chain = Layout::new(&base).unwrap();
        assert!(!chain.thick);
        let array = Layout::new(&Desc { dimension: Dimension::Tex2d, ..base }).unwrap();
        assert_eq!((chain.slice_size, chain.size), (array.slice_size, array.size));
        let depths: Vec<u32> = chain.mips.iter().map(|m| m.depth_pitch).collect();
        assert_eq!(depths, [17, 9, 5, 3, 2, 1, 1], "{swizzle:?}");
        for (m, a) in chain.mips.iter().zip(&array.mips) {
            assert_eq!((m.offset, m.tail), (a.offset, a.tail), "{swizzle:?}");
        }
    }
}
