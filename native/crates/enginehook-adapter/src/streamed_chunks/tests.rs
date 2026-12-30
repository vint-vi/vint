use std::ffi::c_void;

use enginehook_seam::sitetable::SiteTable;
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree,
};

use super::install::{Form, decode, shape};
use super::*;

const ROWS: &str = include_str!("../../sites/streamed-chunks.toml");

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

#[test]
fn the_class_byte_decodes_to_objects_or_staging() {
    assert_eq!(Class::decode(0), Ok(Class::Objects));
    assert_eq!(Class::decode(1), Ok(Class::Staging));
    // `setnb dl` leaves the upper bytes of edx as they were: only dl counts.
    assert_eq!(Class::decode(0xABCD_0001), Ok(Class::Staging));
    assert_eq!(
        Class::decode(2).unwrap_err().name(),
        "streamed-chunks-unexpected-class"
    );
}

#[test]
fn every_bad_shape_is_a_named_refusal_and_books_nothing() {
    let name = |r: Result<*mut c_void, Refusal>| r.expect_err("a refusal").name();
    assert_eq!(
        name(alloc(0x2000, 7, Kind::Chunk)),
        "streamed-chunks-unexpected-class"
    );
    assert_eq!(name(alloc(0, 0, Kind::Chunk)), "streamed-chunks-zero-size");
    assert_eq!(
        name(alloc(0x2000, 1, Kind::SlabBlock)),
        "streamed-chunks-slab-block-size"
    );
    assert_eq!(
        release(0x1234_0000, 0x2000, 0, Kind::Chunk)
            .unwrap_err()
            .name(),
        "streamed-chunks-unknown-base"
    );
}

/// The book and its token slots are of the whole process: a test that books
/// blocks holds this, or another one's change its totals and reuse its tokens.
pub(crate) fn book_alone() -> std::sync::MutexGuard<'static, ()> {
    static ALONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ALONE.lock().unwrap_or_else(|failed| failed.into_inner())
}

/// Takes a GPU chunk out of the book; its buffer stays the test's.
pub(crate) fn forget_gpu_chunk(base: usize, size: usize) {
    with_book(|book| book_release(book, base, size, Class::Staging, Kind::Chunk)).unwrap();
}

/// The whole lifetime in one test: the book is process-global.
#[test]
fn blocks_are_writable_booked_by_class_and_given_back_exactly() {
    let _alone = book_alone();
    let (a0, b0) = booked_bytes();
    let objects = alloc(0x3_0000, 0, Kind::Chunk).expect("class A chunk") as usize;
    let staging = alloc(0x1_2345, 1, Kind::Chunk).expect("class B chunk") as usize;
    let slab = alloc(SLAB_BLOCK, 1, Kind::SlabBlock).expect("slab block") as usize;
    assert_eq!(
        slab % SLAB_BLOCK,
        0,
        "the slab keys its blocks by 4 KiB base"
    );
    assert_eq!(booked_bytes(), (a0 + 0x3_0000, b0 + 0x1_2345 + SLAB_BLOCK));
    assert!(generation(staging).unwrap() > generation(objects).unwrap());
    // SAFETY: committed read-write blocks of at least these sizes.
    unsafe {
        (objects as *mut u8).add(0x2_FFFF).write(1);
        (staging as *mut u8).add(0x1_2344).write(2);
        (slab as *mut u8).add(0xFFF).write(3);
    }
    // A give-back must name the block as it was asked.
    assert_eq!(
        release(staging, 0x1_3346, 1, Kind::Chunk)
            .unwrap_err()
            .name(),
        "streamed-chunks-size-mismatch"
    );
    assert_eq!(
        release(staging, 0x1_2345, 0, Kind::Chunk)
            .unwrap_err()
            .name(),
        "streamed-chunks-class-mismatch"
    );
    assert_eq!(
        release(slab, SLAB_BLOCK, 1, Kind::Chunk)
            .unwrap_err()
            .name(),
        "streamed-chunks-kind-mismatch"
    );
    release(objects, 0x3_0000, 0, Kind::Chunk).expect("released");
    // A size below the page is the same block (the engine's field moves by bytes).
    release(staging, 0x1_2338, 1, Kind::Chunk).expect("released");
    release(slab, SLAB_BLOCK, 1, Kind::SlabBlock).expect("released");
    a_tail_cut_by_the_completion_comes_back_before_its_head();
    a_heap_free_in_a_live_block_is_a_no_op_and_outside_is_not_held();
    a_heap_free_of_a_chunk_base_is_a_no_op_the_end_of_the_one_below_is_not();
    a_page_count_map_gives_back_the_pages_past_the_count_and_the_moved_chunk();
    super::tests_placed::a_placed_dictionary_gives_back_its_class_b_chunks_and_keeps_slab_ones();
    #[cfg(feature = "chunk-probe")]
    super::tests_probe::a_placed_chunk_is_listed_inaccessible_until_its_give_back();
    #[cfg(feature = "chunk-probe-continue")]
    super::tests_probe::the_continue_build_resumes_a_reader_with_the_chunk_bytes();
    assert_eq!(booked_bytes(), (a0, b0));
    // Twice is a stale base.
    assert_eq!(
        release(slab, SLAB_BLOCK, 1, Kind::SlabBlock)
            .unwrap_err()
            .name(),
        "streamed-chunks-unknown-base"
    );
}

