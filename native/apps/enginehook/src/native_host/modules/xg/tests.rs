use super::layout::*;
use super::*;

fn desc(dim: u32, w: u64, h: u32, d: u16, mips: u16, format: u32, layout: u32, misc: u32) -> XgResourceDesc {
    XgResourceDesc {
        dimension: dim,
        alignment: 0,
        width: w,
        height: h,
        depth_or_array_size: d,
        mip_levels: mips,
        format,
        sample_count: 1,
        sample_quality: 0,
        layout,
        misc_flags: misc,
    }
}

/// Creates a computer through the export, as the title does.
fn create(d: &XgResourceDesc) -> *mut Computer {
    let mut out: *mut c_void = std::ptr::null_mut();
    assert_eq!(unsafe { xg_create_texture_computer(d, &mut out) }, S_OK);
    out.cast()
}

/// The record slot 2 writes holds, for every mip, the fields the title reads:
/// where the mip starts, its row pitch and its 2D and whole size; every other
/// byte is zero.
#[test]
fn the_layout_record_places_every_mip() {
    let shapes = [(3, 64, 64, 6), (3, 300, 200, 1), (3, 512, 256, 4), (4, 64, 32, 16), (2, 127, 1, 1)];
    for (dim, w, h, d) in shapes {
        for (format, bytes, block) in [(61, 1u64, 1u32), (28, 4, 1), (2, 16, 1), (71, 8, 4), (98, 16, 4)] {
            for mips in [1u16, 6] {
                for word in [0x100, 0x101, 0x102, 0x105, 0x106, 0x109, 0x10a] {
                    if dim == 2 && (word != 0x100 || block != 1) || dim == 4 && ![0x100, 0x105, 0x109].contains(&word) {
                        continue;
                    }
                    let x = desc(dim, w, h, d, mips, format, word, 0);
                    let c = create(&x);
                    let mut out = XgResourceLayout::default();
                    let (size, align) = unsafe {
                        assert_eq!(((*c).vtable.get_resource_layout)(c, &mut out), S_OK);
                        (((*c).vtable.slot_3)(c), ((*c).vtable.slot_4)(c))
                    };
                    let l = unsafe { &(*c).computed.layout };
                    assert_eq!((size, align), (l.size, l.alignment));
                    let plane = &out.plane[0];
                    assert_eq!(plane.slice_size_bytes * u64::from(l.slices), size, "{x:?}");
                    for (i, m) in l.mips.iter().enumerate() {
                        let got = &plane.mip_layout[i];
                        assert_eq!(u64::from(got.pitch_bytes), u64::from(m.pitch) * bytes, "{x:?} mip {i}");
                        assert_eq!(got.size_bytes % got.slice_2d_size_bytes, 0, "{x:?} mip {i}");
                        // A volume's tail names its whole block at 0; every
                        // other mip starts at its own first element.
                        let volume_tail = l.thick && m.tail.is_some();
                        let start = if volume_tail { 0 } else { l.offset(i as u32, 0, 0, 0).unwrap() };
                        assert_eq!(got.offset_bytes, start, "{x:?} mip {i}");
                        if !volume_tail {
                            assert_eq!(got.slice_2d_size_bytes, u64::from(got.pitch_bytes) * u64::from(m.rows), "{x:?} mip {i}");
                        }
                        assert_eq!((got.unread_18, got.unread_20), (0, [0; 20]));
                    }
                    assert!(plane.mip_layout[l.mips.len()..].iter().all(|m| *m == XgMipLayout::default()));
                    assert!(out.plane[1..].iter().all(|p| *p == XgPlaneLayout::default()));
                    assert_eq!((out.unread_00, plane.unread_00, plane.unread_18, out.unread_1b38), ([0; 3], [0; 2], [0; 8], [0; 2]));
                    unsafe { ((*c).vtable.release)(c) };
                }
            }
        }
    }
}

