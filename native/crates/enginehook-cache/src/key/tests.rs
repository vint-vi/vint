use std::hash::BuildHasher;

use super::*;
use crate::refusals::CACHE_KEY_RANGE;

#[test]
fn packs_and_unpacks() {
    let k = Key::new(7, 0x00AB_CDEF_0123_4567, 4096, 3).unwrap();
    assert_eq!(k.file(), 7);
    assert_eq!(k.offset(), 0x00AB_CDEF_0123_4567);
    assert_eq!(k.size(), 4096);
    assert_eq!(k.codec(), 3);
    let (a, b) = k.words();
    assert_eq!(Key::from_words(a, b), k);
}

#[test]
fn is_sixteen_bytes() {
    assert_eq!(size_of::<Key>(), 16);
}

#[test]
fn oversized_offset_is_refused() {
    assert_eq!(Key::new(1, 1 << 56, 1, 0), Err(CACHE_KEY_RANGE));
}

#[test]
fn codec_distinguishes_keys_and_hashes() {
    let a = Key::new(1, 10, 20, 0).unwrap();
    let b = Key::new(1, 10, 20, 1).unwrap();
    assert_ne!(a, b);
    let s = foldhash::fast::FixedState::default();
    assert_ne!(s.hash_one(a), s.hash_one(b));
    assert_eq!(s.hash_one(a), s.hash_one(a));
}

#[test]
fn a_content_key_uses_all_sixteen_bytes() {
    let mut hash = [0u8; 16];
    for (i, b) in hash.iter_mut().enumerate() {
        *b = i as u8 + 1;
    }
    let k = Key::from_content(hash);
    assert_eq!(k, Key::from_content(hash));
    for i in 0..16 {
        let mut other = hash;
        other[i] ^= 0x80;
        assert_ne!(Key::from_content(other), k, "byte {i} is part of the key");
    }
}