/// The streamer's completion cuts a chunk: the tail (kept bytes .. page end)
/// comes back first, then the head with the kept size. Part of the lifetime
/// test: the book is process-global.
fn a_tail_cut_by_the_completion_comes_back_before_its_head() {
    let chunk = alloc(0xC800, 0, Kind::Chunk).expect("class A chunk") as usize;
    let other = alloc(0x2000, 1, Kind::Chunk).expect("class B chunk") as usize;
    let kept = 0x6000;
    let tail = chunk + kept;
    // Not ending at the chunk's last page, other class, other kind: named stops.
    assert_eq!(
        release(tail, 0x6000, 0, Kind::Chunk).unwrap_err().name(),
        "streamed-chunks-inner-not-tail"
    );
    assert_eq!(
        release(tail, 0x7000, 1, Kind::Chunk).unwrap_err().name(),
        "streamed-chunks-class-mismatch"
    );
    assert_eq!(
        release(tail, 0x7000, 0, Kind::SlabBlock)
            .unwrap_err()
            .name(),
        "streamed-chunks-kind-mismatch"
    );
    assert_eq!(release(tail, 0x7000, 0, Kind::Chunk), Ok(Released::Tail));
    assert_eq!(booked(chunk).0, kept as u64);
    // SAFETY: the head's pages stay committed.
    unsafe { (chunk as *mut u8).add(kept - 1).write(1) };
    // The tail is gone: a second give-back of it is a stale base.
    assert_eq!(
        release(tail, 0x7000, 0, Kind::Chunk).unwrap_err().name(),
        "streamed-chunks-unknown-base"
    );
    // An unaligned cut keeps the shared page committed.
    assert_eq!(
        release(chunk + 0x5800, 0x800, 0, Kind::Chunk),
        Ok(Released::Tail)
    );
    // SAFETY: the page shared by head and tail is still committed.
    unsafe { (chunk as *mut u8).add(0x57FF).write(2) };
    assert_eq!(release(chunk, 0x5800, 0, Kind::Chunk), Ok(Released::Block));
    assert_eq!(generation(chunk), None);
    release(other, 0x2000, 1, Kind::Chunk).expect("released");
}

