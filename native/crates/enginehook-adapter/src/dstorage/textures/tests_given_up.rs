//! Levels the title gave up (module `given_up`): what a lowering files, and
//! what the slot's next change takes out.

use enginehook_contract::plan::{Decode, InitialLayout, Purpose, TextureFlags, TextureShape};
use enginehook_contract::texture::Swizzle;

use super::*;
use crate::dstorage::textures::residency::{book_chain, retire, unbook};
use crate::texture::tests_native::Fixture;

const MIPS: u32 = 11;

/// 1024x1024 with 11 mips: 4 bytes a texel (format 28), or BC1 (71).
fn plan(format: u32) -> TexturePlan {
    TexturePlan {
        shape: TextureShape { dimension: Dimension::Texture2D, width: 1024, height: 1024, depth_or_array: 1, mips: MIPS as u16, samples: 1 },
        format,
        flags: TextureFlags::default(),
        purpose: Purpose::GpuOnly,
        decode: Decode::Detile { swizzle: Swizzle::SW_4KB_S },
        cast: 0,
        layout: InitialLayout::Common,
        clear: None,
    }
}

#[test]
fn what_is_given_back_is_the_share_of_the_levels_above() {
    let (k, m) = (1u64 << 10, 1u64 << 20);
    let p = plan(28);
    // 5.33 MiB whole; from mip 1 on 1.33 MiB, placed in 64 KiB steps.
    assert_eq!(given_bytes(&p, 1, 0, 1, 5504 * k), 5504 * k - 1408 * k);
    assert_eq!(given_bytes(&p, 1, 1, 2, 1408 * k), 1408 * k - 384 * k);
    assert_eq!(given_bytes(&p, 1, 1, 1, m), 0, "the slot names all of it");
    assert_eq!(given_bytes(&p, 1, 2, 1, m), 0);
    assert_eq!(given_bytes(&p, 1, 0, MIPS, m), 0, "no level would be left");
    // Small ones are placed in 4 KiB steps.
    assert_eq!(given_bytes(&p, 1, 6, 7, 4 * k), 0);
    // A volume loses half its slices with each level too.
    let mut volume = p;
    volume.shape = TextureShape { dimension: Dimension::Texture3D, width: 64, height: 64, depth_or_array: 64, mips: 7, samples: 1 };
    assert_eq!(given_bytes(&volume, 1, 0, 1, 1216 * k), 1216 * k - 192 * k);
}

/// The estimate against what the allocator places, for the sizes play has.
#[test]
fn the_estimate_is_what_a_shorter_texture_saves() {
    let f = Fixture::new();
    for (format, block) in [(28, 1), (71, 4)] {
        let p = plan(format);
        let sizes: Vec<u64> = (0..4)
            .map(|top| {
                let (key, raw) = book_chain(&f.owner, &p, top).unwrap();
                let bytes = card_bytes(&f.owner, key);
                unbook(&f.owner, key, raw);
                bytes
            })
            .collect();
        for from in 0..3u32 {
            for to in from + 1..4 {
                let real = sizes[from as usize] - sizes[to as usize];
                let said = given_bytes(&p, block, from, to, sizes[from as usize]);
                assert!(said.abs_diff(real) <= 64 << 10, "format {format}, {from} to {to}: said {said}, real {real} ({sizes:?})");
            }
        }
    }
}

const PLACE: Place = Place { slot: 1, record: 0x1000, page: 0x2000, streams: 4 };

#[test]
fn a_lowering_files_the_levels_and_the_next_change_takes_them_out() {
    let f = Fixture::new();
    let (owner, p) = (&f.owner, plan(28));
    let (key, raw) = book_chain(owner, &p, 0).unwrap();
    let now = Current { raw, key, top: 0 };
    let held = card_bytes(owner, key);
    list(owner, PLACE, now, &p, 1, 2);
    assert_eq!(owner.book().given_up_bytes(), given_bytes(&p, 1, 0, 2, held));
    list(owner, PLACE, now, &p, 1, 1);
    assert_eq!(owner.book().given_up_bytes(), given_bytes(&p, 1, 0, 1, held), "raised in part: the rest, once");
    list(owner, PLACE, now, &p, 1, 0);
    assert_eq!(owner.book().given_up_len().0, 0, "the slot names every level");
    list(owner, PLACE, now, &p, 1, 2);
    owner.keys().remove(raw);
    retire(owner, key).unwrap();
    assert_eq!((owner.book().given_up_bytes(), owner.book().given_up_len()), (0, (0, 0)), "released with its record");
    // SAFETY: the engine reference `book_chain` gave.
    drop(unsafe { <windows::Win32::Graphics::Direct3D12::ID3D12Resource as windows::core::Interface>::from_raw(raw as *mut _) });
}

#[test]
fn what_gives_back_little_is_left_out() {
    let f = Fixture::new();
    let (owner, p) = (&f.owner, plan(28));
    // From mip 4 (64x64, 24 KiB) nothing reaches 64 KiB.
    let (key, raw) = book_chain(owner, &p, 4).unwrap();
    list(owner, PLACE, Current { raw, key, top: 4 }, &p, 1, 6);
    assert_eq!(owner.book().given_up_len().0, 0);
    unbook(owner, key, raw);
}
