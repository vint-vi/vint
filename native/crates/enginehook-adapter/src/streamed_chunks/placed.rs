//! The class-B chunks of a texture dictionary, released once its place
//! function has made every texture of it.
//!
//! - **Decision**: the TxdStore place function (module vtable slot 3 of the
//!   TxdStore) constructs every texture of the dictionary in place (the
//!   class-B pixel bytes, as the request source), then calls an engine
//!   function over the class-B chunks. The site is the store's own: only
//!   texture dictionaries reach it.
//! - **Why the bytes are dead there**: the native texture create takes the
//!   source during the call (a copy into upload staging from RAM, a GPU
//!   detile out of the chunk's buffer behind a token) and writes record
//!   `+0x18 = 0`; a dictionary holds textures only, whose class-B data is
//!   reached through `+0x18` alone. Nothing keeps an address into the chunk
//!   but the streamer's own map, which only gives it back.
//! - **Here**: the call is answered by [`texture_dictionary_placed`]: the map
//!   is decoded once; every class-B entry that is a direct chunk has all its
//!   pages decommitted (the block stays booked, never reused, released at the
//!   engine's give-back); an entry inside a slab block is kept (the 4 KiB
//!   block holds other resources' small chunks). A direct chunk in video
//!   memory gives its buffer back the same way: the textures were detiled out
//!   of it into their own memory. The engine's function writes back caches for
//!   the console GPU reading the chunk; natively no GPU reads through that
//!   address, so it is not run.
//! - **Chunk probe** (diagnostic build, feature `chunk-probe`, `probe`):
//!   the same decode and step answer the other 30 stores' calls too, and a
//!   direct chunk is made inaccessible and listed with its store instead of
//!   decommitted, so a later CPU reader faults at its own instruction and
//!   is named. The product build has neither the rows nor the step.

#[cfg(not(feature = "chunk-probe"))]
use enginehook_contract::refusal::{Refusal, Value, hex, stop_with};
use enginehook_telemetry::count;

use super::page_count::{Entry, MAX_ENTRIES, Map};
#[cfg(not(feature = "chunk-probe"))]
use super::return_pages;
use super::{Book, CLASS_MISMATCH, Class, Home, Kind, SEAM, SIZE_MISMATCH, UNKNOWN_BASE, container, memory, pages, with_book};

/// A map whose class-B entries cannot be read: more entries than a map
/// holds, or a null entry.
pub(super) const SHAPE: Refusal = Refusal::new("streamed-chunks-placed-map-shape");
/// A chunk placed as a texture dictionary's holds a prebuilt structure's
/// facts ([`crate::packed_bvh`]).
const FACTS_CHUNK: Refusal = Refusal::new("streamed-chunks-placed-facts-chunk");
/// A class-B chunk whose content was already released.
const RELEASED_TWICE: Refusal = Refusal::new("streamed-chunks-b-released-twice");

/// The store index of the TxdStore place (the chunk probe's store 0; its
/// other stores are the rows of `sites/chunk-probe.toml`, 1 to 30).
pub const TXD_STORE: u8 = 0;

/// What one class-B entry asks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Step {
    /// A direct chunk: its pages go back to the OS.
    Release(Entry),
    /// A chunk in a shared slab block: kept until the slab gives it back.
    KeepSlab(Entry),
    /// A GPU chunk: its buffer goes to the
    /// `ResourceBook`, which keeps it until the detiles that read it are done.
    Gpu(Entry),
}

/// The class-B entries of a placed map, in map order.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Plan {
    pub entries: [Entry; MAX_ENTRIES],
    pub count: usize,
}

/// Decodes the map the place function hands to an engine function (its stack
/// copy of the record's map): the class-B entries are
/// `count_a .. count_a + count_b`.
pub fn decode(map: &Map) -> Result<Plan, Refusal> {
    let first = usize::from(map.count_a);
    let end = first + usize::from(map.count_b);
    if end > MAX_ENTRIES {
        return Err(SHAPE);
    }
    let mut plan = Plan::default();
    for entry in &map.entries[first..end] {
        if entry.base == 0 || entry.size == 0 {
            return Err(SHAPE);
        }
        plan.entries[plan.count] = *entry;
        plan.count += 1;
    }
    Ok(plan)
}

/// The step the book gives one class-B entry; nothing changes.
fn step(book: &Book, entry: Entry) -> Result<Step, Refusal> {
    if let Some(block) = book.live.get(&entry.base) {
        if block.kind == Kind::Chunk && !block.in_ram() {
            if block.home == Home::Nowhere {
                return Err(RELEASED_TWICE);
            }
            return Ok(Step::Gpu(entry));
        }
        if block.kind == Kind::Chunk {
            if block.class != Class::Staging {
                return Err(CLASS_MISMATCH);
            }
            if pages(block.size) != pages(entry.size) {
                return Err(SIZE_MISMATCH);
            }
            if block.released {
                return Err(RELEASED_TWICE);
            }
            return Ok(Step::Release(entry));
        }
    }
    match container(book, entry.base) {
        Some((_, block)) if block.kind == Kind::SlabBlock => {
            if block.class != Class::Staging {
                return Err(CLASS_MISMATCH);
            }
            Ok(Step::KeepSlab(entry))
        }
        _ => Err(UNKNOWN_BASE),
    }
}