#[test]
fn the_rows_decode_to_the_expected_forms() {
    let table = table();
    assert!(table.image.is_known());
    let rows: Vec<_> = table
        .sites
        .iter()
        .map(|row| decode(row).expect("decodes"))
        .collect();
    shape(&rows).expect("the shape");
    let count = |form| rows.iter().filter(|row| row.form == form).count();
    assert_eq!(count(Form::ChunkAlloc), 2);
    assert_eq!(count(Form::SlabAlloc), 1);
    assert_eq!(count(Form::ChunkFree), 2);
    assert_eq!(count(Form::SlabFree), 1);
    assert_eq!(count(Form::PageCountMap), 1);
    assert_eq!(count(Form::HeapFreeUnowned), 1);
    assert_eq!(count(Form::TexturesPlaced), 1);
    let masks: Vec<_> = rows.iter().filter(|row| row.form == Form::PageMapMask).map(|row| (row.rva, row.mask)).collect();
    assert_eq!(masks, [(0x10855c, 0x7FFF_FFFF_FFFF_0000), (0x108566, 0xFFFF_FFFF_FFF0)]);
    for (_, mask) in masks {
        assert_eq!(gpu::fits_page_map(mask), Ok(()), "every token passes the unpack whole");
    }
    let heap = rows
        .iter()
        .find(|row| row.form == Form::HeapFreeUnowned)
        .unwrap();
    assert_eq!((heap.rva, heap.resume), (0x3bea, 0x3bf5));
}

#[test]
fn the_heap_free_stub_runs_the_window_then_the_hook_and_resumes() {
    let stub = super::install::heap_free_stub(0x1111, 0x2222, 0x3333);
    assert_eq!(
        &stub[..5],
        &[0x48, 0x8D, 0x4C, 0x24, 0x20],
        "lea rcx,[rsp+20h]"
    );
    let slot = |at: usize, len: usize| {
        let disp = i32::from_le_bytes(stub[at + 2..at + 6].try_into().unwrap());
        let slot = (at + len) as isize + disp as isize;
        u64::from_le_bytes(stub[slot as usize..slot as usize + 8].try_into().unwrap())
    };
    assert_eq!(&stub[5..7], &[0xFF, 0x15]);
    assert_eq!(slot(5, 6), 0x1111, "call [release]");
    assert_eq!(
        &stub[11..19],
        &[0x48, 0x89, 0xF1, 0x48, 0x8D, 0x54, 0x24, 0x48],
        "lea rdx,[rsp+48h]"
    );
    assert_eq!(&stub[19..21], &[0xFF, 0x15]);
    assert_eq!(slot(19, 6), 0x2222, "call [hook]");
    assert_eq!(&stub[25..27], &[0xFF, 0x25]);
    assert_eq!(slot(25, 6), 0x3333, "jmp [resume]");
}

/// Part of the lifetime test: the book is process-global.
fn a_heap_free_in_a_live_block_is_a_no_op_and_outside_is_not_held() {
    let base = alloc(0x3000, 0, Kind::Chunk).expect("booked") as usize;
    assert!(holds(base + 0x60).is_some(), "inside the block");
    // The hook returns for a held pointer (a refused one would stop).
    heap_free_unowned(base + 0x60, std::ptr::null());
    release(base, 0x3000, 0, Kind::Chunk).expect("released");
    assert!(holds(base + 0x60).is_none(), "released");
}

/// The generic `atArray` reset freed `0x1881d830000`, the end of a
/// 0x20000-byte chunk at `0x1881d810000`: the base of the next 64 KiB
/// allocation. An array whose storage starts a chunk frees that chunk's base;
/// the console's range test is `base <= pointer`, so a block's own base is
/// resource memory too. Part of the lifetime test: the book is process-global.
fn a_heap_free_of_a_chunk_base_is_a_no_op_the_end_of_the_one_below_is_not() {
    let below = alloc(0x2_0000, 0, Kind::Chunk).expect("booked") as usize;
    let next = alloc(0x1_0000, 0, Kind::Chunk).expect("booked") as usize;
    assert_eq!(
        holds(next).map(|(base, _, _)| base),
        Some(next),
        "a block's base is held"
    );
    heap_free_unowned(next, std::ptr::null());
    assert_eq!(
        holds(below + 0x1_FFFF).map(|(base, _, _)| base),
        Some(below),
        "the last byte"
    );
    // One past the end belongs to the block below only if nothing else is there.
    assert_ne!(
        holds(below + 0x2_0000).map(|(base, _, _)| base),
        Some(below),
        "the end is not the block below"
    );
    assert_eq!(release(next, 0x1_0000, 0, Kind::Chunk), Ok(Released::Block));
    assert!(holds(next).is_none(), "given back");
    release(below, 0x2_0000, 0, Kind::Chunk).expect("released");
}

