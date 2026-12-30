//! A streamed upgrade's ranges through one [`ChainSource`]: one layout for
//! every range, each range detiled once into staging, the texture reading
//! back as its linear source; the prewarm's converted image; and the named
//! refusals.

use enginehook_contract::plan::{Decode, Dimension};
use enginehook_contract::texture::Swizzle;

use super::super::tests_detile::{allocator_on, assert_reads_back, content, plan};
use super::*;
use crate::resource::tests::{ring_test_device, wait_fence};
use crate::texture::create_texture;

#[test]
fn per_slice_ranges_detile_once_and_read_back() {
    let device = ring_test_device();
    let up = crate::resource::tests::bound_uploader(&device);
    let allocator = allocator_on(&device);
    // BC1 cube, full chain: six per-face ranges, as a streamed cube upgrade.
    let p = plan(Dimension::Texture2D, (64, 64, 6, 7), 71, Swizzle::SW_4KB_S);
    let host = create_texture(&allocator, &p).unwrap();
    let (linear, tiled) = content(&p);
    let source = ChainSource::new(&p, &tiled, 0).unwrap();
    let mips = u32::from(p.shape.mips);
    let mut last = 0;
    for slice in 0..6 {
        last = source.upload(&up, &host, slice * mips, mips).unwrap();
    }
    assert!(host.has_content());
    wait_fence(&up, last);
    assert_reads_back(&up, &host, &linear);
}

#[test]
fn a_reused_image_buffer_is_rewritten_whole() {
    let device = ring_test_device();
    let p = plan(Dimension::Texture2D, (128, 64, 1, 7), 28, Swizzle::SW_4KB_S);
    let (_, tiled) = content(&p);
    let source = ChainSource::new(&p, &tiled, 0).unwrap();
    // A larger, dirty buffer from an earlier fill.
    let mut image = vec![0xAB; 1 << 20];
    source.convert(&device, 2, 5, &mut image).unwrap();
    assert_eq!(image, converted_image(&device, &p, &tiled, 0, 2, 5).unwrap());
}

#[test]
fn chain_source_refusals_are_named() {
    let device = ring_test_device();
    let p = plan(Dimension::Texture2D, (64, 64, 3, 7), 28, Swizzle::SW_4KB_S);
    let (_, tiled) = content(&p);
    let mut linear_plan = p;
    linear_plan.decode = Decode::None;
    assert_eq!(ChainSource::new(&linear_plan, &tiled, 0).err(), Some(TextureRefusal::DetileShape.refusal()));
    assert_eq!(ChainSource::new(&p, &tiled[1..], 0).err(), Some(TextureRefusal::SourceSize.refusal()));
    let source = ChainSource::new(&p, &tiled, 0).unwrap();
    let mut image = Vec::new();
    // A range across two slices is not a streamed range.
    assert_eq!(source.convert(&device, 5, 4, &mut image), Err(TextureRefusal::DetileShape.refusal()));
    assert_eq!(source.convert(&device, 20, 2, &mut image), Err(TextureRefusal::Subresources.refusal()));
    assert_eq!(source.convert(&device, 0, 0, &mut image), Err(TextureRefusal::Subresources.refusal()));
}

#[test]
fn convert_admits_only_what_an_upload_admits() {
    let device = ring_test_device();
    let p = plan(Dimension::Texture2D, (64, 64, 1, 7), 28, Swizzle::SW_4KB_S);
    let (_, tiled) = content(&p);
    let mut image = Vec::new();
    let mut upload = p;
    upload.purpose = enginehook_contract::plan::Purpose::Upload { persistent_map: false };
    assert_eq!(ChainSource::new(&upload, &tiled, 0).unwrap().convert(&device, 0, 7, &mut image), Err(PURPOSE));
    let mut depth = p;
    depth.flags.depth_stencil = true;
    assert_eq!(ChainSource::new(&depth, &tiled, 0).unwrap().convert(&device, 0, 7, &mut image), Err(TextureRefusal::GpuWritten.refusal()));
}