/// What [`release`] did, for the counters (bytes released, chunks kept).
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Done {
    pub released: usize,
    pub released_bytes: usize,
    pub kept_slab: usize,
    pub gpu: usize,
    /// The buffers of the GPU chunks: the caller gives them to the book once
    /// the chunk book's lock is dropped.
    pub buffers: [Option<enginehook_core::resources::Key>; MAX_ENTRIES],
}

/// Checks every entry against the book and writes the direct chunks' pages
/// off under its lock; the pages go back to the OS after it (a give-back of
/// the same block waits for that, [`return_pages`]). A refused map changes
/// nothing. `store` names the place (the chunk probe build protects and
/// lists the chunks under the lock instead of decommitting them).
#[cfg_attr(not(feature = "chunk-probe"), allow(unused_variables))]
pub fn release(plan: &Plan, store: u8) -> Result<Done, Refusal> {
    #[cfg_attr(feature = "chunk-probe", allow(unused_mut, unused_variables))]
    let mut leaving = [(0usize, 0usize); MAX_ENTRIES];
    let done = with_book(|book| {
        let mut steps = [None; MAX_ENTRIES];
        for (slot, entry) in steps.iter_mut().zip(&plan.entries[..plan.count]) {
            *slot = Some(step(book, *entry)?);
        }
        let mut done = Done::default();
        for (_index, step) in steps.iter().flatten().enumerate() {
            match *step {
                Step::Release(entry) => {
                    let Some(block) = book.live.get(&entry.base).copied() else {
                        return Err(UNKNOWN_BASE);
                    };
                    let bytes = block.committed * memory::PAGE;
                    // The engine holds no address into them (module doc).
                    #[cfg(not(feature = "chunk-probe"))]
                    {
                        leaving[done.released] = (entry.base, bytes);
                        book.leaving.push(entry.base);
                    }
                    #[cfg(feature = "chunk-probe")]
                    super::probe::protect(entry.base, bytes, store, _index as u8, entry.size)?;
                    book.change(entry.base, |block| {
                        block.released = true;
                        block.whole = false;
                    });
                    done.released += 1;
                    done.released_bytes += bytes;
                }
                Step::KeepSlab(_) => done.kept_slab += 1,
                Step::Gpu(entry) => {
                    let Some(block) = book.live.get(&entry.base).copied() else {
                        return Err(UNKNOWN_BASE);
                    };
                    // A chunk whose readers are answered from the conversion's
                    // facts is no texture dictionary's: its row would stay
                    // bound to a token without them.
                    if block.home == Home::Facts {
                        return Err(FACTS_CHUNK);
                    }
                    // The token stays booked without content: a create over it
                    // now stops by name.
                    book.change(entry.base, |block| block.home = Home::Nowhere);
                    if let Home::Vram(key) = block.home {
                        done.buffers[done.gpu] = Some(key);
                        done.gpu += 1;
                    }
                }
            }
        }
        Ok(done)
    })?;
    // Every block is unmarked even when an earlier one's pages were refused.
    #[cfg(not(feature = "chunk-probe"))]
    leaving[..done.released].iter().map(|&(base, bytes)| return_pages(base, &[(base, bytes)])).fold(Ok(()), Result::and)?;
    Ok(done)
}

/// Returns nothing the place reads (`rax` is overwritten).
pub extern "system" fn texture_dictionary_placed(map: *const u8) {
    placed(map, TXD_STORE);
}

/// One place's call answered for store `store`.
pub(super) fn placed(map: *const u8, store: u8) {
    let read = if map.is_null() {
        Map::default()
    } else {
        // SAFETY: the place's live map copy (0x78 bytes): its header, then
        // the entries it lists (at most 4).
        unsafe { Map::at(map) }
    };
    count!(super::PLACED_B_REQUESTS, usize::from(read.count_b));
    let result = if map.is_null() {
        Err(SHAPE)
    } else {
        decode(&read).and_then(|plan| release(&plan, store)).and_then(|done| {
            for key in done.buffers.into_iter().flatten() {
                let owner = crate::device::owner().ok_or(super::gpu::NO_DEVICE)?;
                owner.book().release(key, enginehook_core::resources::QueueUse::NONE)?;
            }
            Ok(done)
        })
    };
    match result {
        Ok(_done) => {
            count!(super::PLACED_B_RELEASED, _done.released);
            count!(super::PLACED_B_RELEASED_BYTES, _done.released_bytes);
            count!(super::PLACED_B_KEPT_SLAB, _done.kept_slab);
            count!(super::PLACED_B_GPU, _done.gpu);
        }
        Err(refusal) => {
            count!(super::PLACED_B_REFUSED, usize::from(read.count_b));
            let e = &read.entries;
            stop_with(
                SEAM,
                refusal,
                &[
                    ("map", hex(map as u64)),
                    ("store", Value::U(u64::from(store))),
                    ("count_a", Value::U(u64::from(read.count_a))),
                    ("count_b", Value::U(u64::from(read.count_b))),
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
}
