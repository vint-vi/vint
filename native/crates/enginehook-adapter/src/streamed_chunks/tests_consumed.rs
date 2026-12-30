//! The texture bytes released at a particle asset's place (`consumed`).

use super::consumed::{note, particles_placed, release as release_textures, whole_pages};
use super::tests::map_bytes;
use super::*;

const PAGE: usize = memory::PAGE;

/// Books a class-B chunk as one of the particle store.
fn particle_chunk(size: usize) -> usize {
    let base = alloc(size, 1, Kind::Chunk).unwrap() as usize;
    with_book(|book| book.live.get_mut(&base).unwrap().textures = true);
    base
}

fn ram(base: usize) -> usize {
    with_book(|book| book.live[&base].ram_bytes())
}

#[test]
fn only_pages_covered_whole_are_free() {
    // Two textures that meet inside a page, a buffer after them, a texture to
    // the block's end: the slack past the end is free with it.
    let ranges = vec![(0x1800, 0x3400), (0x100, 0x1800), (0x3800, 0x5F00)];
    assert_eq!(whole_pages(ranges, 0x5F00, 8), [(1, 3), (4, 8)]);
    // The slack alone holds whole pages past the last used one.
    assert_eq!(whole_pages(vec![], 0x5F00, 8), [(6, 8)]);
    assert_eq!(whole_pages(vec![(0, 0x800)], 0x1000, 1), []);
    assert_eq!(whole_pages(vec![(0, 0x1000)], 0x1000, 1), [(0, 1)]);
}

/// Asks, reads and gives back through the process's one book: one test.
#[test]
fn a_placed_asset_keeps_its_buffers_and_gives_back_its_textures() {
    let _alone = super::tests::book_alone();
    let size = 0x5000;
    let base = particle_chunk(size);
    // SAFETY: the block's own bytes.
    unsafe { ((base + 0x2800) as *mut u32).write(0x55AA) };
    note(base, 0x2800);
    note(base + 0x3000, 0x2000);
    let map = map_bytes(0, 1, 0, &[(base, size)]);
    particles_placed(map.as_ptr());
    // SAFETY: the page a buffer shares with a texture is still committed.
    assert_eq!(unsafe { ((base + 0x2800) as *const u32).read() }, 0x55AA);
    assert_eq!(ram(base), PAGE, "pages 0, 1, 3 and 4 are gone");
    assert!(holds(base).is_some(), "still booked");
    // A second call has nothing to give back.
    assert_eq!(release_textures(base, size), Ok(0));
    assert_eq!(release(base, size, 1, Kind::Chunk), Ok(Released::Block));

    // A block of another store, a refused size, and a give-back before the
    // place: the ranges go with the block.
    let other = alloc(size, 1, Kind::Chunk).unwrap() as usize;
    note(other, size as u64);
    assert_eq!(release_textures(other, size), Ok(0), "no particle asset");
    assert_eq!(ram(other), size);
    release(other, size, 1, Kind::Chunk).unwrap();
    let cut = particle_chunk(size);
    note(cut, size as u64);
    assert_eq!(release_textures(cut, size + PAGE), Err(SIZE_MISMATCH));
    note(cut, size as u64);
    release(cut, size, 1, Kind::Chunk).unwrap();
    assert!(with_book(|book| !book.consumed.contains_key(&cut)), "a new block at this address starts clean");
    note(0x1000, 0x1000);
}