#[test]
fn a_row_on_the_wrong_seam_or_form_is_refused() {
    // A call row named as the jump form.
    let bad = ROWS.replacen(
        "form = \"slab-block-free\"",
        "form = \"page-count-map-release\"",
        1,
    );
    let table = SiteTable::parse(&bad).expect("parses");
    let refused = table
        .sites
        .iter()
        .filter(|entry| decode(entry).is_err())
        .count();
    assert_eq!(refused, 1);
    // A row of another seam.
    let bad = ROWS.replacen(
        "seam = \"create/streamed-resource-chunks\"",
        "seam = \"create/fxdb-file-buffer\"",
        1,
    );
    let table = SiteTable::parse(&bad).expect("parses");
    let refused = table
        .sites
        .iter()
        .filter(|entry| decode(entry).is_err())
        .count();
    assert_eq!(refused, 1);
}

/// A committed buffer standing in for the loaded image, with the rows'
/// bytes written at their RVAs.
struct FakeImage {
    base: usize,
    len: usize,
}

impl FakeImage {
    fn new(table: &SiteTable) -> FakeImage {
        let len = 0x0600_0000;
        // SAFETY: a fresh read-write allocation of `len` bytes.
        let base = unsafe {
            VirtualAlloc(
                std::ptr::null(),
                len,
                MEM_RESERVE | MEM_COMMIT,
                PAGE_READWRITE,
            )
        } as usize;
        assert_ne!(base, 0);
        for row in &table.sites {
            let at = base + row.rva.unwrap() as usize;
            // SAFETY: inside the allocation.
            unsafe {
                std::ptr::copy_nonoverlapping(row.bytes.as_ptr(), at as *mut u8, row.bytes.len())
            };
        }
        FakeImage { base, len }
    }

    fn bytes(&self) -> &[u8] {
        // SAFETY: the committed allocation.
        unsafe { std::slice::from_raw_parts(self.base as *const u8, self.len) }
    }
}

impl Drop for FakeImage {
    fn drop(&mut self) {
        // SAFETY: the allocation made in `new`.
        unsafe { VirtualFree(self.base as *mut c_void, 0, MEM_RELEASE) };
    }
}

#[test]
fn a_byte_mismatch_or_another_image_refuses_and_patches_nothing() {
    let table = table();
    let image = FakeImage::new(&table);
    let mut other = table.image.clone();
    other.blake3 = "0".repeat(64);
    assert_eq!(
        install_table(&table, image.base, &other)
            .unwrap_err()
            .name(),
        "streamed-chunks-image-mismatch"
    );
    let last = table.sites.last().unwrap();
    // SAFETY: inside the allocation.
    unsafe { ((image.base + last.rva.unwrap() as usize + 3) as *mut u8).write(0x77) };
    let before = image.bytes().to_vec();
    assert_eq!(
        install_table(&table, image.base, &table.image)
            .unwrap_err()
            .name(),
        "streamed-chunks-site-bytes"
    );
    assert_eq!(image.bytes(), &before[..], "no site was patched");
}

#[test]
fn install_patches_every_site_and_leaves_the_rest() {
    let table = table();
    let image = FakeImage::new(&table);
    let before = image.bytes().to_vec();
    install_table(&table, image.base, &table.image).expect("installed");
    let after = image.bytes();
    let mut touched = 0;
    for row in &table.sites {
        let rva = row.rva.unwrap() as usize;
        let new = &after[rva..rva + row.bytes.len()];
        if decode(row).unwrap().form == Form::PageMapMask {
            assert_eq!(new, &row.bytes[..], "{} is a fact: never patched", row.name);
            continue;
        }
        assert_ne!(new, &row.bytes[..], "{} was patched", row.name);
        if row.bytes.len() == 5 {
            assert_eq!(
                new[0], row.bytes[0],
                "{} keeps its call/jump opcode",
                row.name
            );
        } else {
            assert_eq!(new[0], 0xE9, "{} jumps to its stub", row.name);
        }
        touched += row.bytes.len();
    }
    let changed = before.iter().zip(after).filter(|(a, b)| a != b).count();
    assert!(changed <= touched, "only the rows' bytes changed");
}

