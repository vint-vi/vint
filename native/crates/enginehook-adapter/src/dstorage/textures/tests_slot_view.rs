//! The slot view's desc: the engine's arms with the most detailed mip re-based
//! to the texture's top.

use super::*;

fn shape(kind: u8, array: u16, format: u8, mips: u8) -> SlotShape {
    SlotShape { array, kind, format, mips, flags_d: 0 }
}

#[test]
fn a_2d_view_rebases_only_the_most_detailed_mip() {
    let s = shape(1, 1, 71, 11);
    let d = srv_desc(&s, 4, 3).unwrap();
    assert_eq!((d.ViewDimension.0, d.Format.0, d.Shader4ComponentMapping), (4, 71, 0x1688));
    // SAFETY: the 2D arm wrote this union member.
    let t = unsafe { d.Anonymous.Texture2D };
    assert_eq!((t.MostDetailedMip, t.MipLevels, t.PlaneSlice), (1, 7, 0), "mip 4 of a chain from 3; levels to the chain's end");
    // The whole chain (top 0) is the engine's own desc.
    // SAFETY: the view is a 2D one, so this union field is the one that was written.
    let t = unsafe { srv_desc(&s, 4, 0).unwrap().Anonymous.Texture2D };
    assert_eq!((t.MostDetailedMip, t.MipLevels), (4, 7));
    // SAFETY: as above, a 2D view.
    let plane = unsafe { srv_desc(&shape(1, 1, 22, 5), 0, 0).unwrap().Anonymous.Texture2D };
    assert_eq!(plane.PlaneSlice, 1, "format 22 reads plane 1");
}

#[test]
fn the_engine_arms_pick_array_cube_and_volume() {
    let a = srv_desc(&shape(1, 4, 71, 8), 2, 2).unwrap();
    assert_eq!(a.ViewDimension.0, 5);
    // SAFETY: the array arm.
    let t = unsafe { a.Anonymous.Texture2DArray };
    assert_eq!((t.MostDetailedMip, t.MipLevels, t.FirstArraySlice, t.ArraySize), (0, 6, 0, 4));
    let c = srv_desc(&shape(2, 6, 71, 8), 5, 1).unwrap();
    assert_eq!(c.ViewDimension.0, 9);
    // SAFETY: the cube arm.
    let t = unsafe { c.Anonymous.TextureCube };
    assert_eq!((t.MostDetailedMip, t.MipLevels), (4, 3));
    // A cube array of seven faces or more is the 2D array arm.
    assert_eq!(srv_desc(&shape(2, 12, 71, 8), 0, 0).unwrap().ViewDimension.0, 5);
    let v = srv_desc(&shape(3, 16, 28, 5), 1, 0).unwrap();
    assert_eq!(v.ViewDimension.0, 8);
    // Kind 3 with one slice is the engine's 2D arm; flag bit 7 forces the array arm with one slice.
    assert_eq!(srv_desc(&shape(3, 1, 28, 5), 0, 0).unwrap().ViewDimension.0, 4);
    let forced = SlotShape { flags_d: 0x80, ..shape(3, 16, 28, 5) };
    // SAFETY: the view is a 2D array, so this union field is the one that was written.
    let t = unsafe { srv_desc(&forced, 0, 0).unwrap().Anonymous.Texture2DArray };
    assert_eq!(t.ArraySize, 1);
}

#[test]
fn the_last_mip_argument_and_a_mip_above_the_top_are_named() {
    let s = shape(1, 1, 71, 9);
    assert_eq!(s.mip(15), 8);
    assert_eq!(s.mip(3), 3);
    assert_eq!(srv_desc(&s, 2, 3).err(), Some(VIEW_BASE), "mip 2 is not in a chain from 3");
    assert_eq!(srv_desc(&s, 9, 0).err(), Some(VIEW_BASE), "past the last mip");
}
