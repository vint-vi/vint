//! `CopyTextureRegionX`/`CopyResourceX` decode: the three title arms of an
//! engine function and every refusal name. The refusals stop at the FFI edge,
//! so they are asserted on the pure decode.

use super::copy_texture::*;
use super::*;
use std::ffi::c_void;

/// A console location as the title builds it on its stack (`0x30` bytes).
#[repr(C)]
struct Location {
    head: ConsoleLocationHead,
    arm: ConsoleFootprint,
}

fn subresource(resource: usize, index: u32) -> Location {
    Location {
        head: ConsoleLocationHead { resource: resource as *mut c_void, kind: 0, pad: 0 },
        arm: ConsoleFootprint { offset: u64::from(index), ..Default::default() },
    }
}

/// The upload arm: R8G8B8A8_UNORM (28), 100x64, pitch 512.
fn footprint(resource: usize) -> Location {
    Location {
        head: ConsoleLocationHead { resource: resource as *mut c_void, kind: 1, pad: 0 },
        arm: ConsoleFootprint { offset: 0x2_0000, format: 28, width: 100, height: 64, depth: 1, row_pitch: 512 },
    }
}

fn head(l: &Location) -> *const ConsoleLocationHead {
    &l.head
}

fn decode(dst: &Location, src: &Location, b: Option<&[u32; 6]>, flags: u32) -> std::result::Result<TextureCopy, &'static str> {
    let b = b.map_or(std::ptr::null(), |b| b as *const _);
    // SAFETY: both locations and the box are live test values.
    unsafe { decode_copy(head(dst), [1, 2, 3], head(src), b, flags) }
}

#[test]
fn the_upload_arm_decodes_the_footprint_into_the_texture_subresource() {
    let (dst, src) = (subresource(0x1000, 5), footprint(0x2000));
    let copy = decode(&dst, &src, None, 0).unwrap();
    assert_eq!(copy.dst, CopyEnd::Subresource { resource: 0x1000, index: 5 });
    assert_eq!(copy.src, CopyEnd::Footprint { resource: 0x2000, footprint: src.arm });
    assert_eq!(copy.at, [1, 2, 3]);
    assert_eq!(copy.src_box, None);
}

#[test]
fn the_texture_arm_keeps_the_source_box() {
    let b = [0, 0, 0, 64, 32, 1];
    let copy = decode(&subresource(0x1000, 0), &subresource(0x3000, 2), Some(&b), 0).unwrap();
    assert_eq!(copy.src, CopyEnd::Subresource { resource: 0x3000, index: 2 });
    assert_eq!(copy.src_box, Some(b));
}

#[test]
fn every_untakeable_copy_has_its_own_name() {
    let (dst, src) = (subresource(0x1000, 0), footprint(0x2000));
    assert_eq!(decode(&dst, &src, None, 1), Err("copy-texture-x-flags"));
    assert_eq!(decode(&subresource(0, 0), &src, None, 0), Err("copy-texture-x-resource-null"));
    let mut bad = subresource(0x1000, 0);
    bad.head.kind = 2;
    assert_eq!(decode(&bad, &src, None, 0), Err("copy-texture-x-location-type"));
    assert_eq!(decode(&footprint(0x1000), &src, None, 0), Err("copy-texture-x-footprint-pair"));
    // SAFETY: a null location is named before any read.
    let null = unsafe { decode_copy(std::ptr::null(), [0; 3], head(&src), std::ptr::null(), 0) };
    assert_eq!(null, Err("copy-texture-x-location-null"));
    let mut f = footprint(0x2000);
    f.arm.offset = 0x100;
    assert_eq!(decode(&dst, &f, None, 0), Err("copy-texture-x-footprint-offset"));
    let mut f = footprint(0x2000);
    f.arm.row_pitch = 400;
    assert_eq!(decode(&dst, &f, None, 0), Err("copy-texture-x-footprint-pitch"));
    let mut f = footprint(0x2000);
    f.arm.format = 1;
    assert_eq!(decode(&dst, &f, None, 0), Err("copy-texture-x-footprint-format"));
    let mut f = footprint(0x2000);
    f.arm.format = 118;
    assert_eq!(decode(&dst, &f, None, 0), Err("copy-texture-x-footprint-depth-stencil"));
}

#[test]
fn copy_resource_x_takes_only_the_title_flags() {
    assert_eq!(resource_x_shape(0x1000, 0x2000, 0), Ok(ResourceX::Copy));
    assert_eq!(resource_x_shape(0x1000, 0x2000, 4), Err("copy-resource-x-flags"));
    // One resource onto itself with 0x10: nothing to record.
    assert_eq!(resource_x_shape(0x1000, 0x1000, 0x10), Ok(ResourceX::InPlace));
    // 0x10 between two resources, or another flag in place, stays refused.
    assert_eq!(resource_x_shape(0x1000, 0x2000, 0x10), Err("copy-resource-x-flags"));
    assert_eq!(resource_x_shape(0x1000, 0x1000, 0x11), Err("copy-resource-x-flags"));
    assert_eq!(resource_x_shape(0, 0x2000, 0), Err("copy-resource-x-null"));
}

/// A placed-footprint end naming a texture is refused at the call
/// (D3D12 would fail only the list's `Close`, error #861); buffers pass.
#[test]
fn a_footprint_on_a_texture_is_refused_by_name() {
    let (tex, buf) = (0x1000usize, 0x2000usize);
    let is_texture = |r: usize| r == tex;
    let upload = decode(&subresource(tex, 0), &footprint(buf), None, 0).unwrap();
    assert_eq!(footprints_on_buffers(&upload, is_texture), Ok(()));
    let wrong = decode(&subresource(tex, 0), &footprint(tex), None, 0).unwrap();
    assert_eq!(footprints_on_buffers(&wrong, is_texture), Err("copy-texture-x-footprint-on-texture"));
    let readback = decode(&footprint(tex), &subresource(tex, 0), None, 0).unwrap();
    assert_eq!(footprints_on_buffers(&readback, is_texture), Err("copy-texture-x-footprint-on-texture"));
    let pair = decode(&subresource(tex, 0), &subresource(tex, 1), None, 0).unwrap();
    assert_eq!(footprints_on_buffers(&pair, is_texture), Ok(()));
}