/// A description with metadata planes, a volume with DCC, a separate-plane
/// format or a mode without an address is a named refusal, never a layout.
#[test]
fn unanswerable_descriptions_are_refused_by_name() {
    let refused = [
        ((3, 1, 1, 1, 1, 61, 0x100, 0x1), XgRefusal::MetadataPlane),
        ((3, 1, 1, 1, 1, 61, 0x118, 0x8030_0002), XgRefusal::MetadataPlane),
        ((3, 1, 1, 1, 1, 61, 0x115, 0), XgRefusal::XorConsole),
        ((3, 1, 1, 1, 1, 61, 0x111, 0x40_0000), XgRefusal::XorConsole),
        ((2, 1, 1, 1, 1, 61, 0x105, 0), XgRefusal::Shape),
        ((2, 1, 1, 1, 1, 61, 0x105, 0x2), XgRefusal::MetadataPlane),
        ((2, 1, 1, 1, 1, 61, 0x11b, 0), XgRefusal::XorConsole),
        ((4, 64, 32, 16, 1, 61, 0x100, 0x40_0000), XgRefusal::DccVolume),
        ((4, 64, 32, 16, 1, 61, 0x10a, 0), XgRefusal::Shape),
        ((4, 64, 32, 16, 1, 2, 0x118, 0), XgRefusal::XorConsole),
        ((3, 1, 1, 1, 1, 20, 0x118, 0x2), XgRefusal::PlaneSplitFormat),
        ((2, 1, 1, 1, 1, 20, 0x105, 0), XgRefusal::PlaneSplitFormat),
        ((4, 64, 32, 16, 1, 20, 0x100, 0x40_0000), XgRefusal::PlaneSplitFormat),
    ];
    for ((dim, w, h, d, mips, format, word, misc), why) in refused {
        let x = desc(dim, w, h, d, mips, format, word, misc);
        assert_eq!(Computed::new(&x).err(), Some(why), "{x:?}");
    }
}

#[test]
fn each_create_refusal_has_its_own_name() {
    let base = desc(3, 256, 256, 1, 9, 28, 0x105, 0);
    let cases = [
        (XgResourceDesc { dimension: 1, ..base }, XgRefusal::Dimension),
        (XgResourceDesc { alignment: 65536, ..base }, XgRefusal::Alignment),
        (XgResourceDesc { format: 1, ..base }, XgRefusal::Format),
        (XgResourceDesc { format: 20, ..base }, XgRefusal::PlaneSplitFormat),
        (XgResourceDesc { format: 45, ..base }, XgRefusal::PlaneSplitFormat),
        (XgResourceDesc { sample_count: 4, ..base }, XgRefusal::Samples),
        (XgResourceDesc { sample_quality: 1, ..base }, XgRefusal::Samples),
        (XgResourceDesc { layout: 2, ..base }, XgRefusal::LayoutWord),
        (XgResourceDesc { layout: 0x103, ..base }, XgRefusal::LayoutWord),
        (XgResourceDesc { misc_flags: 0x10, ..base }, XgRefusal::MiscFlags),
        (XgResourceDesc { misc_flags: 1, mip_levels: 1, ..base }, XgRefusal::MetadataPlane),
        (XgResourceDesc { misc_flags: 2, mip_levels: 1, ..base }, XgRefusal::MetadataPlane),
        (XgResourceDesc { misc_flags: 0x40_0001, ..base }, XgRefusal::MetadataPlane),
        (desc(4, 64, 32, 16, 7, 28, 0x105, 0x40_0000), XgRefusal::DccVolume),
        (XgResourceDesc { layout: 0x11b, ..base }, XgRefusal::XorConsole),
        (XgResourceDesc { layout: 0, misc_flags: 4, ..base }, XgRefusal::XorConsole),
        (XgResourceDesc { width: 0, ..base }, XgRefusal::Shape),
        (XgResourceDesc { width: 1 << 33, ..base }, XgRefusal::Shape),
        (desc(2, 256, 1, 1, 9, 28, 0x105, 0), XgRefusal::Shape),
    ];
    for (x, why) in cases {
        assert_eq!(Computed::new(&x).err(), Some(why), "{x:?}");
    }
    let suggest_cases = [
        (base, 2, XgRefusal::SuggestFlags),
        (XgResourceDesc { layout: 0, misc_flags: 0x10, ..base }, 0, XgRefusal::SuggestFlags),
        (base, 0, XgRefusal::SuggestLayout),
        (XgResourceDesc { layout: 0, sample_count: 0, ..base }, 0, XgRefusal::Samples),
        (XgResourceDesc { layout: 0, dimension: 5, ..base }, 0, XgRefusal::Dimension),
        (XgResourceDesc { layout: 0, format: 1, ..base }, 0, XgRefusal::Format),
        (XgResourceDesc { layout: 0, format: 20, misc_flags: 4, ..base }, 0, XgRefusal::PlaneSplitFormat),
    ];
    for (x, flags, why) in suggest_cases {
        assert_eq!(suggest(&x, flags).err(), Some(why), "{x:?} {flags}");
    }
    let all = [
        XgRefusal::Dimension,
        XgRefusal::Alignment,
        XgRefusal::Format,
        XgRefusal::PlaneSplitFormat,
        XgRefusal::Samples,
        XgRefusal::LayoutWord,
        XgRefusal::MiscFlags,
        XgRefusal::MetadataPlane,
        XgRefusal::DccVolume,
        XgRefusal::XorConsole,
        XgRefusal::Shape,
        XgRefusal::SuggestFlags,
        XgRefusal::SuggestLayout,
    ];
    let mut names: Vec<&str> = all.iter().map(|r| r.refusal().name()).collect();
    names.extend([tiling::TilingRefusal::Volume.name()]);
    names.extend([5, 7, 11, 12, 13].map(unported));
    names.extend([copy_from::NULL_ARGUMENT, copy_from::SHAPE, copy_from::SWIZZLED, copy_from::PITCH]);
    names.extend(["xg-texel-offset-shape", "xg-texel-offset-coordinate", "xg-texel-offset-unaddressable"]);
    let count = names.len();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), count, "refusal names are unique");
    assert!(names.iter().all(|n| n.starts_with("xg-")));
}

