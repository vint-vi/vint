//! Slot 9 `CopyFromSubresource`: the rows of subresource 0 of a linear
//! layout, checked against the contract's `Layout::tile` and `Layout::detile`.

use super::layout::*;
use super::*;

fn desc(w: u64, h: u32, mips: u16, format: u32, layout: u32) -> XgResourceDesc {
    XgResourceDesc {
        dimension: 3,
        width: w,
        height: h,
        depth_or_array_size: 1,
        mip_levels: mips,
        format,
        sample_count: 1,
        layout,
        ..XgResourceDesc::default()
    }
}

fn create(d: &XgResourceDesc) -> *mut Computer {
    let mut out: *mut c_void = std::ptr::null_mut();
    assert_eq!(unsafe { xg_create_texture_computer(d, &mut out) }, S_OK);
    out.cast()
}

/// Calls slot 9 as the wrapper the engine does: plane 0, sample 0.
fn copy_from(c: *mut Computer, sub: u32, source: &[u8], linear: &mut [u8], rp: u32, sp: u32) -> i32 {
    unsafe { ((*c).vtable.copy_from_subresource)(c, linear.as_mut_ptr(), 0, sub, 0, source.as_ptr(), rp, sp) }
}

/// The rows `Layout::tile` placed come back as the source rows.
#[test]
fn copy_from_inverts_the_tile_walk() {
    for (w, h, d, mips, format) in [(64, 64, 1, 1, 28), (300, 200, 2, 1, 61), (300, 200, 1, 9, 2), (512, 256, 1, 10, 98), (127, 65, 1, 7, 71)] {
        let x = XgResourceDesc { depth_or_array_size: d, ..desc(w, h, mips, format, 0x100) };
        let c = create(&x);
        let l = unsafe { &(*c).computed.layout };
        let m = l.mips[0];
        let bytes = (m.width * l.desc.element_bytes) as usize;
        let rp = bytes.next_multiple_of(256) as u32;
        let sp = rp * m.height;
        let src: Vec<u8> = (0..sp as usize).map(|i| ((i * 131 + 7 * (i >> 8)) & 0xff) as u8).collect();
        let mut tiled = vec![0u8; l.size as usize];
        l.tile(&mut tiled, 0, 0, &src, rp as usize, sp as usize).unwrap();
        let mut out = vec![0u8; sp as usize];
        assert_eq!(copy_from(c, 0, &tiled, &mut out, rp, sp), S_OK);
        for y in 0..m.height as usize {
            let at = y * rp as usize;
            assert_eq!(out[at..at + bytes], src[at..at + bytes], "{x:?} row {y}");
        }
        unsafe { ((*c).vtable.release)(c) };
    }
}

/// The live shape (BC7 512x512, `SWIZZLE_MODE_LINEAR`). With its 10 mips the
/// library places mip 0 after the smaller mips (0x16100 bytes in), so the
/// native item builds its computer with one mip (`cpu_source::MIPS`): mip 0
/// at offset 0 with the pitch of the readback copy. Either way slot 9 reads
/// at the layout's own offset and answers what `Layout::detile` writes, at
/// both pitches the wrapper passes.
#[test]
fn the_readback_item_shape_matches_the_detile() {
    let ten = Computed::new(&desc(512, 512, 10, 98, 0x100)).unwrap();
    assert_eq!(ten.layout.mips[0].offset, 0x16100);
    for mips in [1u16, 10] {
        let c = create(&desc(512, 512, mips, 98, 0x100));
        let l = unsafe { &(*c).computed.layout };
        let offset = l.mips[0].offset as usize;
        assert_eq!(offset, if mips == 1 { 0 } else { 0x16100 });
        let rows = copy_from::rows(l, 0, 0, 0, 2048, 0).unwrap();
        assert_eq!(rows, copy_from::Rows { offset, stride: 2048, bytes: 2048, rows: 128, slices: 1, slice_stride: l.slice_size as usize });
        let tiled: Vec<u8> = (0..l.size as usize).map(|i| (i * 7 + (i >> 9)) as u8).collect();
        for rp in [2048u32, 4096] {
            let sp = rp * 128;
            let mut want = vec![0u8; sp as usize];
            l.detile(&tiled, 0, 0, &mut want, rp as usize, sp as usize).unwrap();
            let mut got = vec![0u8; sp as usize];
            assert_eq!(copy_from(c, 0, &tiled[..rows.source_end()], &mut got, rp, sp), S_OK);
            assert_eq!(got, want, "mips {mips} row pitch {rp}");
        }
        unsafe { ((*c).vtable.release)(c) };
    }
}

