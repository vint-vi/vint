//! The map with a page count: the cut of a class-A chunk between 60 and
//! 64 KiB, given back by the arena's whole-map release.
//!
//! Producer: with one class-A chunk left in the record, a chunk `S` with
//! `0xF001 < S + 0xFFF` (the arena gave it a whole 64 KiB block) and
//! `S <= 0x10000`, and kept bytes `r13 < S`, the second record `r12` gets the
//! whole chunk as its last class-A entry (`[r12 + n*24 + 0x20] = base`,
//! `+0x28 = S`), its page count `[r12+0Ah] = kept >> 12` and one more class-A
//! count; the record keeps `[rbx+28h] = kept`. An entry before it (`n = 1`) is
//! chunk 1 moved whole. No class-B entry.
//!
//! Console release: the last class-A entry gives back its 64 KiB blocks from
//! `round_up(pages * 4 KiB, 64 KiB)` to `round_down(S + 0xFFF, 64 KiB)` (none
//! for `S <= 0x10000`) and, for `pages & 0xF != 0`, the 4 KiB pages
//! `pages .. 16` of the block holding `pages * 4 KiB`; every other entry is
//! given back whole (loop from entry 0, `count_a - 1 + count_b` entries). The
//! head, `pages` pages, stays the record's and comes back later.
//!
//! Here: the whole entries release their blocks, the last entry decommits
//! its pages from `pages * 4 KiB` and its booked block keeps that size.

use enginehook_contract::refusal::{Refusal, Value, hex, stop_with};
use enginehook_telemetry::count;

use super::{
    Block, Book, CLASS_MISMATCH, Class, KIND_MISMATCH, Kind, SEAM, SIZE_MISMATCH, UNKNOWN_BASE, count_free,
    memory, page_end, pages, return_pages, with_book_settled,
};

/// A page-count map whose header or entries are not the shape the producer
/// writes (fields: the header and every entry it would free).
const SHAPE: Refusal = Refusal::new("streamed-chunks-page-count-map-shape");

/// The most entries a map holds (the completion copies 0x78 bytes).
pub const MAX_ENTRIES: usize = 4;
/// The bytes of a map's header before its entries.
const HEADER: usize = 0x10;
/// The bytes of one entry `{+0 source, +8 destination, +0x10 size}`.
const ENTRY: usize = 24;

/// One chunk of a map: where it lies and its size.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Entry {
    pub base: usize,
    pub size: usize,
}

/// A map as the engine hands it to the arena (`rcx`).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Map {
    pub count_a: u8,
    pub count_b: u8,
    /// `word [map+2]`: the kept 4 KiB pages of the last class-A entry.
    pub pages: u16,
    /// The first `min(count_a + count_b, 4)` entries.
    pub entries: [Entry; MAX_ENTRIES],
}

impl Map {
    fn listed(&self) -> usize {
        (usize::from(self.count_a) + usize::from(self.count_b)).min(MAX_ENTRIES)
    }

    /// Reads a map from its bytes: header, then the listed entries (at most 4).
    pub fn read(bytes: &[u8]) -> Map {
        let word = |at: usize| {
            bytes
                .get(at..at + 8)
                .map_or(0, |b| u64::from_le_bytes(b.try_into().unwrap()) as usize)
        };
        let mut map = Map {
            count_a: bytes.first().copied().unwrap_or(0),
            count_b: bytes.get(1).copied().unwrap_or(0),
            pages: bytes
                .get(2..4)
                .map_or(0, |b| u16::from_le_bytes([b[0], b[1]])),
            entries: [Entry::default(); MAX_ENTRIES],
        };
        for i in 0..map.listed() {
            let at = HEADER + i * ENTRY;
            map.entries[i] = Entry {
                base: word(at + 8),
                size: word(at + 0x10),
            };
        }
        map
    }

    /// Reads the live map at `map`.
    ///
    /// # Safety
    /// `map` is a map of the engine: its header and the entries it lists (at
    /// most 4) are readable.
    pub unsafe fn at(map: *const u8) -> Map {
        // SAFETY: by this function's contract.
        unsafe {
            let header = [*map, *map.add(1), *map.add(2), *map.add(3)];
            Map::read(std::slice::from_raw_parts(map, Map::extent(header)))
        }
    }

    /// The bytes [`Map::read`] needs, from the first four.
    pub fn extent(header: [u8; 4]) -> usize {
        let listed = (usize::from(header[0]) + usize::from(header[1])).min(MAX_ENTRIES);
        HEADER + listed * ENTRY
    }
}

/// The give-back a valid page-count map asks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Plan {
    /// Chunks released whole (class A): `whole[..whole_count]`.
    pub whole: [Entry; MAX_ENTRIES - 1],
    pub whole_count: usize,
    /// The chunk cut: its pages from `keep` bytes on go back.
    pub cut: Entry,
    pub keep: usize,
}

