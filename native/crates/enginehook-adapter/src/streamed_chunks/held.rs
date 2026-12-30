//! What the class-B chunks kept in RAM are, once a second (measuring build
//! only): the rows `held` and `held-chunks` of `memory.tsv`. A row is one
//! store, named by the file type of its module; the word before the `/` is
//! the group it is read by.

use std::collections::BTreeMap;
use std::sync::Mutex;

use super::sums::SLAB;
use super::with_book;
#[cfg(test)]
use super::{Block, sums::Sums};

/// The stores the site row lists, by file type (fields `cpu_store_file_types`,
/// kept in RAM, and `facts_store_file_types`, whose rows must read 0). A store whose class B is in video
/// memory (drawables, fragments, dictionaries) holds no RAM and has no row.
const ROWS: [(u32, &str); 6] = [
    (0x0F, "ray-tracing/drawables"),
    (0x11, "ray-tracing/fragments"),
    (0x10, "ray-tracing/dictionaries"),
    (0x12, "geometry/stream-vertices"),
    (0x49, "map/map-data"),
    (0x48, "rest/particles"),
];
/// A store no archive entry names, or one the table above does not have.
const OTHER: &str = "rest/other-stores";
/// The 4 KiB blocks of the small-chunk slab: chunks of every store share one.
const SMALL: &str = "rest/small-chunks";

/// The file type of every store resolved so far, by its vtable.
static TYPES: Mutex<BTreeMap<usize, u32>> = Mutex::new(BTreeMap::new());

/// Keeps the file type of a store the map ask resolved.
pub(super) fn note(store: usize, file_type: u32) {
    TYPES.lock().unwrap_or_else(|p| p.into_inner()).insert(store, file_type);
}

/// The file types known so far, by store vtable.
pub(super) fn file_types() -> BTreeMap<usize, u32> {
    TYPES.lock().unwrap_or_else(|p| p.into_inner()).clone()
}

/// One row: its name, the chunks and their committed bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Held {
    pub name: &'static str,
    pub chunks: u64,
    pub bytes: u64,
}

/// The row of a store's chunks ([`SLAB`]: the slab's blocks).
fn name(store: usize, types: &BTreeMap<usize, u32>) -> &'static str {
    if store == SLAB {
        return SMALL;
    }
    let file_type = types.get(&store);
    file_type.and_then(|t| ROWS.iter().find(|row| row.0 == *t)).map_or(OTHER, |row| row.1)
}

/// The rows, all zero.
fn rows() -> Vec<Held> {
    ROWS.iter().map(|row| row.1).chain([OTHER, SMALL]).map(|name| Held { name, chunks: 0, bytes: 0 }).collect()
}

/// The rows of what the book keeps per store (`Sums::held`): stores of one
/// file type share a row.
fn named(held: &BTreeMap<usize, (u64, u64)>, types: &BTreeMap<usize, u32>) -> Vec<Held> {
    let mut out = rows();
    for (&store, &(chunks, bytes)) in held {
        let name = name(store, types);
        if let Some(row) = out.iter_mut().find(|row| row.name == name) {
            row.chunks += chunks;
            row.bytes += bytes;
        }
    }
    out
}

#[cfg(test)]
fn split<'a>(blocks: impl Iterator<Item = &'a Block>, types: &BTreeMap<usize, u32>) -> Vec<Held> {
    named(Sums::of(blocks).held(), types)
}

/// Every row, a zero one too. Their bytes are `streamed-staging`, read a
/// moment apart. No walk: the book keeps the sums per store, a few tens of
/// rows copied under its lock.
pub fn read() -> Vec<Held> {
    let held = with_book(|book| book.sums.held().clone());
    named(&held, &file_types())
}

#[cfg(test)]
mod tests {
    use super::super::{Class, Home, Kind};
    use super::*;

    fn block(store: usize, class: Class, kind: Kind) -> Block {
        Block { size: 0x1800, class, kind, generation: 1, committed: 2, whole: true, released: false, dropped: 0, textures: false, home: Home::Ram, fill: Default::default(), store }
    }

    #[test]
    fn each_block_is_in_one_row() {
        let types = BTreeMap::from([(1, 0x0F), (2, 0x12), (3, 0xFF)]);
        let staging = |store| block(store, Class::Staging, Kind::Chunk);
        let mut cut = staging(2);
        (cut.size, cut.whole) = (0x800, false);
        let mut gone = staging(1);
        gone.released = true;
        // A texture's placement holds no memory.
        let mut placement = staging(3);
        placement.home = Home::Nowhere;
        let blocks = [
            staging(1),
            staging(1),
            cut,
            staging(3),
            staging(9),
            gone,
            placement,
            block(1, Class::Objects, Kind::Chunk),
            // A slab block carries the store that asked first, not its own.
            block(1, Class::Staging, Kind::SlabBlock),
        ];
        let rows = split(blocks.iter(), &types);
        let of = |name: &str| rows.iter().find(|r| r.name == name).map(|r| (r.chunks, r.bytes)).unwrap();
        assert_eq!(of("ray-tracing/drawables"), (2, 0x4000));
        assert_eq!(of("geometry/stream-vertices"), (1, 0x1000), "a cut block counts what it keeps");
        assert_eq!(of(OTHER), (2, 0x4000));
        assert_eq!(of(SMALL), (1, 0x2000));
        assert_eq!(rows.iter().map(|r| r.chunks).sum::<u64>(), 6);
    }

    /// The table names every type the site row lists, and no other: the ones
    /// kept in RAM, and the acceleration structures, whose rows must read 0.
    #[test]
    fn the_table_is_the_site_rows_list() {
        let mut listed: Vec<u32> = {
            let types = super::super::store_file_types().unwrap();
            types.cpu.into_iter().chain(types.facts).map(u32::from).collect()
        };
        let mut named: Vec<u32> = ROWS.iter().map(|row| row.0).collect();
        listed.sort_unstable();
        named.sort_unstable();
        assert_eq!(named, listed);
    }
}
