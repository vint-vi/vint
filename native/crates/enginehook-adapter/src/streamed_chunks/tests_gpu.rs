//! GPU chunks behind tokens (`gpu`): booking, the token index, ranges,
//! give-back, refusals and the store placement.

use enginehook_core::resources::Key;

use super::gpu::{self, Placement, Slots};
use super::*;

fn key(index: u32) -> Key {
    Key { index, generation: 1 }
}

/// A booked chunk whose first piece took the buffer `index`.
fn book_gpu(size: usize, index: u32) -> usize {
    let base = alloc_gpu(size).unwrap();
    let source = fill::Source { archive: 1, offset: base as u64 };
    let piece = fill::piece(base, 1, source, &super::tests_fill::Made(index)).unwrap();
    assert_eq!(piece, Some(fill::Piece::Load(key(index), 0)));
    base
}

#[test]
fn every_token_is_non_canonical() {
    for slot in [0u32, 1, (gpu::SLOTS - 1) as u32] {
        let base = gpu::token(slot);
        let top = base >> 47;
        assert!(top != 0 && top != (1 << 17) - 1, "slot {slot}: {base:#x} would be a user or kernel address");
        let last = base + gpu::MAX_CHUNK - 1;
        assert!(gpu::is_token(base) && gpu::is_token(last));
        assert_ne!(last >> 47, 0);
    }
    assert!(!gpu::is_token(0x7FFF_FFFF_0000));
    assert!(!gpu::is_token(gpu::TOKEN_BASE - 1));
    assert!(!gpu::is_token(gpu::token(0) + gpu::SLOTS * gpu::MAX_CHUNK));
}

#[test]
fn a_gpu_chunk_is_booked_behind_a_token() {
    let _alone = super::tests::book_alone();
    let size = 0x2_3456;
    let base = book_gpu(size, 7);
    assert!(gpu::is_token(base));
    let end = base + pages(size) * 0x1000;
    assert_eq!(holds(base), Some((base, end, Class::Staging)), "the heap free sees resource memory");
    assert_eq!(holds(end - 1).map(|h| h.0), Some(base));
    assert_eq!(holds(end), None);
    assert_eq!(gpu_range(base + 0x100, 0x200), Ok(Some((key(7), 0x100))));
    assert_eq!(gpu_range(base + size - 4, 4), Ok(Some((key(7), size as u64 - 4))));
    assert_eq!(gpu_range(base + size - 4, 5), Err(gpu::OUTSIDE), "past the chunk's bytes");
    assert_eq!(gpu_range(0x1000, 16), Ok(None), "no token: not a GPU chunk");
    let (released, give) = with_book(|book| book_release(book, base, size, Class::Staging, Kind::Chunk)).unwrap();
    assert_eq!(released, Released::Block);
    assert_eq!(give, Some(Return::Gpu(key(7), None)), "the buffer goes back to the resource book");
    assert_eq!(holds(base), None);
    assert_eq!(gpu_range(base, 4), Err(gpu::OUTSIDE), "a given-back token names nothing");
}

#[test]
fn a_gpu_chunk_refuses_a_tail_and_a_wrong_class() {
    let _alone = super::tests::book_alone();
    let size = 0x4_0000;
    let base = book_gpu(size, 9);
    let tail = with_book(|book| book_release(book, base + 0x1_0000, size - 0x1_0000, Class::Staging, Kind::Chunk));
    assert_eq!(tail.unwrap_err(), gpu::TAIL);
    let class = with_book(|book| book_release(book, base, size, Class::Objects, Kind::Chunk));
    assert_eq!(class.unwrap_err(), CLASS_MISMATCH);
    assert!(holds(base).is_some(), "a refusal changes nothing");
    with_book(|book| book_release(book, base, size, Class::Staging, Kind::Chunk)).unwrap();
}

#[test]
fn gpu_chunk_refusals_book_nothing() {
    let _alone = super::tests::book_alone();
    assert_eq!(alloc_gpu(0), Err(ZERO_SIZE));
    assert_eq!(alloc_gpu(gpu::MAX_CHUNK + 1), Err(gpu::TOO_LARGE));
}

