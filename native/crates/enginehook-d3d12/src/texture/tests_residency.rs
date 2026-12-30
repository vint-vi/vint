//! Textures that hold only the chain from a top mip (`residency`): the plan,
//! the retained-mip copy pairs, and on a real device the copy plus a stream
//! upload into the truncated texture reading back as the whole chain's mips.

use enginehook_contract::plan::{Dimension, InitialLayout};
use enginehook_contract::proof::Proof;
use enginehook_contract::texture::{Linear, Swizzle};
use enginehook_core::resources::Content;

use super::residency::{CHAIN_SHAPE, COPY_SHAPE, Side, chain_plan, copy_mips, copy_pairs};
use super::stored::ChainSource;
use super::tests_detile::{allocator_on, assert_reads_back, content, plan};
use super::*;
use crate::resource::tests::{bound_uploader, ring_test_device, wait_fence};

#[test]
fn the_chain_plan_shifts_the_extent_and_drops_the_top_mips() {
    let p = plan(Dimension::Texture2D, (300, 200, 6, 9), 71, Swizzle::SW_4KB_S);
    assert_eq!(chain_plan(&p, 0).unwrap(), p);
    let c = chain_plan(&p, 2).unwrap();
    assert_eq!((c.shape.width, c.shape.height, c.shape.depth_or_array, c.shape.mips), (75, 50, 6, 7), "an array keeps its slices");
    let v = plan(Dimension::Texture3D, (64, 32, 16, 7), 28, Swizzle::SW_4KB_S);
    let c = chain_plan(&v, 5).unwrap();
    assert_eq!((c.shape.width, c.shape.height, c.shape.depth_or_array, c.shape.mips), (2, 1, 1, 2), "a volume shifts its depth, floor 1");
    assert_eq!(chain_plan(&p, 9), Err(CHAIN_SHAPE), "no mip left");
    let line = plan(Dimension::Texture1D, (64, 1, 1, 7), 28, Swizzle::SW_4KB_S);
    assert_eq!(chain_plan(&line, 1), Err(CHAIN_SHAPE));
}

#[test]
fn the_copy_pairs_name_the_same_mip_in_both_chains() {
    // From the whole chain (top 0, 7 mips, 2 slices) into the chain from 2.
    let pairs = copy_pairs((0, 7, 2), (2, 5, 2), 3, 4).unwrap();
    assert_eq!(pairs, vec![(3, 1), (4, 2), (5, 3), (6, 4), (10, 6), (11, 7), (12, 8), (13, 9)]);
    // A downgrade: from the chain from 1 into the chain from 3, mips 3..7.
    assert_eq!(copy_pairs((1, 6, 1), (3, 4, 1), 3, 4).unwrap(), vec![(2, 0), (3, 1), (4, 2), (5, 3)]);
    for (from, to, first, count) in [
        ((2, 5, 1), (0, 7, 1), 1, 2), // the source lacks mip 1
        ((0, 7, 1), (3, 4, 1), 2, 1), // the destination lacks mip 2
        ((0, 7, 1), (2, 5, 2), 3, 4), // slice counts differ
        ((0, 7, 1), (2, 4, 1), 3, 3), // chains end at different mips
        ((0, 7, 1), (2, 5, 1), 3, 0), // nothing to copy
        ((0, 7, 1), (2, 5, 1), 5, 3), // past the last mip
    ] {
        assert_eq!(copy_pairs(from, to, first, count), Err(COPY_SHAPE), "{from:?} -> {to:?} {first}+{count}");
    }
}

/// Whole-chain mips `first..` of `linear` (absolute offsets kept).
fn tail(linear: &Linear, first: usize) -> Linear {
    Linear { bytes: linear.bytes.clone(), subresources: linear.subresources[first..].to_vec() }
}