/// Header, then `{source, destination, size}` entries.
pub(super) fn map_bytes(count_a: u8, count_b: u8, pages: u16, entries: &[(usize, usize)]) -> Vec<u8> {
    let mut bytes = vec![0u8; 0x10];
    bytes[0] = count_a;
    bytes[1] = count_b;
    bytes[2..4].copy_from_slice(&pages.to_le_bytes());
    for &(base, size) in entries {
        bytes.extend_from_slice(&0u64.to_le_bytes());
        bytes.extend_from_slice(&(base as u64).to_le_bytes());
        bytes.extend_from_slice(&(size as u64).to_le_bytes());
    }
    bytes
}

#[test]
fn a_page_count_map_decodes_to_a_cut_and_the_chunks_before_it() {
    use page_count::{Entry, Map, decode};
    let header = |b: &[u8]| [b[0], b[1], b[2], b[3]];
    // The live shape: one class-A chunk of 60..64 KiB, 15 pages kept.
    let bytes = map_bytes(1, 0, 15, &[(0x7000_0000, 0xF800)]);
    assert_eq!(Map::extent(header(&bytes)), bytes.len());
    let map = Map::read(&bytes);
    assert_eq!((map.count_a, map.count_b, map.pages), (1, 0, 15));
    let plan = decode(&map).expect("the live shape");
    assert_eq!(
        (plan.cut, plan.keep, plan.whole_count),
        (
            Entry {
                base: 0x7000_0000,
                size: 0xF800
            },
            0xF000,
            0
        )
    );
    // Chunk 1 moved whole before the cut chunk 0.
    let map = Map::read(&map_bytes(
        2,
        0,
        3,
        &[(0x7100_0000, 0x2_0000), (0x7000_0000, 0x1_0000)],
    ));
    let plan = decode(&map).expect("two class-A entries");
    assert_eq!(
        plan.whole[..plan.whole_count],
        [Entry {
            base: 0x7100_0000,
            size: 0x2_0000
        }]
    );
    assert_eq!((plan.cut.base, plan.keep), (0x7000_0000, 0x3000));
    // Every shape the producer does not write is refused by name.
    let refused = |a, b, pages, entries: &[(usize, usize)]| {
        decode(&Map::read(&map_bytes(a, b, pages, entries)))
            .unwrap_err()
            .name()
    };
    let shape = "streamed-chunks-page-count-map-shape";
    assert_eq!(
        refused(1, 1, 15, &[(0x7000_0000, 0xF800), (0x7200_0000, 0x1000)]),
        shape
    );
    assert_eq!(
        refused(3, 0, 15, &[(1, 1), (2, 2), (0x7000_0000, 0xF800)]),
        shape
    );
    assert_eq!(refused(1, 0, 16, &[(0x7000_0000, 0x1_0000)]), shape);
    assert_eq!(
        refused(1, 0, 1, &[(0x7000_0000, 0x2_0000)]),
        shape,
        "past one 64 KiB block"
    );
    assert_eq!(
        refused(1, 0, 1, &[(0x7000_0000, 0xF000)]),
        shape,
        "a small-page chunk"
    );
    assert_eq!(refused(1, 0, 1, &[(0, 0xF800)]), shape);
    assert_eq!(
        refused(2, 0, 1, &[(0, 0x1000), (0x7000_0000, 0xF800)]),
        shape
    );
    assert_eq!(
        refused(1, 0, 0, &[(0x7000_0000, 0xF800)]),
        shape,
        "no page count"
    );
    // The smallest whole-block chunk still has its last page cut.
    let plan = decode(&Map::read(&map_bytes(1, 0, 15, &[(0x7000_0000, 0xF001)]))).expect("shape");
    assert_eq!(plan.keep, 0xF000);
    // A count above the 4 entries reads only 4.
    let many = map_bytes(200, 100, 1, &[(1, 1); 4]);
    assert_eq!(Map::extent(header(&many)), many.len());
}

