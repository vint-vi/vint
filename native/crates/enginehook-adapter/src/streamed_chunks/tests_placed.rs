//! The class-B release after a texture dictionary's place (`placed`).

use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, MEMORY_BASIC_INFORMATION, VirtualQuery};

use super::page_count::{Entry, Map};
use super::placed::{Plan, decode, release as release_placed, texture_dictionary_placed};
use super::tests::map_bytes;
use super::*;

fn state(address: usize) -> u32 {
    // SAFETY: MEMORY_BASIC_INFORMATION is plain data; all zero is a valid value.
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a query of this process's address space into a local.
    let n = unsafe { VirtualQuery(address as *const c_void, &mut info, std::mem::size_of_val(&info)) };
    assert_ne!(n, 0);
    info.State
}

/// Q3's effect on a released chunk: decommitted in the product build,
/// committed but inaccessible in the chunk probe build.
fn gone(address: usize) -> bool {
    // SAFETY: as above: plain data.
    let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: a query of this process's address space into a local.
    unsafe { VirtualQuery(address as *const c_void, &mut info, std::mem::size_of_val(&info)) };
    if cfg!(feature = "chunk-probe") {
        info.State == MEM_COMMIT && info.Protect == windows_sys::Win32::System::Memory::PAGE_NOACCESS
    } else {
        info.State == MEM_RESERVE
    }
}

#[test]
fn the_class_b_entries_are_the_ones_after_the_class_a_count() {
    let map = Map::read(&map_bytes(2, 2, 0, &[(0x1000, 1), (0x2000, 2), (0x3000, 3), (0x4000, 4)]));
    let plan = decode(&map).expect("shape");
    assert_eq!(plan.count, 2);
    assert_eq!(plan.entries[..2], [Entry { base: 0x3000, size: 3 }, Entry { base: 0x4000, size: 4 }]);
    // No class B: nothing to do.
    let none = decode(&Map::read(&map_bytes(1, 0, 0, &[(0x1000, 1)]))).expect("shape");
    assert_eq!(none, Plan::default());
}

#[test]
fn a_map_past_four_entries_or_with_a_null_class_b_entry_is_refused() {
    let mut too_many = Map::read(&map_bytes(3, 0, 0, &[(1, 1), (2, 2), (3, 3)]));
    too_many.count_b = 2;
    assert_eq!(decode(&too_many).unwrap_err().name(), "streamed-chunks-placed-map-shape");
    let null = Map::read(&map_bytes(1, 1, 0, &[(0x1000, 1), (0, 0x2000)]));
    assert_eq!(decode(&null).unwrap_err().name(), "streamed-chunks-placed-map-shape");
}

/// Part of the lifetime test in `tests.rs` (the book is process-global).
pub(super) fn a_placed_dictionary_gives_back_its_class_b_chunks_and_keeps_slab_ones() {
    let objects = alloc(0x2000, 0, Kind::Chunk).expect("class A") as usize;
    let pixels = alloc(0x2_1000, 1, Kind::Chunk).expect("class B") as usize;
    let slab = alloc(SLAB_BLOCK, 1, Kind::SlabBlock).expect("slab block") as usize;
    let small = slab + 0x400;
    let plan = |entries: &[(usize, usize)], a: u8, b: u8| decode(&Map::read(&map_bytes(a, b, 0, entries))).expect("shape");

    // Refusals change nothing: a class-A chunk named as class B, a size of
    // other pages, an address no block holds.
    let wrong_class = plan(&[(objects, 0x2000), (objects, 0x2000)], 1, 1);
    assert_eq!(release_placed(&wrong_class, 0).unwrap_err().name(), "streamed-chunks-class-mismatch");
    let wrong_size = plan(&[(objects, 0x2000), (pixels, 0x1000)], 1, 1);
    assert_eq!(release_placed(&wrong_size, 0).unwrap_err().name(), "streamed-chunks-size-mismatch");
    let unknown = plan(&[(objects, 0x2000), (pixels, 0x2_1000), (0x10, 0x100)], 1, 2);
    assert_eq!(release_placed(&unknown, 0).unwrap_err().name(), "streamed-chunks-unknown-base");
    assert_eq!(state(pixels), MEM_COMMIT, "a refused map decommits nothing");

    let done = release_placed(&plan(&[(objects, 0x2000), (pixels, 0x2_0F00), (small, 0x400)], 1, 2), 0).expect("released");
    assert_eq!(done.released, 1);
    assert_eq!(done.kept_slab, 1);
    assert_eq!(done.released_bytes, memory::class_pages(0x21) * memory::PAGE);
    assert!(gone(pixels), "the pixel chunk's pages went back (probe build: inaccessible)");
    assert_eq!(state(slab), MEM_COMMIT, "the shared slab block stays");
    assert_eq!(state(objects), MEM_COMMIT, "class A is never touched");
    // SAFETY: the slab block stays committed.
    unsafe { (small as *mut u8).write(7) };
    // Twice is refused by name.
    let again = plan(&[(objects, 0x2000), (pixels, 0x2_1000)], 1, 1);
    assert_eq!(release_placed(&again, 0).unwrap_err().name(), "streamed-chunks-b-released-twice");
    // Still booked: the heap free of a pointer in it is the console's no-op.
    assert!(holds(pixels + 0x10).is_some());

    // The hook reads the map the place hands over.
    let fresh = alloc(0x3000, 1, Kind::Chunk).expect("class B") as usize;
    let bytes = map_bytes(1, 1, 0, &[(objects, 0x2000), (fresh, 0x3000)]);
    texture_dictionary_placed(bytes.as_ptr());
    assert!(gone(fresh));

    // The engine's give-back releases the reservation (never reused).
    release(pixels, 0x2_1000, 1, Kind::Chunk).expect("released");
    release(fresh, 0x3000, 1, Kind::Chunk).expect("released");
    release(slab, SLAB_BLOCK, 1, Kind::SlabBlock).expect("released");
    release(objects, 0x2000, 0, Kind::Chunk).expect("released");
}
