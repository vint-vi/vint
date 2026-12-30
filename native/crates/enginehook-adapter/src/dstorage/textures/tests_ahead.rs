//! The store of textures created ahead (no device), and the description it
//! asks for against the one the block takes.

use enginehook_contract::plan::{Decode, Dimension, InitialLayout, Purpose, TextureFlags, TextureShape};
use enginehook_contract::texture::Swizzle;

use crate::dstorage::textures::stream::tests::{BC1_1024, BC7_TALL, XG_ARRAY, build};
use crate::dstorage::textures::block::tests::slot_record;
use super::*;

fn plan(width: u32) -> TexturePlan {
    TexturePlan {
        shape: TextureShape { dimension: Dimension::Texture2D, width, height: 64, depth_or_array: 1, mips: 5, samples: 1 },
        format: 71,
        flags: TextureFlags::default(),
        purpose: Purpose::GpuOnly,
        decode: Decode::Detile { swizzle: Swizzle::SW_4KB_S },
        cast: 0,
        layout: InitialLayout::Common,
        clear: None,
    }
}

fn empty(store: &Store<u32>) -> bool {
    (store.held, store.held_bytes) == (0, 0)
}

#[test]
fn a_texture_goes_to_one_taker_of_its_own_description() {
    let (mut s, now) = (Store::default(), Instant::now());
    assert!(s.ask(plan(64), 100) && s.ask(plan(128), 100) && s.ask(plan(64), 100));
    for texture in 1..=3 {
        let p = s.next().unwrap();
        s.made(&p, Some(texture), now);
    }
    assert_eq!(s.next(), None);
    assert_eq!(s.take(&plan(256)), Found::Nothing, "a description nobody asked for");
    assert_eq!((s.take(&plan(64)), s.take(&plan(64)), s.take(&plan(64))), (Found::Ready(1), Found::Ready(3), Found::Nothing));
    assert_eq!(s.take(&plan(128)), Found::Ready(2));
    assert!(empty(&s));
}

#[test]
fn an_ask_the_taker_overtakes_is_not_created() {
    let mut s = Store::<u32>::default();
    assert!(s.ask(plan(64), 100));
    assert_eq!(s.take(&plan(64)), Found::Nothing, "not created yet: the caller creates it");
    assert_eq!(s.next(), None, "and nobody else does");
    assert!(empty(&s));
}

/// A creation that runs is waited for, unless an equal ask can be withdrawn; one
/// that nobody waits for any more serves the next taker; a refused one leaves
/// nothing held.
#[test]
fn a_running_creation_is_never_lost() {
    let (mut s, now) = (Store::default(), Instant::now());
    assert!(s.ask(plan(64), 100));
    let p = s.next().unwrap();
    assert_eq!(s.take(&plan(64)), Found::Running);
    assert!(s.ask(plan(64), 100));
    assert_eq!(s.take(&plan(64)), Found::Nothing, "the ask not started is withdrawn");
    assert_eq!(s.take(&plan(64)), Found::Running);
    s.untaken(now, &mut Vec::new());
    s.made(&p, Some(7), now);
    assert_eq!(s.take(&plan(64)), Found::Ready(7));
    assert!(s.ask(plan(64), 100));
    let p = s.next().unwrap();
    s.made(&p, None, now);
    assert_eq!(s.take(&plan(64)), Found::Nothing);
    assert!(empty(&s));
}

#[test]
fn what_nobody_takes_is_given_back_after_its_time_only() {
    let (mut s, t0) = (Store::default(), Instant::now());
    for (texture, at) in [(1u32, t0), (2, t0 + LOOK * 3)] {
        assert!(s.ask(plan(64), 100));
        let p = s.next().unwrap();
        s.made(&p, Some(texture), at);
    }
    let mut out = Vec::new();
    s.untaken(t0, &mut out);
    assert!(out.is_empty());
    s.untaken(t0 + LOOK, &mut out);
    assert_eq!(out, [1]);
    s.untaken(t0 + LOOK * 4, &mut out);
    assert_eq!(out, [1, 2]);
    assert!(empty(&s) && s.buckets.is_empty());
}

#[test]
fn the_room_bounds_the_count_and_the_bytes() {
    let mut s = Store::<u32>::default();
    assert_eq!((0..ROOM + 5).filter(|_| s.ask(plan(64), 1)).count(), ROOM);
    let mut s = Store::<u32>::default();
    assert_eq!((0..100).filter(|_| s.ask(plan(64), ROOM_BYTES / 4)).count(), 4);
    assert_eq!(s.take(&plan(64)), Found::Nothing);
    assert!(s.ask(plan(64), ROOM_BYTES / 4), "a withdrawn ask gives its room back");
}

/// The description asked for at the construct is the one the block looks up
/// for `0 -> 1`, made of the same facts by its own path.
#[test]
fn the_ask_names_the_texture_the_block_takes() {
    for (a1, a2) in [BC1_1024, BC7_TALL, XG_ARRAY] {
        let record = LayoutRecord::from_bytes(&build(a1, a2));
        let shell = slot_record(&record.desc);
        let whole = crate::dstorage::textures::slot::shell_plan(&shell, stream::desc_swizzle(&record.desc).unwrap()).unwrap();
        let (asked, bytes) = first_texture(&record, &whole).unwrap();
        let EntryWork::Read(read) = entry_work(&record, 0, 1).unwrap() else { panic!("a first residency reads") };
        let block = stream::texture(&record).unwrap().desc.block;
        assert_eq!(asked, chain_plan(&whole, residency::host_top(&whole, block, read.first_mip)).unwrap());
        assert!(asked.shape.mips < whole.shape.mips || read.first_mip == 0);
        assert_eq!(bytes, read.end(&record));
        // The block books `chain_plan(whole, top)`; the job books the asked
        // plan whole: the same texture.
        assert_eq!(chain_plan(&asked, 0).unwrap(), asked);
    }
}
