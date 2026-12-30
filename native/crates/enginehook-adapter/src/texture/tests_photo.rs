//! The photo capture's rows, statement and item checks (`super::photo`).

use enginehook_seam::sitetable::SiteTable;

use super::install::{Form, decode};
use super::photo::{ITEM, ITEM_DEST, ItemAt, PhotoRow, item_texture, stated, take_statement};

const ROWS: &str = include_str!("../../sites/texture.toml");

fn form(name: &str) -> Form {
    let table = SiteTable::parse(ROWS).expect("the rows parse");
    decode(table.entry(name).unwrap()).unwrap().form
}

#[test]
fn the_photo_rows_name_the_create_item_copy_and_job_start() {
    assert_eq!(form("photo_target_create_142627ae0"), Form::BackingCall { callee_rva: 0xcc24a0 });
    assert_eq!(form("photo_item_142627750"), Form::Photo(PhotoRow::Item { create: 0x5cac460 }));
    assert_eq!(
        form("photo_copy_142627750"),
        Form::Photo(PhotoRow::Copy {
            request: 0x4dbce00,
            state: 0x118,
            flush: 0x4e34010,
            batch: 0x12780,
            kind: 0x12295,
            list: 0x127c8,
            tracking: 0x1220c,
        })
    );
    assert_eq!(form("photo_read_142627890"), Form::Photo(PhotoRow::Read { submit: 0x50f6bb0, item: ItemAt::Global(0x76b8e90) }));
}

/// The picture store's rows: the photo's own item create, copy facts and job
/// start; only the item's place differs.
#[test]
fn the_picture_store_rows_are_the_photo_ones_with_the_item_past_the_job() {
    assert_eq!(form("picture_item_145719d80"), form("photo_item_142627750"));
    assert_eq!(form("picture_copy_145719d80"), form("photo_copy_142627750"));
    assert_eq!(form("picture_read_140e13020"), Form::Photo(PhotoRow::Read { submit: 0x50f6bb0, item: ItemAt::Job(0x88) }));
}

/// Only a source asked under the statement is the photo's, and only once.
#[test]
fn the_statement_is_taken_once_by_the_source_under_it() {
    assert!(!take_statement());
    assert_eq!(stated(|| (take_statement(), take_statement())), Some((true, false)));
    assert!(!take_statement());
    assert_eq!(stated(|| 7), None);
    assert!(!take_statement());
}

#[test]
fn an_item_without_a_live_texture_or_with_a_pool_destination_is_refused() {
    let mut record = [0u64; 8];
    let mut item = [0u64; 12];
    // SAFETY: null, then local buffers as large as the offsets read.
    let ask = |item: &[u64; 12]| unsafe { item_texture(item.as_ptr() as usize) };
    // SAFETY: a null item is refused before any read.
    assert_eq!(unsafe { item_texture(0) }, Err(ITEM));
    assert_eq!(ask(&item), Err(ITEM));
    item[6] = record.as_ptr() as u64;
    assert_eq!(ask(&item), Err(ITEM));
    record[2] = 3 << 16;
    item[6] = std::hint::black_box(&record).as_ptr() as u64;
    assert_eq!(ask(&item), Err(ITEM));
    record[4] = 0x1234;
    item[6] = std::hint::black_box(&record).as_ptr() as u64;
    assert_eq!(ask(&item), Ok((record.as_ptr() as usize, 0x1234)));
    item[10] = 1;
    assert_eq!(ask(&item), Err(ITEM_DEST));
}

/// The child's row pitch (the host footprint, 256-byte rows) is the pitch the
/// item's linear computer describes, at any photo width.
#[test]
fn the_child_pitch_is_the_item_pitch() {
    for width in [1u32, 63, 64, 65, 1280, 1366, 1920, 2560, 3840] {
        assert_eq!(super::cpu_source::linear_pitch(28, width, 720), Ok((width * 4).next_multiple_of(256)));
    }
}
