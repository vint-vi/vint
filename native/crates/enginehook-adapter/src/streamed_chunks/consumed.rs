//! The texture bytes of a particle asset, released once its place function
//! has made every texture of it.
//!
//! A particle asset's class B holds two things: the images of its textures and
//! small constant buffers. The place builds every object of the asset, then
//! calls an engine function. A texture's create copies its window during the
//! call and the record's pointer to it (`+0x18`) becomes 0, so those bytes are
//! dead; a buffer's record keeps its pointer and its bytes stay. The creates
//! themselves say which ranges were theirs ([`note`]); at the place's end
//! ([`particles_placed`]) every page those ranges cover whole goes back to the
//! OS. The block stays booked until the engine's give-back. A page shared with
//! a buffer stays.

use enginehook_contract::refusal::{Refusal, Value, hex, stop_with};
use enginehook_telemetry::count;

use super::page_count::Map;
use super::{Class, Kind, SEAM, block_of, container, memory, pages, placed, return_pages, with_book};

/// A texture's create has copied the `len` bytes at `src`. Kept only for a
/// block of a store whose texture bytes are released at its place.
pub fn note(src: usize, len: u64) {
    if block_of(src) != Some((Class::Staging, Kind::Chunk)) {
        return;
    }
    with_book(|book| {
        let Some((base, block)) = container(book, src).filter(|(_, block)| block.textures) else { return };
        let from = src - base;
        let to = block.size.min(from.saturating_add(len as usize));
        book.consumed.entry(base).or_default().push((from, to));
    });
}

/// The runs of whole pages `ranges` cover in a block of `size` bytes and
/// `committed` pages, as `(first page, end page)`. What lies past `size` holds
/// nothing.
pub(super) fn whole_pages(mut ranges: Vec<(usize, usize)>, size: usize, committed: usize) -> Vec<(usize, usize)> {
    ranges.push((size, committed * memory::PAGE));
    ranges.sort_unstable();
    let mut covered: Vec<(usize, usize)> = Vec::new();
    for (from, to) in ranges {
        match covered.last_mut() {
            Some(last) if from <= last.1 => last.1 = last.1.max(to),
            _ => covered.push((from, to)),
        }
    }
    let pages = covered.into_iter().map(|(from, to)| (from.div_ceil(memory::PAGE), to / memory::PAGE));
    pages.filter(|(first, end)| first < end).collect()
}

/// Gives back the pages of the block at `base` its textures alone used; the
/// bytes given back. Nothing for a slab chunk or a block of another store.
pub(super) fn release(base: usize, size: usize) -> Result<usize, Refusal> {
    // The book writes the pages off under its lock; they go back to the OS
    // after it, and the block's give-back waits for that (`return_pages`).
    let leaving = with_book(|book| {
        let ranges = book.consumed.remove(&base).unwrap_or_default();
        let Some(block) = book.live.get(&base).copied().filter(|b| b.textures && b.in_ram() && b.whole) else { return Ok(Vec::new()) };
        if ranges.is_empty() {
            return Ok(Vec::new());
        }
        if pages(block.size) != pages(size) {
            return Err(super::SIZE_MISMATCH);
        }
        let mut leaving = Vec::new();
        book.change(base, |block| {
            for (first, end) in whole_pages(ranges, block.size, block.committed) {
                block.whole = false;
                block.dropped += end - first;
                leaving.push((base + first * memory::PAGE, (end - first) * memory::PAGE));
            }
        });
        if !leaving.is_empty() {
            book.leaving.push(base);
        }
        Ok(leaving)
    })?;
    if leaving.is_empty() {
        return Ok(0);
    }
    return_pages(base, &leaving)?;
    Ok(leaving.iter().map(|&(_, bytes)| bytes).sum())
}

/// The call of an engine function that ends the particle store's place (`rcx`
/// = the place's map): the console's cache write-back, answered by releasing
/// the texture bytes. The place reads nothing it returns.
pub extern "system" fn particles_placed(map: *const u8) {
    count!(super::B_WRITTEN);
    let plan = if map.is_null() { Err(placed::SHAPE) } else {
        // SAFETY: the place's live map: its header, then the entries it lists.
        placed::decode(&unsafe { Map::at(map) })
    };
    let released = plan.and_then(|plan| {
        plan.entries[..plan.count].iter().try_fold(0, |sum, entry| Ok(sum + release(entry.base, entry.size)?))
    });
    match released {
        Ok(_bytes) => count!(super::CONSUMED_BYTES, _bytes),
        Err(refusal) => stop_with(SEAM, refusal, &[("map", hex(map as u64)), ("store", Value::Name("particles"))]),
    }
}