/// What slot 10 wrote for one call: `None` for `E_FAIL`.
struct Tiled {
    total: u32,
    packed: XgPackedMipDesc,
    shape: [u32; 3],
    /// `(position, width, height, depth, start)` of every entry written.
    entries: Vec<(u32, u32, u32, u32, u32)>,
}

fn tiling(x: &XgResourceDesc, first: u32, requested: u32) -> Option<Tiled> {
    let c = create(x);
    let untouched = XgSubresourceTiling { width_in_tiles: 0xdead_beef, ..Default::default() };
    let mut total = 0xdead_u32;
    let mut packed = XgPackedMipDesc { standard_mips: 0xaa, ..Default::default() };
    let (mut shape, mut count, mut subs) = ([0xdead_u32; 3], requested, [untouched; 64]);
    let hr = unsafe {
        ((*c).vtable.get_resource_tiling)(c, &mut total, &mut packed, &mut shape, &mut count, first, subs.as_mut_ptr())
    };
    unsafe { ((*c).vtable.release)(c) };
    let entries: Vec<_> = (0u32..)
        .zip(&subs)
        .filter(|(_, t)| **t != untouched)
        .map(|(i, t)| (i, t.width_in_tiles, u32::from(t.height_in_tiles), u32::from(t.depth_in_tiles), t.start_tile_index))
        .collect();
    if hr == E_FAIL {
        // Nothing is written.
        assert_eq!((total, packed.standard_mips, shape[0], count, entries.len()), (0xdead, 0xaa, 0xdead, requested, 0));
        return None;
    }
    assert_eq!(hr, S_OK);
    assert_eq!(count as usize, entries.len(), "{x:?}");
    Some(Tiled { total, packed, shape, entries })
}

