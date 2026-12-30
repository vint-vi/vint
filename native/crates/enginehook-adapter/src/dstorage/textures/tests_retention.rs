//! Dropped textures: what names a content,
//! and on the software adapter the way of a texture from its release to the
//! next ask.

use enginehook_contract::plan::{Decode, Dimension, InitialLayout, Purpose, TextureFlags, TextureShape};
use enginehook_contract::texture::Swizzle;

use crate::dstorage::textures::stream::tests::{CUBE_BC7_128, cube_record};
use super::*;
use crate::texture::tests_native::Fixture;

fn plan() -> TexturePlan {
    TexturePlan {
        shape: TextureShape { dimension: Dimension::Texture2D, width: 256, height: 256, depth_or_array: 1, mips: 9, samples: 1 },
        format: 28,
        flags: TextureFlags::default(),
        purpose: Purpose::GpuOnly,
        decode: Decode::Detile { swizzle: Swizzle::SW_4KB_S },
        cast: 0,
        layout: InitialLayout::Common,
        clear: None,
    }
}

const CHAIN: u32 = 9;
const ROOM: u64 = 64 << 20;

/// The texture of an upgrade to the chain from `want`, its mips written.
fn upgraded(owner: &DeviceOwner, want: u32, content: Content) -> Target {
    let target = target(owner, None, &plan(), 1, want, Some(content)).unwrap();
    if let Target::New { key, .. } = target {
        owner
            .book()
            .with(key, |host, _| {
                let HostResource::Texture(t) = host else { panic!("a texture") };
                t.resident().name(content);
                t.resident().mark(tail_mask(want, CHAIN), Proof::copy(1));
            })
            .unwrap();
    }
    target
}

/// What the engine's final release does with `raw`: the seam's half and its
/// own COM reference.
fn dropped(owner: &DeviceOwner, raw: usize) {
    let key = owner.keys().remove(raw).expect("a texture the engine holds");
    retire(owner, key).unwrap();
    // SAFETY: the engine reference its target gave.
    drop(unsafe { ID3D12Resource::from_raw(raw as *mut core::ffi::c_void) });
}

#[test]
fn a_content_is_named_by_every_fact_of_its_source() {
    let record = cube_record(CUBE_BC7_128);
    let name = content(7, 0x4000, &record);
    assert_eq!(name, content(7, 0x4000, &record));
    let mut others = vec![content(8, 0x4000, &record), content(7, 0x5000, &record)];
    for change in [
        |r: &mut LayoutRecord| r.desc[13] ^= 1,
        |r: &mut LayoutRecord| r.start[3] ^= 1,
        |r: &mut LayoutRecord| r.count[0] ^= 1,
        |r: &mut LayoutRecord| r.planes ^= 1,
    ] {
        let mut other = cube_record(CUBE_BC7_128);
        change(&mut other);
        others.push(content(7, 0x4000, &other));
    }
    assert!(others.iter().all(|&other| other != name));
}

#[test]
fn a_dropped_texture_answers_the_next_ask_of_its_content() {
    let f = Fixture::new();
    let owner = &f.owner;
    owner.book().bound_retained(ROOM).unwrap();
    let asset = Content(1);
    let Target::New { key, raw, top } = upgraded(owner, 2, asset) else { panic!("nothing was dropped yet") };
    assert_eq!(top, 2);
    dropped(owner, raw);
    assert!(owner.book().retained_bytes() > 0);
    assert_eq!(owner.keys().get(raw), None, "no engine record names it");
    // Another asset does not get it; a smaller ask of the same one does.
    let Target::New { raw: other, .. } = upgraded(owner, 2, Content(2)) else { panic!("another content") };
    assert_eq!(upgraded(owner, 4, asset), Target::Back { key, raw, top: 2 });
    assert_eq!(owner.keys().get(raw), Some(key), "the engine can release it again");
    assert_eq!(resident(owner, key, tail_mask(4, CHAIN)).unwrap(), Some(Proof::copy(1)), "complete when its producer is");
    assert_eq!(owner.book().retained_bytes(), 0);
    dropped(owner, raw);
    assert_eq!(upgraded(owner, 2, asset), Target::Back { key, raw, top: 2 }, "any number of times");
    dropped(owner, raw);
    dropped(owner, other);
    owner.book().bound_retained(0).unwrap();
}

/// Dropped while its smaller mips were still being written, and back: the status of
/// the raise waits for all the view will name, not for the mips it asked alone.
#[test]
fn a_raise_to_a_texture_that_came_back_waits_for_every_mip_it_names() {
    let f = Fixture::new();
    let owner = &f.owner;
    let (key, raw) = book_chain(owner, &plan(), 2).unwrap();
    let ends = |first| crate::dstorage::textures::load::named_proof(owner, key, first, CHAIN);
    owner
        .book()
        .with(key, |host, _| {
            let HostResource::Texture(t) = host else { panic!("a texture") };
            t.resident().mark(Resident::mask(2, 1), Proof::copy(3));
            assert_eq!(t.resident().covers(tail_mask(2, CHAIN)), None);
            t.resident().mark(tail_mask(3, CHAIN), Proof::copy(9));
        })
        .unwrap();
    assert_eq!(resident(owner, key, Resident::mask(2, 1)).unwrap(), Some(Proof::copy(3)));
    assert_eq!(ends(2), Ok(Proof::copy(9)));
    assert_eq!(ends(1), Err(crate::dstorage::textures::slot_view::NOT_RESIDENT));
    unbook(owner, key, raw);
}

#[test]
fn a_dropped_texture_without_the_asked_mips_goes_for_a_new_one() {
    let f = Fixture::new();
    let owner = &f.owner;
    owner.book().bound_retained(ROOM).unwrap();
    let asset = Content(1);
    let Target::New { key, raw, .. } = upgraded(owner, 4, asset) else { panic!("new") };
    dropped(owner, raw);
    let Target::New { raw: larger, top, .. } = upgraded(owner, 1, asset) else { panic!("the dropped one starts at mip 4") };
    assert_eq!(top, 1);
    assert_eq!(owner.book().retained_len(), 0, "{key:?} was released");
    dropped(owner, larger);
    owner.book().bound_retained(0).unwrap();
}

#[test]
fn a_texture_nobody_can_ask_for_retires_as_before() {
    let f = Fixture::new();
    let owner = &f.owner;
    owner.book().bound_retained(ROOM).unwrap();
    // Replaced by a larger one.
    let Target::New { key, raw, .. } = upgraded(owner, 4, Content(1)) else { panic!("new") };
    owner
        .book()
        .with(key, |host, _| if let HostResource::Texture(t) = host { t.resident().supersede() })
        .unwrap();
    dropped(owner, raw);
    assert_eq!(owner.book().retained_len(), 0);
    // Never written.
    let (_, raw) = book_chain(owner, &plan(), 3).unwrap();
    dropped(owner, raw);
    assert_eq!(owner.book().retained_len(), 0);
}
