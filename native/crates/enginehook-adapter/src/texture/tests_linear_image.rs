//! The decoded pictures' rows, statement, requests and upload
//! (`super::linear_image`).

use enginehook_contract::plan::{Decode, Plan, Purpose};
use enginehook_seam::sitetable::SiteTable;

use super::install::{Form, decode};
use super::linear_image::{CHAIN, ImageRow, NOT_STATED, REQUEST, Request, Subresource, image_request, rows_request, state_image, stated};
use super::record::off;
use super::tests_native::{Fixture, do_create, drop_engine_reference, record, resource_of, wait};

const BLOCK: u64 = 0x10_0000;
const IMAGE: u64 = 0x20_0000;

/// The engine's 14-byte description of a 2D texture.
fn desc(width: u16, height: u16, format: u8, mips: u8) -> [u8; 14] {
    let mut d = [0u8; 14];
    d[..2].copy_from_slice(&width.to_le_bytes());
    d[2..4].copy_from_slice(&height.to_le_bytes());
    d[4] = 1;
    d[6] = 1;
    d[7] = format;
    d[8] = 0xFF;
    d[10] = mips;
    d
}

fn over(block: u64, size: u64) -> Request {
    [0, 0, block, size, 0]
}

fn sub(index: u32, bytes: u64) -> Subresource {
    Subresource { index, bytes }
}

#[test]
fn the_nine_rows_decode_to_their_statement_and_create() {
    let table = SiteTable::parse(include_str!("../../sites/texture.toml")).expect("the rows parse");
    let at = |rva: u64| decode(table.sites.iter().find(|r| r.rva == Some(rva)).expect("row")).unwrap().form;
    for (state, block, create) in [
        (0x274cb50, [0x48, 0x89, 0xFA], 0x274cbda),
        (0x274cd00, [0x48, 0x89, 0xF2], 0x274cd87),
        (0x274ce95, [0x4C, 0x89, 0xF2], 0x274cf2e),
        (0x249cf94, [0x4C, 0x89, 0xEA], 0x249d023),
    ] {
        assert_eq!(at(state), Form::LinearImage(ImageRow::State { block }), "{state:#x}");
        assert_eq!(at(create), Form::LinearImage(ImageRow::Create { callee: 0x5204e60 }), "{create:#x}");
    }
    assert_eq!(at(0x249c0d3), Form::LinearImage(ImageRow::Rows { callee: 0x5204e60 }));
}

/// Any other instruction before the slot-4 call is no row of this form.
#[test]
fn a_statement_row_that_does_not_load_the_block_is_refused() {
    let table = SiteTable::parse(include_str!("../../sites/texture.toml")).expect("the rows parse");
    let mut entry = table.entry("decoded_picture_jpeg_14249ca20").unwrap().clone();
    // `mov rcx, r13`.
    entry.bytes[2] = 0xE9;
    entry.blake3 = blake3::hash(&entry.bytes).to_hex().to_string();
    assert!(decode(&entry).is_err());
}

#[test]
fn a_picture_becomes_the_linear_source_of_the_create_over_its_block() {
    // 536x536 BC1, one mip: 134 x 134 blocks of 8 bytes.
    let size = 134 * 134 * 8;
    let picture = stated(None, sub(0, size), BLOCK, IMAGE).unwrap();
    let request = image_request(Some(picture), &desc(536, 536, 71, 1), &over(BLOCK, 0x4_0000));
    assert_eq!(request, Ok([IMAGE, 0, 0, 0, 0]));
}

#[test]
fn mips_must_follow_each_other_tightly_from_the_first() {
    let first = stated(None, sub(0, 64), BLOCK, IMAGE).unwrap();
    let both = stated(Some(first), sub(1, 16), BLOCK, IMAGE + 64).unwrap();
    let d = desc(4, 4, 28, 2);
    assert_eq!(image_request(Some(both), &d, &over(BLOCK, 0x1000)), Ok([IMAGE, 0, 0, 0, 0]));
    // One mip missing, a gap, another block, a repeated and an orphan mip.
    assert_eq!(image_request(Some(first), &d, &over(BLOCK, 0x1000)), Err(CHAIN));
    assert_eq!(stated(Some(first), sub(1, 16), BLOCK, IMAGE + 256), Err(CHAIN));
    assert_eq!(stated(Some(first), sub(1, 16), BLOCK + 8, IMAGE + 64), Err(CHAIN));
    assert_eq!(stated(Some(both), sub(1, 16), BLOCK, IMAGE + 80), Err(CHAIN));
    assert_eq!(stated(None, sub(1, 16), BLOCK, IMAGE), Err(CHAIN));
    // A new picture replaces one whose later step failed.
    assert_eq!(stated(Some(both), sub(0, 64), BLOCK, IMAGE), Ok(first));
}