#[test]
fn slots_are_reused_oldest_first_and_bounded() {
    let mut slots = Slots::default();
    assert_eq!(slots.take(), Ok(0));
    assert_eq!(slots.take(), Ok(1));
    slots.give(0);
    assert_eq!(slots.take(), Ok(2), "a slot never used before a given-back one");
    let mut full = Slots::default();
    for _ in 0..gpu::SLOTS {
        full.take().unwrap();
    }
    assert_eq!(full.take(), Err(gpu::SLOTS_FULL));
    full.give(7);
    full.give(3);
    assert_eq!(full.take(), Ok(7), "the slot given back longest ago");
    assert_eq!(full.take(), Ok(3));
    assert_eq!(full.take(), Err(gpu::SLOTS_FULL));
}

#[test]
fn the_store_decides_the_placement() {
    let base = 0x1_4000_0000;
    let cpu = gpu::Stores { cpu: vec![0x61C_F7C0], facts: vec![0x61C_F8D0] };
    assert_eq!(gpu::placement_of(base + 0x61C_F8D0, base, &cpu), Ok(Placement::Facts));
    assert_eq!(gpu::placement_of(base + 0x61C_F7C0, base, &cpu), Ok(Placement::Cpu));
    assert_eq!(gpu::placement_of(base + 0x61C_E500, base, &cpu), Ok(Placement::Gpu));
    assert_eq!(gpu::placement_of(0, base, &cpu), Err(gpu::STORE_UNKNOWN), "an ask outside the map hook");
    assert_eq!(gpu::with_store(base + 0x61C_F7C0, || gpu::placement_of(base + 0x61C_F7C0, base, &cpu)), Ok(Placement::Cpu));
}

#[test]
fn the_cpu_store_field_parses_or_refuses() {
    assert_eq!(gpu::parse_vtables(""), Some(vec![]));
    assert_eq!(gpu::parse_vtables("0x61cf7c0, 0x61ce500"), Some(vec![0x61C_F7C0, 0x61C_E500]));
    assert_eq!(gpu::parse_vtables("61cf7c0"), None, "hexadecimal with 0x only");
    assert_eq!(gpu::parse_vtables("0x61cf7c0,zz"), None);
}

#[test]
fn the_compiled_table_keeps_the_probed_stores_in_ram() {
    // The module vtables of the stores whose class B the CPU reads in place.
    let table = enginehook_seam::sitetable::SiteTable::parse(include_str!("../../sites/streamed-chunks.toml")).unwrap();
    let rows: Vec<_> = table.sites.iter().map(|e| install::decode(e).unwrap()).collect();
    let map = rows.iter().find(|r| !r.stores.cpu.is_empty()).expect("the map-ask row lists CPU stores");
    assert_eq!(map.stores.cpu, vec![0x61C_ED80, 0x61C_EA40, 0x61C_FC30, 0x630_6520]);
    // The prebuilt acceleration structures.
    assert_eq!(map.stores.facts, vec![0x61C_F8D0, 0x61C_FB10, 0x61C_F9F0]);
    let base = 0x1_4000_0000;
    // Not zeroed on reuse: only stores the reads fill, all kept in RAM.
    assert!(map.loaded_stores.iter().all(|s| map.stores.cpu.contains(s)));
    assert!(gpu::is_listed(base + 0x61C_ED80, base, &map.loaded_stores));
    assert!(!gpu::is_listed(base + 0x61C_EA40, base, &map.loaded_stores), "the engine writes its own allocations, in part");
    assert!(!gpu::is_listed(0, base, &map.loaded_stores), "no store: an ask outside the map hook");
    // The geometry: drawables, fragments and
    // drawable dictionaries, by vtable and by file type.
    for vtable in [0x61C_E820, 0x61C_EB40, 0x61C_E930] {
        assert_eq!(gpu::placement_of(base + vtable, base, &map.stores), Ok(Placement::Gpu), "{vtable:#x}");
    }
    for ty in [0x02, 0x03, 0x04] {
        assert_eq!(map.file_types.placement(ty), Placement::Gpu, "type {ty:#x}");
    }
    assert_eq!(gpu::placement_of(base + 0x61C_F9F0, base, &map.stores), Ok(Placement::Facts), "BvhDwd: a token without memory");
    assert_eq!(gpu::placement_of(base + 0x61C_F7C0, base, &map.stores), Ok(Placement::Gpu));
    assert_eq!(gpu::placement_of(base + 0x61C_ED80, base, &map.stores), Ok(Placement::Cpu), "MapData is a CPU store");
    assert_eq!(gpu::placement_of(base + 0x61C_EA40, base, &map.stores), Ok(Placement::Cpu), "the engine writes its own allocations");
    assert_eq!(gpu::placement_of(base + 0x61C_FC30, base, &map.stores), Ok(Placement::Cpu), "StreamVertex: model vertex buffers");
    assert_eq!(gpu::placement_of(base + 0x630_6520, base, &map.stores), Ok(Placement::Cpu), "PtFx: readers not ruled out");
    // The types whose class B has GPU readers only: textures, SecMotion, FacialTangentSpaceLut,
    // FacialIdentity, ComputeGraphConstants.
    for ty in [0x05, 0x58, 0x65, 0x67, 0x72] {
        assert_eq!(map.file_types.placement(ty), Placement::Gpu, "type {ty:#x} is GPU-only");
    }
}