/// The cut of a 60..64 KiB chunk by page count, with chunk 1 moved whole:
/// the pages past the count and chunk 1 go back, the head stays until its
/// own give-back. Part of the lifetime test: the book is process-global.
fn a_page_count_map_gives_back_the_pages_past_the_count_and_the_moved_chunk() {
    use page_count::{Map, decode, release as release_map};
    let head = alloc(0xF800, 0, Kind::Chunk).expect("class A chunk") as usize;
    let moved = alloc(0x2_0000, 0, Kind::Chunk).expect("class A chunk") as usize;
    let staging = alloc(0x1000, 1, Kind::Chunk).expect("class B chunk") as usize;
    // Wrong owner first: nothing goes back.
    let plan = |entries: &[(usize, usize)]| {
        decode(&Map::read(&map_bytes(2, 0, 15, entries))).expect("shape")
    };
    let stale = plan(&[(head + 0x1000, 0x1000), (head, 0xF800)]);
    assert_eq!(
        release_map(&stale).unwrap_err().name(),
        "streamed-chunks-unknown-base"
    );
    let wrong_class = plan(&[(staging, 0x1000), (head, 0xF800)]);
    assert_eq!(
        release_map(&wrong_class).unwrap_err().name(),
        "streamed-chunks-class-mismatch"
    );
    let wrong_size = plan(&[(moved, 0x1000), (head, 0xF800)]);
    assert_eq!(
        release_map(&wrong_size).unwrap_err().name(),
        "streamed-chunks-size-mismatch"
    );
    assert_eq!(booked(head).0, 0xF800, "a refused map changes nothing");
    assert!(generation(moved).is_some());

    release_map(&plan(&[(moved, 0x2_0000), (head, 0xF800)])).expect("released");
    assert_eq!(generation(moved), None, "the moved chunk is released whole");
    assert_eq!(booked(head).0, 0xF000, "the head keeps the counted pages");
    // SAFETY: the kept pages stay committed.
    unsafe { (head as *mut u8).add(0xEFFF).write(1) };
    // The head's own give-back (kept bytes, same pages) releases the allocation.
    assert_eq!(release(head, 0xF000, 0, Kind::Chunk), Ok(Released::Block));
    release(staging, 0x1000, 1, Kind::Chunk).expect("released");
}

#[test]
fn a_class_is_exact_to_64_kib_then_64_kib_steps_to_4_mib() {
    use memory::class_pages;
    assert_eq!(class_pages(1), 1);
    assert_eq!(class_pages(16), 16);
    assert_eq!(class_pages(17), 32);
    assert_eq!(class_pages(1000), 1008);
    assert_eq!(class_pages(1024), 1024);
    assert_eq!(class_pages(1025), 1025, "past 4 MiB: exact, never reused");
}

/// A whole block given back is the next block of its class, zeroed over the
/// ask; a block past the largest class goes back to the OS. Runs on its own
/// cache: the process one is shared by every test that allocates a chunk.
#[test]
fn a_whole_block_is_reused_zeroed_and_a_large_one_is_released() {
    let pool = memory::isolated::Pool::new();
    let (base, class) = pool.take(1000).expect("block");
    assert_eq!((base % 0x1_0000, class), (0, 1008));
    // SAFETY: committed read-write pages of this block.
    unsafe { std::ptr::write_bytes(base as *mut u8, 0xAB, class * memory::PAGE) };
    pool.give(base, class, true).expect("kept");
    let (again, _) = pool.take(1000).expect("block");
    assert_eq!(again, base, "the cached block of the class is reused");
    // SAFETY: as above.
    let bytes = unsafe { std::slice::from_raw_parts(again as *const u8, 1000 * memory::PAGE) };
    assert!(bytes.iter().all(|&b| b == 0), "the ask's pages read as zero");
    pool.give(again, class, false).expect("released to the OS");
    let (large, pages) = pool.take(1100).expect("block");
    assert_eq!(pages, 1100);
    let cached = pool.cached_bytes();
    pool.give(large, pages, true).expect("released to the OS");
    assert!(pool.cached_bytes() <= cached, "a block past the largest class is never kept");
}

