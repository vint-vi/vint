//! The chunk probe (`probe`, `probe_install`): its range map, its rows and
//! the protect / give-back lifetime. Compiled only with `chunk-probe`.

use enginehook_seam::sitetable::SiteTable;
use windows_sys::Win32::System::Memory::{MEMORY_BASIC_INFORMATION, PAGE_NOACCESS, VirtualQuery};

use super::page_count::Map;
use super::probe::{HOOKS, Range, Ranges, STORES, listed};
use super::probe_install::{ROWS, rows};
use super::tests::map_bytes;
use super::*;

fn range(end: usize, store: u8) -> Range {
    Range { end, store, entry: 0, size: end, protected: true, placed_ms: 0, faults: 0 }
}

#[test]
fn the_range_map_finds_the_holder_and_only_it() {
    let mut map = Ranges::new();
    map.insert(0x1_0000, range(0x1_3000, 4)).expect("first");
    map.insert(0x2_0000, range(0x2_1000, 7)).expect("second");
    assert_eq!(map.find(0x1_0000).map(|(b, r)| (b, r.store)), Some((0x1_0000, 4)));
    assert_eq!(map.find(0x1_2FFF).map(|(b, _)| b), Some(0x1_0000));
    assert_eq!(map.find(0x1_3000), None, "the end is outside");
    assert_eq!(map.find(0xFFFF), None);
    assert_eq!(map.find(0x2_0800).map(|(_, r)| r.store), Some(7));
    assert_eq!(map.len(), 2);
}

#[test]
fn the_range_map_refuses_overlaps_and_empty_ranges() {
    let mut map = Ranges::new();
    map.insert(0x1_0000, range(0x1_3000, 1)).expect("first");
    let name = |r: Result<(), enginehook_contract::refusal::Refusal>| r.unwrap_err().name();
    assert_eq!(name(map.insert(0x1_0000, range(0x1_1000, 2))), "chunk-probe-range-overlap");
    assert_eq!(name(map.insert(0x1_2000, range(0x1_4000, 2))), "chunk-probe-range-overlap");
    assert_eq!(name(map.insert(0xF000, range(0x1_1000, 2))), "chunk-probe-range-overlap");
    assert_eq!(name(map.insert(0x5_0000, range(0x5_0000, 2))), "chunk-probe-range-empty");
    // Adjacent ranges are fine.
    map.insert(0x1_3000, range(0x1_4000, 3)).expect("adjacent");
    map.insert(0xF000, range(0x1_0000, 3)).expect("adjacent below");
    assert_eq!(map.len(), 3);
}

#[test]
fn the_range_map_unprotects_and_removes() {
    let mut map = Ranges::new();
    map.insert(0x1_0000, range(0x1_1000, 1)).expect("first");
    assert!(map.unprotected(0x1_0000));
    assert_eq!(map.find(0x1_0010).map(|(_, r)| r.protected), Some(false));
    assert!(!map.unprotected(0x9_0000));
    assert_eq!(map.remove(0x1_0000).map(|r| r.store), Some(1));
    assert!(map.is_empty());
    assert_eq!(map.find(0x1_0010), None);
}

#[test]
fn the_probe_rows_name_thirty_distinct_calls_of_the_write_back() {
    let table = SiteTable::parse(ROWS).expect("table");
    let rows = rows(&table).expect("rows");
    assert_eq!(rows.len(), HOOKS.len());
    assert_eq!(rows.len() + 1, STORES);
    for row in &rows {
        let rel = i32::from_le_bytes(row.bytes[1..5].try_into().expect("rel32"));
        let target = (row.rva + 5).wrapping_add_signed(rel as isize);
        assert_eq!(target, 0x50F75C0, "row at {:#x}", row.rva);
        assert!(row.place_rva < row.rva);
    }
    // The TxdStore's call is the chunk seam's own row, not a probe row.
    assert!(rows.iter().all(|row| row.rva != 0x23c55c3));
}

#[test]
fn a_probe_row_of_another_form_is_refused() {
    let text = ROWS.replacen("form = \"store-placed\"", "form = \"other\"", 1);
    let table = SiteTable::parse(&text).expect("table");
    assert_eq!(rows(&table).unwrap_err().name(), "chunk-probe-site-row");
}

fn protection(address: usize) -> u32 {
    // SAFETY: MEMORY_BASIC_INFORMATION is plain data; all zero is a valid value.
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a query of this process's address space into a local.
    unsafe { VirtualQuery(address as *const c_void, &mut info, std::mem::size_of_val(&info)) };
    info.Protect
}

/// Part of the lifetime test in `tests.rs` (the book is process-global).
pub(super) fn a_placed_chunk_is_listed_inaccessible_until_its_give_back() {
    let objects = alloc(0x2000, 0, Kind::Chunk).expect("class A") as usize;
    let pixels = alloc(0x5000, 1, Kind::Chunk).expect("class B") as usize;
    let bytes = map_bytes(1, 1, 0, &[(objects, 0x2000), (pixels, 0x5000)]);
    assert_eq!(Map::read(&bytes).count_b, 1);
    super::placed::placed(bytes.as_ptr(), 9);
    assert_eq!(protection(pixels), PAGE_NOACCESS);
    let (base, listed_range) = listed(pixels + 0x4FFF).expect("listed");
    assert_eq!((base, listed_range.store, listed_range.entry, listed_range.size), (pixels, 9, 0, 0x5000));
    assert!(listed(objects).is_none(), "class A is never listed");
    release(pixels, 0x5000, 1, Kind::Chunk).expect("given back");
    assert!(listed(pixels).is_none(), "the give-back unlists it");
    release(objects, 0x2000, 0, Kind::Chunk).expect("given back");
}

/// Continue build: a read of a protected chunk is taken by the handler, the
/// range opens again and the read returns the chunk's bytes.
/// Part of the lifetime test in `tests.rs` (the book is process-global).
#[cfg(feature = "chunk-probe-continue")]
pub(super) fn the_continue_build_resumes_a_reader_with_the_chunk_bytes() {
    super::probe::arm().expect("armed");
    let objects = alloc(0x1000, 0, Kind::Chunk).expect("class A") as usize;
    let pixels = alloc(0x3000, 1, Kind::Chunk).expect("class B") as usize;
    // SAFETY: a committed read-write chunk this test owns.
    unsafe { ((pixels + 0x1234) as *mut u8).write(0x5A) };
    let bytes = map_bytes(1, 1, 0, &[(objects, 0x1000), (pixels, 0x3000)]);
    super::placed::placed(bytes.as_ptr(), 3);
    assert_eq!(protection(pixels), PAGE_NOACCESS);
    // SAFETY: the fault is the probe's; the handler opens the range.
    let read = unsafe { std::ptr::read_volatile((pixels + 0x1234) as *const u8) };
    assert_eq!(read, 0x5A);
    assert_eq!(listed(pixels).map(|(_, r)| r.protected), Some(false));
    release(pixels, 0x3000, 1, Kind::Chunk).expect("given back");
    release(objects, 0x1000, 0, Kind::Chunk).expect("given back");
}