#[test]
fn the_file_type_field_parses_or_refuses() {
    assert_eq!(gpu::parse_file_types(""), Some(vec![]));
    assert_eq!(gpu::parse_file_types("0x49, 0x0f"), Some(vec![0x49, 0x0F]));
    assert_eq!(gpu::parse_file_types("0x100"), None, "a file type is one byte");
    assert_eq!(gpu::parse_file_types("0xff"), None, "0xFF is no type");
    assert_eq!(gpu::parse_file_types("49"), None);
}

#[test]
fn a_store_listed_by_only_one_of_vtable_and_file_type_stops_by_name() {
    let table = enginehook_seam::sitetable::SiteTable::parse(include_str!("../../sites/streamed-chunks.toml")).unwrap();
    let rows: Vec<_> = table.sites.iter().map(|e| install::decode(e).unwrap()).collect();
    let map = rows.iter().find(|r| !r.stores.cpu.is_empty()).unwrap();
    assert_eq!(map.file_types, gpu::FileTypes { offset: 0x30, cpu: vec![0x49, 0x12, 0x48], facts: vec![0x0F, 0x11, 0x10] });
    let (base, vt, ty) = (0x1_4000_0000, &map.stores, &map.file_types);
    // Both lists agree: a CPU store, a GPU store, a GPU store with no type.
    assert_eq!(gpu::file_type_agrees(base + 0x61C_ED80, 0x49, base, vt, ty), Ok(()), "MapData: CPU in both lists");
    assert_eq!(gpu::file_type_agrees(base + 0x61C_ED80, 0x4A, base, vt, ty), Err(gpu::STORE_FILE_TYPE), "MapData by vtable only");
    assert_eq!(gpu::file_type_agrees(base + 0x61C_E930, 0x04, base, vt, ty), Ok(()), "DwdStore: GPU in both lists");
    assert_eq!(gpu::file_type_agrees(base + 0x61C_EB40, 0x03, base, vt, ty), Ok(()));
    assert_eq!(gpu::file_type_agrees(base + 0x61C_F7C0, 0x05, base, vt, ty), Ok(()));
    assert_eq!(gpu::file_type_agrees(base + 0x61C_F7C0, 0xFF, base, vt, ty), Ok(()));
    assert_eq!(gpu::file_type_agrees(base + 0x61C_EA40, 0xFF, base, vt, ty), Ok(()), "ExternalAllocations: CPU, no file type");
    assert_eq!(gpu::file_type_agrees(base + 0x61C_F8D0, 0x0F, base, vt, ty), Ok(()), "packed structures in both lists");
    // One list names the store, the other does not, or another one does.
    assert_eq!(gpu::file_type_agrees(base + 0x61C_F8D0, 0x02, base, vt, ty), Err(gpu::STORE_FILE_TYPE));
    assert_eq!(gpu::file_type_agrees(base + 0x61C_E820, 0x0F, base, vt, ty), Err(gpu::STORE_FILE_TYPE));
    assert_eq!(gpu::file_type_agrees(base + 0x61C_E820, 0x49, base, vt, ty), Err(gpu::STORE_FILE_TYPE));
    assert_eq!(gpu::file_type_agrees(base + 0x61C_F7C0, 0x12, base, vt, ty), Err(gpu::STORE_FILE_TYPE));
    assert_eq!(gpu::file_type_agrees(base + 0x61C_F7C0, 0x102, base, vt, ty), Ok(()), "a type past a byte is listed nowhere");
}