/// The packed mips' tile and the standard mips' tiles cover every 64 KB tile
/// of the image once, in every slice, and each standard mip holds its texels.
#[test]
fn a_tiling_covers_every_tile_once() {
    for (w, h, mips) in [(1, 1, 1), (64, 64, 7), (512, 512, 10), (1024, 300, 11), (2048, 2048, 1)] {
        for (format, shape) in [(61, [256, 256, 1]), (28, [128, 128, 1]), (2, [64, 64, 1]), (71, [512, 256, 1]), (98, [256, 256, 1])] {
            for slices in [1u16, 3] {
                for word in [0x109, 0x10a] {
                    let x = desc(3, w, h, slices, mips, format, word, 0);
                    let t = tiling(&x, 0, 64).expect("a 64 KB layout");
                    assert_eq!(t.shape, shape, "{x:?}");
                    assert_eq!(u32::from(t.packed.standard_mips) + u32::from(t.packed.packed_mips), u32::from(mips));
                    assert_eq!((t.packed.tiles_for_packed_mips, t.packed.start_tile_index), (u32::from(t.packed.packed_mips != 0), 0));
                    let per_slice = t.total / u32::from(slices);
                    let mut taken = vec![0u32; t.total as usize];
                    for s in 0..u32::from(slices) {
                        if t.packed.packed_mips != 0 {
                            taken[(s * per_slice) as usize] += 1;
                        }
                    }
                    for &(at, tw, th, td, start) in &t.entries {
                        let (slice, mip) = (at / u32::from(mips), at % u32::from(mips));
                        assert_eq!(start / per_slice, slice, "{x:?}");
                        assert_eq!((tw, th, td), (((w as u32) >> mip).max(1).div_ceil(shape[0]), (h >> mip).max(1).div_ceil(shape[1]), 1), "{x:?} {at}");
                        (start..start + tw * th).for_each(|i| taken[i as usize] += 1);
                    }
                    assert!(taken.iter().all(|&n| n == 1), "{x:?} {taken:?}");
                }
            }
        }
    }
}

/// A call from subresource `first` writes the same entries as the whole call,
/// at `subresource - first`; packed mips leave theirs untouched.
#[test]
fn a_partial_tiling_is_a_window_of_the_whole() {
    let x = desc(3, 512, 512, 3, 10, 28, 0x109, 0);
    let whole = tiling(&x, 0, 64).unwrap();
    for (first, requested) in [(0, 16), (1, 2), (9, 12), (25, 64), (30, 4), (0, 0)] {
        let part = tiling(&x, first, requested).unwrap();
        let want: Vec<_> = whole
            .entries
            .iter()
            .filter(|e| (first..first + requested).contains(&e.0))
            .map(|e| (e.0 - first, e.1, e.2, e.3, e.4))
            .collect();
        assert_eq!((part.total, part.entries), (whole.total, want), "{first}+{requested}");
    }
}

/// A layout that is not 64 KB tiled answers `E_FAIL` and writes nothing.
#[test]
fn only_64kb_layouts_have_a_tiling() {
    for word in [0x100, 0x101, 0x105, 0x106] {
        assert!(tiling(&desc(3, 64, 64, 1, 7, 61, word, 0), 0, 16).is_none(), "{word:#x}");
    }
}

#[test]
fn tiling_of_volumes_is_refused() {
    let volume = Computed::new(&desc(4, 64, 32, 16, 7, 28, 0x109, 0)).unwrap();
    assert_eq!(volume.tiling(0, 16), Err(tiling::TilingRefusal::Volume));
}

/// A refusal after create carries the description (diagnosable from the line).
#[test]
fn refusal_lines_carry_the_description() {
    let x = desc(3, 256, 256, 3, 9, 28, 0x10a, 0);
    let line = enginehook_contract::refusal::line(
        SEAM,
        Refusal::new("xg-test"),
        &desc_fields(&x),
        std::panic::Location::caller(),
    );
    for key in ["dimension=3", "width=256", "depth_or_array=3", "mips=9", "format=28", "layout=0x10a"] {
        assert!(line.contains(key), "{line}");
    }
}

#[test]
fn slot_8_copy_into_subresource_is_a_named_refusal() {
    assert_eq!(COPY_INTO_SUBRESOURCE_UNPORTED, "xg-copy-into-subresource-unported");
    assert_eq!(VTABLE.copy_into_subresource as *const () as usize, copy_into_subresource as *const () as usize);
}