/// A reused block of at most `REUSED_AS_IS_PAGES` pages keeps its last
/// holder's bytes (the console arena's small arm does not fill either); the
/// next class up is zeroed. Runs on its own cache.
#[test]
fn a_small_reused_block_is_not_zeroed_and_a_larger_one_is() {
    let pool = memory::isolated::Pool::new();
    assert_eq!(memory::REUSED_AS_IS_PAGES, 15);
    for (pages, zeroed) in [(13, false), (16, true)] {
        let (base, class) = pool.take(pages).expect("block");
        assert_eq!(class, pages);
        // SAFETY: committed read-write pages of this block.
        unsafe { std::ptr::write_bytes(base as *mut u8, 0xAB, class * memory::PAGE) };
        pool.give(base, class, true).expect("kept");
        let (again, _) = pool.take(pages).expect("block");
        assert_eq!(again, base, "the cached block of the class is reused");
        {
            // SAFETY: as above.
            let bytes = unsafe { std::slice::from_raw_parts(again as *const u8, pages * memory::PAGE) };
            let expected = if zeroed { 0 } else { 0xAB };
            assert!(bytes.iter().all(|&b| b == expected), "{pages} pages: zeroed={zeroed}");
        }
        pool.give(again, class, false).expect("released to the OS");
    }
}

/// A reused block that reads write whole is zeroed only past the bytes asked,
/// to the end of the ask's last page: a size inside a page, one that ends on
/// a page, and one byte into a new page.
#[test]
fn a_reused_block_that_is_loaded_whole_is_zeroed_only_past_its_bytes() {
    const PAGES: usize = 32;
    for size in [31 * memory::PAGE + 0x730, PAGES * memory::PAGE, 31 * memory::PAGE + 1] {
        let pool = memory::isolated::Pool::new();
        let (base, class) = pool.take(PAGES).expect("block");
        // SAFETY: committed read-write pages of this block.
        unsafe { std::ptr::write_bytes(base as *mut u8, 0xAB, class * memory::PAGE) };
        pool.give(base, class, true).expect("kept");
        let (again, _) = pool.take_loaded(size).expect("block");
        assert_eq!(again, base, "the cached block of the class is reused");
        {
            // SAFETY: as above.
            let bytes = unsafe { std::slice::from_raw_parts(again as *const u8, PAGES * memory::PAGE) };
            assert!(bytes[..size].iter().all(|&b| b == 0xAB), "{size:#x}: the bytes the reads write are left");
            assert!(bytes[size..].iter().all(|&b| b == 0), "{size:#x}: the rest of the last page is zero");
        }
        pool.give(again, class, false).expect("released to the OS");
    }
}

#[test]
fn a_give_back_waits_for_the_pages_of_its_block_on_their_way_back() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static GIVEN: AtomicBool = AtomicBool::new(false);
    let chunk = alloc(0x4000, 0, Kind::Chunk).expect("class A chunk") as usize;
    // As a cut leaves the book: the last page written off, the base marked.
    with_book(|book| {
        book.live.get_mut(&chunk).expect("booked").whole = false;
        book.leaving.push(chunk);
    });
    let giver = std::thread::spawn(move || {
        let released = release(chunk, 0x4000, 0, Kind::Chunk);
        GIVEN.store(true, Ordering::Release);
        released
    });
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert!(!GIVEN.load(Ordering::Acquire), "the give-back waits");
    assert!(generation(chunk).is_some(), "the block stays booked: its range is still this seam's");
    // The book is free meanwhile: another chunk is asked and given back.
    let other = alloc(0x2000, 0, Kind::Chunk).expect("another chunk") as usize;
    assert_eq!(release(other, 0x2000, 0, Kind::Chunk), Ok(Released::Block));
    return_pages(chunk, &[(chunk + 0x3000, 0x1000)]).expect("the page goes back");
    assert_eq!(giver.join().expect("joined"), Ok(Released::Block));
    assert_eq!(generation(chunk), None);
}