#[test]
fn a_placed_dictionary_gives_back_its_gpu_chunks() {
    let _alone = super::tests::book_alone();
    let size = 0x3_0000;
    let base = book_gpu(size, 11);
    let mut map = super::page_count::Map::default();
    map.count_a = 1;
    map.count_b = 1;
    map.entries[1] = super::page_count::Entry { base, size };
    let plan = placed::decode(&map).unwrap();
    let done = placed::release(&plan, placed::TXD_STORE).unwrap();
    assert_eq!((done.gpu, done.released), (1, 0), "no RAM behind a token");
    assert_eq!(done.buffers, [Some(key(11)), None, None, None], "the buffer the textures were detiled from");
    assert!(holds(base).is_some(), "still booked until the engine's give-back");
    assert_eq!(gpu_range(base, 4), Err(gpu::NO_CONTENT));
    assert_eq!(placed::release(&plan, placed::TXD_STORE).unwrap_err().name(), "streamed-chunks-b-released-twice");
    let (_, give) = with_book(|book| book_release(book, base, size, Class::Staging, Kind::Chunk)).unwrap();
    assert_eq!(give, None, "nothing is left to give back");
}

/// The resource constructor's page-map entry of one chunk:
/// `address | size code`.
fn page_map_pack(address: usize, size: u64) -> u64 {
    let code = if size.wrapping_sub(0xF001) <= 0xFFFF_FFFF_FFFE_FFFF { ((size + 0xFFFF) >> 16) | 1 << 63 } else { (size & 0xFFF0) << 44 };
    address as u64 | code
}

/// The store's map query unpacking it: `(address, size)`.
fn page_map_unpack(entry: u64) -> (usize, u64) {
    if (entry as i64) < 0 {
        ((entry & 0x7FFF_FFFF_FFFF_0000) as usize, u64::from((entry as u32) << 16))
    } else {
        ((entry & 0xFFFF_FFFF_FFF0) as usize, (entry >> 44) & 0xFFF0)
    }
}

#[test]
fn a_token_survives_the_resource_page_map() {
    for slot in [0u32, 1, 0xD4, (gpu::SLOTS - 1) as u32] {
        let base = gpu::token(slot);
        // Small chunks keep 16-byte sizes; large ones whole 64 KiB units.
        for (size, unpacked) in [(16u64, 16u64), (7840, 7840), (0xF000, 0xF000), (0xF001, 0x1_0000), (0x10_0000, 0x10_0000), (gpu::MAX_CHUNK as u64 - 0x1_0000, gpu::MAX_CHUNK as u64 - 0x1_0000)] {
            let (address, back) = page_map_unpack(page_map_pack(base, size));
            assert_eq!(address, base, "slot {slot} size {size:#x}: the give-back names the token");
            assert_eq!(back, unpacked, "slot {slot} size {size:#x}");
        }
    }
}

#[test]
fn a_bit_62_token_lost_its_tag_in_the_page_map() {
    // The live stop (`base=0xd400000000 size=7840 class=1`): the earlier
    // token space came back from a small chunk's entry as `slot << 32`.
    let old = 0x4000_0000_0000_0000usize + (0xD4 << 32);
    assert_eq!(page_map_unpack(page_map_pack(old, 7840)), (0xD4_0000_0000, 7840));
}