/// Decodes the map once into the give-back plan; any other shape is refused.
pub fn decode(map: &Map) -> Result<Plan, Refusal> {
    // The producer writes class-A entries only, one or two of them, with a
    // page count below the 64 KiB block (kept < S <= 0x10000): pages <= 15
    // and S > 0xF000, so the cut always leaves at least one page to give back.
    if map.count_b != 0 || !(1..=2).contains(&map.count_a) || !(1..=15).contains(&map.pages) {
        return Err(SHAPE);
    }
    let last = usize::from(map.count_a) - 1;
    let cut = map.entries[last];
    let keep = usize::from(map.pages) * 0x1000;
    if cut.base == 0 || cut.size > 0x1_0000 || cut.size + 0xFFF <= 0xFFFF {
        return Err(SHAPE);
    }
    let mut whole = [Entry::default(); MAX_ENTRIES - 1];
    for (i, entry) in map.entries[..last].iter().enumerate() {
        if entry.base == 0 || entry.size == 0 || entry.base == cut.base {
            return Err(SHAPE);
        }
        whole[i] = *entry;
    }
    Ok(Plan {
        whole,
        whole_count: last,
        cut,
        keep,
    })
}

/// The booked block a planned entry names, checked as the engine asked it:
/// a class-A chunk of the same pages.
fn booked_chunk(book: &Book, entry: Entry) -> Result<Block, Refusal> {
    let block = *book.live.get(&entry.base).ok_or(UNKNOWN_BASE)?;
    if block.kind != Kind::Chunk {
        return Err(KIND_MISMATCH);
    }
    if block.class != Class::Objects {
        return Err(CLASS_MISMATCH);
    }
    if pages(block.size) != pages(entry.size) {
        return Err(SIZE_MISMATCH);
    }
    Ok(block)
}

/// Gives back what the plan names: every entry is checked against the book
/// before any byte goes back to the OS. The book writes the cut's pages off
/// under its lock (its block stays live); they and the whole chunks go back
/// after it.
pub fn release(plan: &Plan) -> Result<(), Refusal> {
    let mut gone = [(0usize, 0usize, false); MAX_ENTRIES - 1];
    let mut whole_bases = [0usize; MAX_ENTRIES - 1];
    for (base, entry) in whole_bases.iter_mut().zip(&plan.whole[..plan.whole_count]) {
        *base = entry.base;
    }
    // The whole chunks leave the book: none with pages still on their way back.
    let (cut_size, cut_end) = with_book_settled(&whole_bases[..plan.whole_count], |book| -> Result<(usize, usize), Refusal> {
        let whole = &plan.whole[..plan.whole_count];
        for entry in whole {
            booked_chunk(book, *entry)?;
        }
        let cut = booked_chunk(book, plan.cut)?;
        // A whole 64 KiB block's pages (S > 0xF000, same pages as booked):
        // `keep` (at most 15 pages) is always below the end.
        let end = page_end(plan.cut.base, cut.size);
        book.change(plan.cut.base, |live| {
            live.size = plan.keep;
            live.whole = false;
        });
        book.reindex(plan.cut.base);
        for (slot, entry) in gone.iter_mut().zip(whole) {
            let block = book.remove(entry.base).ok_or(UNKNOWN_BASE)?;
            *slot = (entry.base, block.committed, block.whole);
        }
        book.leaving.push(plan.cut.base);
        Ok((cut.size, end))
    })?;
    // The cut's pages past the kept ones the engine named (page aligned).
    let first = plan.cut.base + plan.keep;
    return_pages(plan.cut.base, &[(first, cut_end - first)])?;
    count_free(Class::Objects, cut_size - plan.keep);
    count!(super::FREE_TAIL, cut_size - plan.keep);
    for (&(base, committed, whole), entry) in gone.iter().zip(&plan.whole[..plan.whole_count]) {
        memory::give(base, committed, whole)?;
        count_free(Class::Objects, entry.size);
    }
    Ok(())
}

/// The tail jump (`rcx` = the map).
pub extern "system" fn page_count_map(map: *const u8) {
    count!(super::FREE_REQUESTS);
    let read = if map.is_null() {
        Map::default()
    } else {
        // SAFETY: the engine's map, live for the call: its header, then the entries
        // it lists (at most 4).
        unsafe { Map::at(map) }
    };
    let result = if map.is_null() {
        Err(SHAPE)
    } else {
        decode(&read).and_then(|plan| release(&plan))
    };
    if let Err(refusal) = result {
        count!(super::FREE_REFUSED);
        let e = &read.entries;
        stop_with(
            SEAM,
            refusal,
            &[
                ("map", hex(map as u64)),
                ("count_a", Value::U(u64::from(read.count_a))),
                ("count_b", Value::U(u64::from(read.count_b))),
                ("page_count", Value::U(u64::from(read.pages))),
                ("base0", hex(e[0].base as u64)),
                ("size0", Value::U(e[0].size as u64)),
                ("base1", hex(e[1].base as u64)),
                ("size1", Value::U(e[1].size as u64)),
                ("base2", hex(e[2].base as u64)),
                ("size2", Value::U(e[2].size as u64)),
                ("base3", hex(e[3].base as u64)),
                ("size3", Value::U(e[3].size as u64)),
            ],
        )
    }
}