/// Micro-benchmark (`cargo test -p enginehook-adapter --release -- --ignored
/// chunk_alloc_bench --nocapture`): the chunk churn of a streaming pass, one
/// `VirtualAlloc`/`VirtualFree` per chunk against the class reuse, each
/// block written over its ask like the engine's relocation does.
#[test]
#[ignore]
fn chunk_alloc_bench() {
    const ROUNDS: usize = 200;
    let sizes: Vec<usize> = (0..256).map(|i| 0x900 + (i * 0x2_3456) % 0x4_0000).collect();
    let touch = |base: usize, size: usize| {
        // SAFETY: committed read-write bytes of the block.
        unsafe { std::ptr::write_bytes(base as *mut u8, 1, size) };
    };
    let os = std::time::Instant::now();
    for _ in 0..ROUNDS {
        let held: Vec<usize> = sizes
            .iter()
            .map(|&size| {
                // SAFETY: a fresh allocation.
                let base = unsafe { VirtualAlloc(std::ptr::null(), size, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) } as usize;
                touch(base, size);
                base
            })
            .collect();
        for base in held {
            // SAFETY: the allocation base made above.
            unsafe { VirtualFree(base as *mut c_void, 0, MEM_RELEASE) };
        }
    }
    let os = os.elapsed();
    let reuse = std::time::Instant::now();
    for _ in 0..ROUNDS {
        let held: Vec<(usize, usize)> = sizes
            .iter()
            .map(|&size| {
                let (base, class) = memory::take(size.div_ceil(memory::PAGE), enginehook_telemetry::zero_site!(STREAMED_OBJECTS)).expect("block");
                touch(base, size);
                (base, class)
            })
            .collect();
        for (base, class) in held {
            memory::give(base, class, true).expect("given");
        }
    }
    let reuse = reuse.elapsed();
    let per = |d: std::time::Duration| d.as_nanos() as f64 / (ROUNDS * sizes.len()) as f64;
    println!("chunk alloc+touch+free: os {:.0} ns/chunk, reuse {:.0} ns/chunk", per(os), per(reuse));
}

/// A census gives the lock back between runs: every block that stays booked
/// for the whole census is shown once, in address order, whatever is booked
/// and given back beside it meanwhile.
#[cfg(feature = "telemetry")]
#[test]
fn a_census_in_runs_shows_every_lasting_block_once() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let _alone = book_alone();
    // Bases no allocation and no token has: only the book's map is touched.
    const FIRST: usize = 0x10;
    let nowhere = Block {
        size: 1,
        class: Class::Staging,
        kind: Kind::Chunk,
        generation: 0,
        committed: 0,
        whole: false,
        released: false,
        dropped: 0,
        textures: false,
        home: Home::Nowhere,
        fill: Default::default(),
        #[cfg(feature = "telemetry")]
        store: 0,
    };
    let lasting: Vec<usize> = (0..3 * CENSUS_RUN + 7).map(|n| FIRST + 2 * n).collect();
    with_book(|book| lasting.iter().for_each(|&base| {
        book.live.insert(base, nowhere);
    }));
    let stop = AtomicBool::new(false);
    std::thread::scope(|scope| {
        // Beside every lasting block, one that comes and goes.
        scope.spawn(|| {
            while !stop.load(Ordering::Relaxed) {
                for &base in &lasting {
                    with_book(|book| book.live.insert(base + 1, nowhere));
                    with_book(|book| book.live.remove(&(base + 1)));
                }
            }
        });
        for _ in 0..50 {
            let mut seen = Vec::new();
            each_live(|base, block| {
                if block.home == Home::Nowhere && base % 2 == 0 && (FIRST..FIRST + 2 * lasting.len()).contains(&base) {
                    seen.push(base);
                }
            });
            assert_eq!(seen, lasting);
        }
        stop.store(true, Ordering::Relaxed);
    });
    with_book(|book| lasting.iter().for_each(|&base| {
        book.live.remove(&base);
    }));
}
