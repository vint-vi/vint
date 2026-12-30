//! The target clear value read at the create decision (`clear`).

use enginehook_contract::plan::ClearValue;

use super::clear::{Missing, clear_value, read_entry};
use super::record::{Record, TAG_TEXTURE};

fn target(bind: u16, format: u8) -> Record {
    Record { bind, flags: TAG_TEXTURE << 7, width: 64, height: 32, depth_or_array: 1, kind: 1, format, mips: 1, state_slot: 2, ..Default::default() }
}

fn raw(words: [u32; 4]) -> [u8; 16] {
    let mut out = [0u8; 16];
    for (i, w) in words.iter().enumerate() {
        out[4 * i..4 * i + 4].copy_from_slice(&w.to_le_bytes());
    }
    out
}

#[test]
fn a_render_target_takes_the_four_colour_floats_in_its_host_format() {
    let colour = [0.0f32.to_bits(), 0.5f32.to_bits(), 1.0f32.to_bits(), 1.0f32.to_bits()];
    let got = clear_value(&target(0x28, 10), &raw(colour), 0).unwrap().unwrap();
    assert_eq!(got, ClearValue::Color { format: 10, rgba: colour });
    // In the format the target is made in, where the card refuses its own.
    let refused = clear_value(&target(0xa8, 86), &raw(colour), 0).unwrap().unwrap();
    assert_eq!(refused, ClearValue::Color { format: enginehook_d3d12::target_format::of(86), rgba: colour });
    // A typeless texture still clears in the typed sRGB of its views.
    let srgb = clear_value(&target(0xa8, 29), &raw(colour), 0).unwrap().unwrap();
    assert_eq!(srgb, ClearValue::Color { format: 29, rgba: colour });
}

#[test]
fn a_depth_target_takes_the_depth_float_and_the_stencil_byte_in_the_engine_order() {
    let mut bytes = raw([1.0f32.to_bits(), 0, 0, 0]);
    bytes[4] = 7;
    // The console D16S8 number names the host D32S8 (20).
    let got = clear_value(&target(0x48, 118), &bytes, 0).unwrap().unwrap();
    assert_eq!(got, ClearValue::DepthStencil { format: 20, depth: 1.0f32.to_bits(), stencil: 7 });
    // RT is tested first, as the engine does.
    assert!(matches!(clear_value(&target(0x60, 10), &bytes, 0), Some(Ok(ClearValue::Color { .. }))));
}

#[test]
fn a_typeless_colour_target_needs_its_typed_view_format() {
    // 27 R8G8B8A8_TYPELESS: refused alone, typed by a declared 28 view.
    assert_eq!(clear_value(&target(0x28, 27), &[0; 16], 0), Some(Err(Missing::Typeless)));
    assert!(matches!(clear_value(&target(0x28, 27), &[0; 16], 28), Some(Ok(ClearValue::Color { format: 28, .. }))));
}

#[test]
fn a_texture_that_is_no_target_has_no_clear_value() {
    assert_eq!(clear_value(&target(0x08, 28), &[0; 16], 0), None);
}

#[test]
fn the_entry_read_follows_the_engine_layout() {
    // Entry with n = 3 subresources: clear value at 0x84 + 96 * 3.
    let mut entry = vec![0u8; 0x84 + 96 * 3 + 16];
    entry[0x80..0x82].copy_from_slice(&3u16.to_le_bytes());
    let value = raw([1, 2, 3, 4]);
    entry[0x84 + 96 * 3..].copy_from_slice(&value);
    let entries: [usize; 2] = [0, entry.as_ptr() as usize];
    let table: usize = entries.as_ptr() as usize;
    let global = &table as *const usize as usize;
    // SAFETY: the fake global, table and entry live through the reads.
    unsafe {
        assert_eq!(read_entry(global, 2), Ok(value));
        assert_eq!(read_entry(global, 1), Err(Missing::NoEntry), "null entry");
        assert_eq!(read_entry(global, 0), Err(Missing::NoSlot));
        assert_eq!(read_entry(0, 2), Err(Missing::NoEntry), "not installed");
    }
}
