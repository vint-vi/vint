use super::*;

/// Every DXGI value with a row: the parent is a member of the same family,
/// and every pair of members casts as `Family` both ways (planar families
/// excepted: D3D12 lists no planar castable format).
#[test]
fn every_family_round_trips() {
    for a in 0..=255u32 {
        let Some(fa) = family(a) else { continue };
        let parent = family(u32::from(fa.parent)).expect("the parent has a row");
        assert_eq!(parent.parent, fa.parent, "{a}");
        assert_eq!((parent.unit, parent.block, parent.planar), (fa.unit, fa.block, fa.planar), "{a}");
        for b in 0..=255u32 {
            let Some(fb) = family(b) else { continue };
            let got = cast(a, b);
            if a == b {
                assert_eq!(got, Ok(Cast::Same));
            } else if fa.planar || fb.planar {
                assert_eq!(got, Err(NoCast::Incompatible), "{a} -> {b}");
            } else if fa.parent == fb.parent {
                assert_eq!(got, Ok(Cast::Family), "{a} -> {b}");
                assert_eq!(cast(b, a), Ok(Cast::Family), "{b} -> {a}");
            }
        }
    }
}

/// The table agrees with the shared texel table on every number both know:
/// the same element (block) size (planar families aside), the same
/// block-compressed flag.
#[test]
fn the_family_table_agrees_with_the_texel_table() {
    let mut rows = 0;
    for v in 0..=255u32 {
        if let (Some(f), Some(t)) = (family(v), format(v)) {
            // The console sizes a depth-stencil format by its depth plane
            // (4 bytes for D32S8); DXGI's unit is the interleaved element.
            if !f.planar {
                assert_eq!(u32::from(f.unit), t.bytes, "{v}");
            }
            assert_eq!(f.block, t.block == 4, "{v}");
            rows += 1;
        }
    }
    // Every texel row except the console UI ramp and the console-private
    // numbers (118..120 depth twins, 116/117, 189..191) is a DXGI member.
    assert_eq!(rows, (1..=255u32).filter(|&v| format(v).is_some()).count() - 8);
}

/// The proven pair (R32_UINT written as UAV, read as R9G9B9E5) and the
/// relaxed rule's siblings cast; the D3D12 rules' exclusions are refused.
#[test]
fn the_cast_rule() {
    assert_eq!(cast(42, 67), Ok(Cast::Relaxed));
    assert_eq!(cast(28, 29), Ok(Cast::Family), "R8G8B8A8 UNORM -> UNORM_SRGB");
    assert_eq!(cast(87, 91), Ok(Cast::Family), "B8G8R8A8 UNORM -> UNORM_SRGB");
    assert_eq!(cast(28, 87), Ok(Cast::Relaxed), "RGBA8 -> BGRA8, same size");
    assert_eq!(cast(28, 41), Ok(Cast::Relaxed));
    assert_eq!(cast(41, 40), Ok(Cast::Family), "a depth member in its own family");
    assert_eq!(cast(28, 40), Err(NoCast::Incompatible), "a depth member outside its family");
    assert_eq!(cast(28, 10), Err(NoCast::Incompatible), "another element size");
    assert_eq!(cast(71, 72), Ok(Cast::Family), "BC1 UNORM -> SRGB");
    assert_eq!(cast(71, 16), Err(NoCast::Incompatible), "BC1 -> R32G32 (block)");
    assert_eq!(cast(20, 21), Err(NoCast::Incompatible), "planar");
    assert_eq!(cast(28, 103), Err(NoCast::Unknown), "NV12");
}

/// Numbers with no exact DXGI family have no row and no host format.
#[test]
fn unmapped_numbers_are_refused() {
    for v in [0u32, 66, 68, 69, 100, 103, 114, 116, 117, 121, 130, 189, 190, 191, 256] {
        assert_eq!(family(v), None, "{v}");
        assert_eq!(host_format(v), None, "{v}");
    }
    assert_eq!(cast(116, 116), Ok(Cast::Same), "no cast asked");
    assert_eq!(cast(28, 116), Err(NoCast::Unknown));
}

/// The typeless members are each family's parent and the depth-stencil
/// plane views; the `B8G8R8A8`/`B8G8R8X8` typeless values are 90 and 92.
#[test]
fn typeless_members() {
    let typeless: Vec<u32> = (0..=255).filter(|&v| is_typeless(v)).collect();
    assert_eq!(
        typeless,
        [1, 5, 9, 15, 19, 21, 22, 23, 27, 33, 39, 44, 46, 47, 48, 53, 60, 70, 73, 76, 79, 82, 90, 92, 94, 97]
    );
}