/// A one-mip linear volume and a 1D row answer what `Layout::detile` writes.
#[test]
fn a_linear_volume_and_a_row_are_copied_whole() {
    let volume = XgResourceDesc { dimension: 4, depth_or_array_size: 3, ..desc(20, 5, 1, 28, 0x100) };
    let row = XgResourceDesc { dimension: 2, ..desc(300, 1, 1, 28, 0x100) };
    for (x, slices, rp, sp) in [(volume, 3usize, 96u32, 96 * 7u32), (row, 1, 1200, 1200)] {
        let c = create(&x);
        let l = unsafe { &(*c).computed.layout };
        let tiled: Vec<u8> = (0..l.size as usize).map(|i| (i * 7 + (i >> 9)) as u8).collect();
        let mut got = vec![0u8; sp as usize * slices];
        assert_eq!(copy_from(c, 0, &tiled, &mut got, rp, sp), S_OK);
        let m = l.mips[0];
        for z in 0..slices {
            for y in 0..m.height {
                for t in 0..m.width {
                    let from = l.offset(0, t, y, z as u32).unwrap() as usize;
                    let to = z * sp as usize + (y * rp + t * 4) as usize;
                    assert_eq!(got[to..to + 4], tiled[from..from + 4], "{x:?} {t},{y},{z}");
                }
            }
        }
        unsafe { ((*c).vtable.release)(c) };
    }
}

/// Every shape slot 9 does not answer is its own named refusal.
#[test]
fn copy_from_refuses_unported_shapes_by_name() {
    let linear = Computed::new(&desc(512, 512, 10, 98, 0x100)).unwrap();
    let l = &linear.layout;
    assert_eq!(copy_from::rows(l, 1, 0, 0, 2048, 0), Err(copy_from::SHAPE));
    assert_eq!(copy_from::rows(l, 0, 1, 0, 2048, 0), Err(copy_from::SHAPE));
    assert_eq!(copy_from::rows(l, 0, 0, 1, 2048, 0), Err(copy_from::SHAPE));
    assert_eq!(copy_from::rows(l, 0, 0, 0, 2047, 0), Err(copy_from::PITCH));
    let swizzled = Computed::new(&desc(512, 512, 10, 98, 0x105)).unwrap();
    assert_eq!(copy_from::rows(&swizzled.layout, 0, 0, 0, 2048, 0), Err(copy_from::SWIZZLED));
    let volume = Computed::new(&XgResourceDesc { dimension: 4, depth_or_array_size: 4, ..desc(64, 64, 1, 28, 0x100) }).unwrap();
    assert_eq!(copy_from::rows(&volume.layout, 0, 0, 0, 256, 256 * 64 - 1), Err(copy_from::PITCH));
    assert_eq!(VTABLE.copy_from_subresource as *const () as usize, super::copy_from_subresource as *const () as usize);
}

/// The query records' computer (one mip, selector 0 = linear): slot 9 reads source
/// rows at the layout's pitch. The record's readback child must hold its rows at
/// that stride, so this pins the fact the reader row checks against the D3D12
/// footprint (256-byte aligned row pitch).
#[test]
fn the_query_record_computer_pitch() {
    let c = create(&desc(64, 64, 1, 50, 0x100));
    let l = unsafe { &(*c).computed.layout };
    let rows = copy_from::rows(l, 0, 0, 0, 128, 0).unwrap();
    println!("query-record rows {rows:?} size {}", l.size);
    assert_eq!(rows, copy_from::Rows { offset: 0, stride: 256, bytes: 128, rows: 64, slices: 1, slice_stride: 256 * 64 });
    unsafe { ((*c).vtable.release)(c) };
}