#[test]
fn a_give_back_of_a_truncated_token_is_unknown() {
    let _alone = super::tests::book_alone();
    let size = 7840;
    let base = book_gpu(size, 11);
    let refused = with_book(|book| book_release(book, 0xD4_0000_0000, size, Class::Staging, Kind::Chunk));
    assert_eq!(refused, Err(UNKNOWN_BASE), "an address no ask handed out is a named stop");
    assert_eq!(gpu_range(base, 4), Ok(Some((key(11), 0))), "the live chunk is untouched");
    let (released, _) = with_book(|book| book_release(book, base, size, Class::Staging, Kind::Chunk)).unwrap();
    assert_eq!(released, Released::Block);
}

#[test]
fn a_page_map_mask_that_clears_a_token_bit_is_refused() {
    assert_eq!(gpu::fits_page_map(0xFFFF_FFFF_FFF0), Ok(()));
    assert_eq!(gpu::fits_page_map(0x7FFF_FFFF_FFFF_0000), Ok(()));
    assert_eq!(gpu::fits_page_map(0x7FFF_FFFF_FFF0), Err(gpu::OUTSIDE_PAGE_MAP), "47 address bits drop the token's bit 47");
    assert_eq!(gpu::fits_page_map(0xFFFF_FFFF_0000), Ok(()), "token bases are 256 MiB aligned");
    assert_eq!(gpu::fits_page_map(0xFFFF_0000_0000_0000), Err(gpu::OUTSIDE_PAGE_MAP));
}

/// A chunk given back while its views live frees its token at once; the old
/// buffer stays in the `ResourceBook` under the old key only
/// (`enginehook-core` `tests_views_release.rs`). A new chunk on the same token
/// answers its own key, never the old one, and the token answers nothing in
/// between.
#[test]
fn a_reused_token_names_the_new_chunk_only() {
    let _alone = super::tests::book_alone();
    let size = 0xD_0000;
    let base = book_gpu(size, 41);
    let (released, give) = with_book(|book| book_release(book, base, size, Class::Staging, Kind::Chunk)).unwrap();
    assert_eq!((released, give), (Released::Block, Some(Return::Gpu(key(41), None))));
    // Other tests share the book: take chunks until the token comes back.
    let mut taken = Vec::new();
    while taken.last() != Some(&base) && taken.len() < 256 {
        taken.push(book_gpu(size, 42));
    }
    if taken.last() == Some(&base) {
        assert_eq!(gpu_range(base + 0x100, 4), Ok(Some((key(42), 0x100))));
    }
    for base in taken {
        let (_, give) = with_book(|book| book_release(book, base, size, Class::Staging, Kind::Chunk)).unwrap();
        assert_eq!(give, Some(Return::Gpu(key(42), None)));
    }
}

/// A chunk of prebuilt acceleration structures: a token with no buffer, which
/// names itself to the piece reads and nothing to a create.
#[test]
fn a_facts_chunk_has_no_memory_and_gives_nothing_back() {
    let _alone = super::tests::book_alone();
    let size = 0x9000;
    let base = alloc_facts(size).unwrap();
    assert!(gpu::is_token(base) && holds(base + 0x8FFF).is_some());
    let source = fill::Source { archive: 1, offset: 0x40 };
    assert_eq!(fill::piece(base + 0x100, 0x200, source, &super::tests_fill::NoBuffer), Ok(Some(fill::Piece::Facts(base, 0x100))));
    assert_eq!(fill::piece(base + 0x8000, 0x1001, source, &super::tests_fill::NoBuffer), Err(gpu::OUTSIDE));
    assert_eq!(gpu_range(base, 4), Err(gpu::NO_CONTENT), "no create copies from it");
    let (released, give) = with_book(|book| book_release(book, base, size, Class::Staging, Kind::Chunk)).unwrap();
    assert_eq!((released, give), (Released::Block, None));
    assert!(holds(base).is_none());
    assert_eq!(alloc_facts(0), Err(ZERO_SIZE));
}
