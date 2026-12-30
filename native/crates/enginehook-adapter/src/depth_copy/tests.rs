//! The light-map copy rows (decode, shape, refusals) and the reads behind the
//! two views.

use enginehook_seam::sitetable::SiteTable;

use super::install::{Form, Row, decode, shape};
use super::*;

const ROWS: &str = include_str!("../../sites/depth-copy.toml");

#[test]
fn the_rows_decode_and_other_rows_are_refused() {
    let table = SiteTable::parse(ROWS).expect("the rows parse");
    assert!(table.verify_sites().is_empty());
    let all: Vec<Row<'_>> = table.sites.iter().map(|s| decode(s).unwrap()).collect();
    assert_eq!(shape(&all), Ok(()));
    let got: Vec<_> = all.iter().map(|r| (r.form, r.rva, r.target_rva)).collect();
    assert_eq!(got, [(Form::Direct, 0x106_5252, 0x328_1920), (Form::Deferred, 0x328_1907, 0x200_D510)]);
    assert!(shape(&all[..1]).is_err());
    assert!(shape(&[all[0], all[0]]).is_err());
    for at in 0..2 {
        let mut changed = table.clone();
        changed.sites[at].bytes[4] ^= 1;
        assert!(decode(&changed.sites[at]).is_err(), "row {at} changed");
    }
}

#[test]
fn a_call_names_its_two_native_textures_and_slices() {
    // The native texture at 0x20, the width and height at 0x38.
    let texture = |native: usize| [0usize, 0, 0, 0, native, 0, 0, 384 | 384 << 16];
    let (source, target, empty) = (texture(0x1000), texture(0x2000), texture(0));
    let view = |record: &[usize; 8]| [0usize, record.as_ptr() as usize];
    let same = || -> *mut c_void { panic!("maps of one size need no buffer") };
    let (from, to, unbuilt) = (view(&source), view(&target), view(&empty));
    let at = |view: &[usize; 2]| view.as_ptr() as usize;
    // SAFETY: live synthetic views and records, here and below.
    let copy = unsafe { named([at(&from), at(&to)], [384, 384, 6], 1, 0b10_0110, same) }.unwrap();
    assert_eq!((copy.source as usize, copy.target as usize), (0x1000, 0x2000));
    assert_eq!((copy.width, copy.height, copy.slices, copy.mask), (384, 384, 6, Some(0b10_0110)));
    assert!(copy.through.is_null());
    let whole = unsafe { named([at(&from), at(&to)], [384, 384, 6], 0, 0x3F, same) }.unwrap();
    assert_eq!(whole.mask, None);
    // A source smaller than the target: the copy names the buffer.
    let small = unsafe { named([at(&from), at(&to)], [192, 192, 1], 0, 0, || 0x3000 as *mut c_void) }.unwrap();
    assert_eq!((small.width, small.height, small.through as usize), (192, 192, 0x3000));
    assert!(unsafe { named([at(&from), at(&unbuilt)], [384, 384, 6], 0, 0, same) }.is_none());
    assert!(unsafe { named([0, at(&to)], [384, 384, 6], 0, 0, same) }.is_none());
    assert!(unsafe { named([at(&from), at(&view(&[0; 8]))], [1, 1, 1], 0, 0, same) }.is_none());
}
