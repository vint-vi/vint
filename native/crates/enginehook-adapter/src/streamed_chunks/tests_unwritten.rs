//! Blocks asked only as a texture's placement (`unwritten`).

use super::unwritten::{self, Slots, slot_of};
use super::*;

#[test]
fn a_block_without_memory_is_booked_counted_and_given_back() {
    let _alone = super::tests::book_alone();
    let size = 0x1F0_0000;
    let base = alloc_nowhere(size).unwrap();
    assert!(gpu::is_token(base), "any access faults");
    assert_eq!(holds(base + 0x100).map(|h| (h.0, h.2)), Some((base, Class::Staging)));
    assert_eq!(gpu_range(base, 16), Err(gpu::NO_CONTENT), "a create that wants content stops by name");
    with_book(|book| {
        let block = book.live.get(&base).unwrap();
        assert!(!block.in_ram(), "no memory is counted");
    });
    assert_eq!(release(base + 0x1_0000, size - 0x1_0000, 1, Kind::Chunk), Err(gpu::TAIL));
    assert_eq!(release(base, size, 0, Kind::Chunk), Err(CLASS_MISMATCH));
    assert_eq!(release(base, size, 1, Kind::Chunk), Ok(Released::Block));
    assert_eq!(holds(base), None);
    assert_eq!(alloc_nowhere(0), Err(ZERO_SIZE));
    assert_eq!(alloc_nowhere(gpu::MAX_CHUNK + 1), Err(gpu::TOO_LARGE));
}

#[test]
fn only_the_asks_of_a_marked_map_have_no_memory() {
    let _alone = super::tests::book_alone();
    let base = unwritten::asking(true, || chunk_alloc(0x2000, 1)) as usize;
    assert!(gpu::is_token(base));
    release(base, 0x2000, 1, Kind::Chunk).unwrap();
    let objects = unwritten::asking(true, || chunk_alloc(0x2000, 0)) as usize;
    assert!(!gpu::is_token(objects), "class A stays memory");
    release(objects, 0x2000, 0, Kind::Chunk).unwrap();
    assert!(!unwritten::asked(), "the statement ends with the map");
}

#[test]
fn a_statement_covers_the_one_slot_taken_under_it() {
    let taken = unwritten::stated(3, || (unwritten::take_statement(), unwritten::take_statement()));
    assert_eq!(taken, Ok((true, false)));
    assert!(!unwritten::take_statement(), "an ordinary ask");
    assert_eq!(unwritten::stated(1, || panic!("object memory")), Err(unwritten::FLAG));
    // Only the low byte of the register is the argument.
    assert_eq!(unwritten::stated(0xABCD_0003, unwritten::take_statement), Ok(true));
    assert_eq!(unwritten::stated(3, || ()), Err(unwritten::NO_SLOT));
}

#[test]
fn a_reused_slot_loses_its_last_purpose() {
    let mut slots = Slots::default();
    slots.taken(5, true);
    assert!(slots.holds(5) && !slots.holds(6));
    slots.taken(5, false);
    assert!(!slots.holds(5), "a CPU-written block in the same slot gets memory");
    assert_eq!(slot_of(0x0012_3405, 0x0012_3400), 5);
    assert_eq!(slot_of(0x1012_3405, 0x0012_3400), 5, "the handle's top bits are no id");
}

#[test]
fn the_rows_name_the_five_asks_and_the_store() {
    let table = enginehook_seam::sitetable::SiteTable::parse(include_str!("../../sites/streamed-chunks.toml")).unwrap();
    let rows: Vec<_> = table.sites.iter().map(|e| install::decode(e).unwrap()).collect();
    let mut asks: Vec<_> = rows.iter().filter(|r| r.form == install::Form::UnwrittenAsk).map(|r| r.rva).collect();
    asks.sort_unstable();
    assert_eq!(asks, [0x25d_d72f, 0x260_8b7e, 0x260_c83b, 0x3a1_4fee, 0x3a1_58a4]);
    let slot = rows.iter().find_map(|r| r.external).unwrap();
    assert_eq!(slot, unwritten::Facts { store_vtable: 0x61C_EA40, first_id_offset: 8 });
    assert!(rows.iter().any(|r| r.stores.cpu.contains(&slot.store_vtable)), "the store's other blocks stay in RAM");
}
