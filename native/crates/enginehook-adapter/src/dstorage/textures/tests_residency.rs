//! The residency plan facts that need no device: the texture's top mip, the
//! job entry word and the resident masks.

use enginehook_contract::plan::{Decode, Dimension, InitialLayout, Purpose, TextureFlags, TexturePlan, TextureShape};
use enginehook_contract::texture::Swizzle;
use enginehook_core::resources::Key;

use super::*;

fn plan(width: u32, height: u32, mips: u16) -> TexturePlan {
    TexturePlan {
        shape: TextureShape { dimension: Dimension::Texture2D, width, height, depth_or_array: 1, mips, samples: 1 },
        format: 71,
        flags: TextureFlags::default(),
        purpose: Purpose::GpuOnly,
        decode: Decode::Detile { swizzle: Swizzle::SW_4KB_S },
        cast: 0,
        layout: InitialLayout::Common,
        clear: None,
    }
}

#[test]
fn the_top_is_the_wanted_mip_when_its_extent_is_whole_blocks() {
    let p = plan(1024, 512, 11);
    assert_eq!(host_top(&p, 4, 0), 0);
    assert_eq!(host_top(&p, 4, 3), 3, "128x64: whole 4x4 blocks");
    assert_eq!(host_top(&p, 1, 3), 3);
    // 1024 >> 9 = 2: not a whole BC block; the nearest legal top above it.
    assert_eq!(host_top(&p, 4, 9), 7, "8x4 at mip 7");
    // An uncompressed format takes any top below the last mip.
    assert_eq!(host_top(&p, 1, 12), 10, "never past the last mip");
}

#[test]
fn an_odd_block_extent_keeps_the_longer_chain() {
    // 1000 >> 1 = 500 (125 blocks), >> 2 = 250 (not whole blocks).
    let p = plan(1000, 1000, 10);
    assert_eq!(host_top(&p, 4, 1), 1);
    assert_eq!(host_top(&p, 4, 3), 1, "mips 1..3 allocated, never named by a view");
    // A width that is not whole blocks at any shift keeps the whole chain.
    assert_eq!(host_top(&plan(4, 4, 3), 4, 2), 0);
}

#[test]
fn the_entry_word_names_the_replaced_key_and_is_never_zero() {
    for key in [Key { index: 0, generation: 0 }, Key { index: 7, generation: 3 }, Key { index: u32::MAX - 1, generation: u32::MAX }] {
        let word = pack(key).unwrap();
        assert_ne!(word, 0);
        assert_eq!(unpack(word).unwrap(), Some(key));
    }
    assert_eq!(unpack(0).unwrap(), None, "no texture replaced");
    assert_eq!(pack(Key { index: u32::MAX, generation: 0 }).unwrap_err().name(), "texture-residency-stale");
    assert_eq!(unpack(0xBEEF_0000_0000).unwrap_err().name(), "texture-residency-stale", "a word no block wrote");
}

#[test]
fn the_tail_mask_names_the_mips_from_first_to_the_end() {
    assert_eq!(tail_mask(3, 7), 0b111_1000);
    assert_eq!(tail_mask(0, 1), 1);
    assert_eq!(tail_mask(7, 7), 0, "nothing past the last mip");
}

thread_local! {
    /// `(record, replacement, +0x10, +0x14, +0x20)` per call.
    static REPLACED: std::cell::RefCell<Vec<(usize, usize, u16, u32, usize)>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The entry's fields are read, then `+0x20 = 0`, `+0x08 = 0`,
/// `+0x0C &= 0xF000`.
extern "system" fn engine_replace(rec: *mut u8, replacement: usize) {
    // SAFETY: the record of the call (readable and writable through `+0x28`).
    unsafe {
        let flags = rec.add(0x10).cast::<u16>().read_unaligned();
        let size = rec.add(0x14).cast::<u32>().read_unaligned();
        let resource = rec.add(0x20).cast::<usize>().read_unaligned();
        REPLACED.with(|r| r.borrow_mut().push((rec as usize, replacement, flags, size, resource)));
        rec.add(0x20).cast::<usize>().write_unaligned(0);
        rec.add(0x08).cast::<u32>().write_unaligned(0);
        let align = rec.add(0x0C).cast::<u16>();
        align.write_unaligned(align.read_unaligned() & 0xF000);
    }
}

fn taken() -> Vec<(usize, usize, u16, u32, usize)> {
    REPLACED.with(|r| std::mem::take(&mut *r.borrow_mut()))
}

#[test]
fn the_eviction_retires_through_the_engines_own_replace() {
    let mut rec = [0u8; 0x30];
    rec[0x08..0x0C].copy_from_slice(&0x155u32.to_le_bytes());
    rec[0x0C..0x0E].copy_from_slice(&0x3400u16.to_le_bytes());
    rec[0x10..0x12].copy_from_slice(&0x0041u16.to_le_bytes());
    rec[0x14..0x18].copy_from_slice(&7u32.to_le_bytes());
    rec[0x20..0x28].copy_from_slice(&0xABCD_0000usize.to_le_bytes());
    // SAFETY: a local record of 0x30 bytes and the stand-in above.
    unsafe { defer_release(engine_replace, rec.as_mut_ptr()) }.unwrap();
    assert_eq!(taken(), [(rec.as_ptr() as usize, 0, 0x0041, 7, 0xABCD_0000)], "one call, replacement 0, the record's own fields");
    assert_eq!(rec[0x20..0x28], [0; 8], "the record names no texture");
    assert_eq!(rec[0x08..0x0C], [0; 4]);
    assert_eq!(u16::from_le_bytes([rec[0x0C], rec[0x0D]]), 0x3000);
}

#[test]
fn a_record_on_the_console_address_arm_is_refused_before_the_engine_call() {
    let mut rec = [0u8; 0x30];
    rec[0x10] = 4;
    rec[0x20..0x28].copy_from_slice(&0xABCD_0000usize.to_le_bytes());
    // SAFETY: as above.
    let refused = unsafe { defer_release(engine_replace, rec.as_mut_ptr()) }.unwrap_err();
    assert_eq!(refused.name(), "texture-residency-owned");
    assert!(taken().is_empty(), "the engine was not called");
    assert_eq!(usize::from_le_bytes(rec[0x20..0x28].try_into().unwrap()), 0xABCD_0000, "the record is untouched");
}

#[test]
fn a_replaced_texture_reaches_the_engine_list_with_no_owned_backing() {
    // SAFETY: the stand-in above; the "resource" is only carried.
    unsafe { defer_release_of(engine_replace, 0x1234_5678) }.unwrap();
    let calls = taken();
    assert_eq!(calls.len(), 1);
    let (_, replacement, flags, size, resource) = calls[0];
    assert_eq!((replacement, flags, size, resource), (0, 0, 0, 0x1234_5678), "kind 0, not owned, no size: the release entry frees no backing");
}

/// A new texture the record refuses goes back once per refusal; a published
/// one stays.
#[test]
fn a_texture_that_is_not_published_is_given_back_every_time() {
    let live = std::cell::Cell::new(0i64);
    for turn in 0..1000u64 {
        live.set(live.get() + 1);
        let answer = if turn % 2 == 0 { Err(STALE) } else { Ok(turn) };
        if undone(answer, || live.set(live.get() - 1)).is_ok() {
            // The engine's deferred release of a published texture.
            live.set(live.get() - 1);
        }
        assert_eq!(live.get(), 0, "turn {turn}");
    }
}