#[test]
fn a_create_without_its_picture_or_with_more_than_a_block_is_refused() {
    let d = desc(4, 4, 28, 1);
    let picture = stated(None, sub(0, 64), BLOCK, IMAGE).unwrap();
    assert_eq!(image_request(None, &d, &over(BLOCK, 64)), Err(NOT_STATED));
    assert_eq!(image_request(Some(picture), &d, &over(BLOCK + 8, 64)), Err(NOT_STATED));
    for request in [[IMAGE, 0, BLOCK, 64, 0], [0, 0, 0, 64, 0], [0, 0, BLOCK, 64, 1]] {
        assert_eq!(image_request(Some(picture), &d, &request), Err(REQUEST));
        assert_eq!(rows_request(&d, &request), Err(REQUEST));
    }
    for (bytes, block, source) in [(0, BLOCK, IMAGE), (64, 0, IMAGE), (64, BLOCK, 0)] {
        assert_eq!(stated(None, sub(0, bytes), block, source), Err(REQUEST));
    }
    // An unknown format has no size to check.
    assert_eq!(image_request(Some(picture), &desc(4, 4, 0, 1), &over(BLOCK, 64)), Err(CHAIN));
}

/// The RGBA8 helper's rows are 4 * width bytes, at any width.
#[test]
fn a_block_of_tight_rows_is_its_own_source() {
    let d = desc(100, 30, 28, 1);
    assert_eq!(rows_request(&d, &over(BLOCK, 100 * 30 * 4)), Ok([BLOCK, 0, 0, 0, 0]));
    assert_eq!(rows_request(&d, &over(BLOCK, 512 * 30)), Err(REQUEST));
}

#[test]
fn the_hook_answers_the_engine_success() {
    let mut wrapper = [0u32; 18];
    wrapper[0x24 / 4] = 64;
    wrapper[0x2C / 4] = 1;
    assert_eq!(state_image(wrapper.as_ptr() as u64, BLOCK, IMAGE), 1);
}

/// The texture made from a picture holds the picture: BC1 as the gallery's
/// photos (a height off the block grid too), RGBA8 rows of a width whose
/// console pitch would differ.
#[test]
fn a_picture_is_uploaded_once_and_reads_back_the_same() {
    let f = Fixture::new();
    for (width, height, format, row, rows) in
        [(536u16, 536u16, 71u8, 134 * 8, 134), (320, 178, 71, 80 * 8, 45), (100, 30, 28, 400, 30)]
    {
        let picture: Vec<u8> = (0..row * rows).map(|i: usize| (i * 7 + i / row) as u8).collect();
        let source = picture.as_ptr() as u64;
        let now = stated(None, sub(0, picture.len() as u64), BLOCK, source).unwrap();
        let request = image_request(Some(now), &desc(width, height, format, 1), &over(BLOCK, 0x10_0000)).unwrap();
        let mut rec = record(width, height, 1, 0x08, 0);
        // SAFETY: the record's own bytes.
        unsafe {
            rec.as_mut_ptr().cast::<u8>().add(off::FORMAT).write(format);
            rec.as_mut_ptr().cast::<u8>().add(off::SELECTOR).write(0xFF);
        }
        do_create(&f.owner, &mut rec, Some(&request)).expect("created");
        let key = f.owner.keys().get(resource_of(&rec) as usize).unwrap();
        let Plan::Texture(plan) = f.owner.book().with(key, |_, plan| *plan).unwrap() else { panic!("a texture plan") };
        assert_eq!((plan.purpose, plan.decode), (Purpose::GpuOnly, Decode::None));
        wait("the upload fence", || f.owner.book().ready(key).unwrap());
        let mapped = super::cpu_source::copy_once(&f.owner, key, None).expect("copied back");
        let pitch = super::cpu_source::linear_pitch(u32::from(format), u32::from(width), u32::from(height)).unwrap() as usize;
        for y in 0..rows {
            // SAFETY: the readback child holds `rows` rows of `pitch` bytes.
            let read = unsafe { std::slice::from_raw_parts((mapped + y * pitch) as *const u8, row) };
            assert_eq!(read, &picture[y * row..][..row], "{width}x{height} row {y}");
        }
        drop_engine_reference(&rec);
    }
}