#[test]
fn retained_mips_and_a_stream_upload_land_in_the_truncated_texture() {
    let device = ring_test_device();
    let up = bound_uploader(&device);
    let allocator = allocator_on(&device);
    let mut p = plan(Dimension::Texture2D, (64, 64, 1, 7), 28, Swizzle::SW_4KB_S);
    p.layout = InitialLayout::Common;
    let (linear, tiled) = content(&p);
    // The old texture: the whole chain, resident.
    let old = create_texture(&allocator, &p).unwrap();
    let whole = upload_texture(&up, &old, &p, &tiled, 0, 7).unwrap();
    wait_fence(&up, whole);
    // The new state holds mips 2..: mips 3.. are retained, mip 2 streams in.
    let top = 2;
    let new = create_texture(&allocator, &chain_plan(&p, top).unwrap()).unwrap();
    let copied = copy_mips(&up, Side { host: &old, top: 0 }, Side { host: &new, top }, 3, 4).unwrap();
    assert!(new.has_content(), "the copy gave it content");
    let source = ChainSource::new(&p, &tiled, 0).unwrap();
    let streamed = source.upload_at(&up, &new, top, 2, 1).unwrap();
    assert!(streamed >= copied);
    wait_fence(&up, streamed);
    assert_eq!(new.layout(), D3D12_BARRIER_LAYOUT_COMMON);
    assert_reads_back(&up, &new, &tail(&linear, top as usize));
    // A range above the destination's top is refused by name.
    assert_eq!(source.upload_at(&up, &new, top, 1, 1).unwrap_err().name(), "texture-detile-shape");
}

#[test]
fn a_downgrade_copy_keeps_the_lower_mips() {
    let device = ring_test_device();
    let up = bound_uploader(&device);
    let allocator = allocator_on(&device);
    let mut p = plan(Dimension::Texture2D, (128, 64, 3, 8), 28, Swizzle::SW_64KB_D);
    p.layout = InitialLayout::Common;
    let (linear, tiled) = content(&p);
    // The old state holds mips 1.. (every slice).
    let old_plan = chain_plan(&p, 1).unwrap();
    let old = create_texture(&allocator, &old_plan).unwrap();
    let source = ChainSource::new(&p, &tiled, 0).unwrap();
    for slice in 0..3 {
        source.upload_at(&up, &old, 1, slice * 8 + 1, 7).unwrap();
    }
    // Down to mips 3..: copied, nothing streamed.
    let new = create_texture(&allocator, &chain_plan(&p, 3).unwrap()).unwrap();
    let fence = copy_mips(&up, Side { host: &old, top: 1 }, Side { host: &new, top: 3 }, 3, 5).unwrap();
    wait_fence(&up, fence);
    let kept: Vec<_> = (0..3).flat_map(|s| linear.subresources[s * 8 + 3..s * 8 + 8].iter().cloned()).collect();
    assert_reads_back(&up, &new, &Linear { bytes: linear.bytes.clone(), subresources: kept });
}

/// The retained-mip copy and the upload into a truncated texture on a debug
/// device: no message. Process-wide debug layer:
/// `cargo test -p enginehook-d3d12 --lib texture::tests_residency -- --ignored`.
#[test]
#[ignore = "process-wide debug layer: run alone"]
fn the_residency_copy_passes_the_debug_layer() {
    let (device, info) = super::tests_layout::debug_device();
    let up = bound_uploader(&device);
    let allocator = allocator_on(&device);
    let mut p = plan(Dimension::Texture2D, (64, 64, 1, 7), 71, Swizzle::SW_4KB_S);
    p.layout = InitialLayout::Common;
    let (_, tiled) = content(&p);
    let old = create_texture(&allocator, &p).unwrap();
    upload_texture(&up, &old, &p, &tiled, 0, 7).unwrap();
    let new = create_texture(&allocator, &chain_plan(&p, 2).unwrap()).unwrap();
    copy_mips(&up, Side { host: &old, top: 0 }, Side { host: &new, top: 2 }, 3, 4).unwrap();
    let last = ChainSource::new(&p, &tiled, 0).unwrap().upload_at(&up, &new, 2, 2, 1).unwrap();
    wait_fence(&up, last);
    assert_eq!(super::tests_layout::messages(&info), Vec::<String>::new(), "residency copy");
}

/// A texture is worth keeping when it holds mips of one asset that no other
/// texture holds.
#[test]
fn a_texture_names_one_asset_until_another_holds_it() {
    let (one, two) = (Content(1), Content(2));
    let r = Resident::default();
    r.supersede();
    assert_eq!(r.content(), None, "never streamed");
    r.name(one);
    assert_eq!(r.content(), None, "nothing written yet");
    r.mark(0b1100, Proof::copy(3));
    r.name(one);
    assert_eq!(r.content(), Some(one));
    r.supersede();
    assert_eq!(r.content(), None);
    assert_eq!(r.covers(0b1100), Some(Proof::copy(3)), "its mips are still there");
    let mixed = Resident::default();
    mixed.mark(1, Proof::copy(1));
    mixed.name(one);
    mixed.name(two);
    assert_eq!(mixed.content(), None, "of two assets");
}