/// Slot 6 answers the layout's own element offset (`Layout::offset`), in the shape the title's CPU texel fetch
/// calls it: plane 0, sample 0, no bit offset. A linear computer answers `y * pitch + x` elements (pitch in
/// elements: blocks for BC).
#[test]
fn slot_6_texel_offset_is_the_layout_offset() {
    // The descriptor computers of an engine function: R16 1024x2112, BC7
    // 1024x1024, RGBA8 256x128, R32F 256x256; linear, `SW_4KB_S`, `SW_64KB_S`.
    for (format, w, h) in [(56, 1024, 2112), (98, 1024, 1024), (28, 256, 128), (41, 256, 256)] {
        for word in [0x100, 0x105, 0x109] {
            let x = desc(3, w, h, 1, 1, format, word, 0);
            let c = create(&x);
            let layout = unsafe { &(*c).computed.layout };
            let (cols, rows) = (layout.mips[0].width, layout.mips[0].height);
            for (tx, ty) in [(0, 0), (1, 0), (0, 1), (cols - 1, rows - 1), (cols / 3, rows / 2)] {
                let got = unsafe {
                    ((*c).vtable.get_texel_element_offset_bytes)(c, 0, 0, u64::from(tx), ty, 0, 0, std::ptr::null_mut())
                };
                assert_eq!(got, layout.offset(0, tx, ty, 0).unwrap(), "{x:?} {tx},{ty}");
                if word == 0x100 {
                    let pitch = u64::from(unsafe { (*c).computed.xg.plane[0].mip_layout[0].pitch_bytes });
                    let bytes = u64::from(layout.desc.element_bytes);
                    assert_eq!(got, u64::from(ty) * pitch + u64::from(tx) * bytes, "{x:?}");
                }
            }
            unsafe { ((*c).vtable.release)(c) };
        }
    }
}

/// `XGSuggestSwizzleMode` answers `0x100 | mode` by the contract's rule; the
/// console bits the engine's builders set do not change it, and a 1D render
/// target with DCC is not linear.
#[test]
fn suggestions_follow_the_contract_rule() {
    use enginehook_contract::texture::Swizzle;
    let cases = [
        (3, 28, 0, Swizzle::SW_4KB_S),
        (4, 28, 0, Swizzle::SW_4KB_S),
        (2, 28, 0, Swizzle::LINEAR),
        (3, 28, 1, Swizzle::SW_64KB_R_X),
        (3, 41, 2, Swizzle::SW_64KB_Z_X),
        (3, 28, 4, Swizzle::SW_4KB_S_X),
        (3, 2, 4, Swizzle::SW_64KB_R_X),
        (2, 28, 0x40_0001, Swizzle::SW_64KB_R_X),
    ];
    for (dim, format, misc, mode) in cases {
        for bits in [0, 0x30_0000, 0x100_0000, 0x400_0000, 0x8000_0000] {
            let x = desc(dim, 128, if dim == 2 { 1 } else { 128 }, 1, 1, format, 0, misc | bits);
            let mut out = 0xdead_u32;
            assert_eq!(unsafe { xg_suggest_swizzle_mode(&x, 0, &mut out) }, S_OK);
            assert_eq!(out, 0x100 | mode.0, "{x:?}");
        }
    }
}

#[test]
fn the_computer_is_reference_counted() {
    let c = create(&desc(3, 64, 64, 1, 7, 28, 0x105, 0));
    unsafe {
        assert_eq!(((*c).vtable.add_ref)(c), 2);
        assert_eq!(((*c).vtable.release)(c), 1);
        assert_eq!(((*c).vtable.release)(c), 0);
    }
}

#[test]
fn only_the_two_imports_of_xg_xs_resolve() {
    assert!(serves("XG_XS.DLL") && serves("xg_xs.dll"));
    assert!(!serves("xg.dll") && !serves("d3d12_xs.dll"));
    assert_eq!(export("xg_xs.dll", "XGCreateTextureComputer"), Some(xg_create_texture_computer as *const () as usize));
    assert_eq!(export("Xg_Xs.dll", "XGSuggestSwizzleMode"), Some(xg_suggest_swizzle_mode as *const () as usize));
    assert_eq!(export("xg_xs.dll", "XGCreateTexture2DComputer"), None);
    assert_eq!(export("kernel32.dll", "XGSuggestSwizzleMode"), None);
}
