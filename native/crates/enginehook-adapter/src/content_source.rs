//! Where the content our creates copy into a GPU resource comes from
//! (measuring build only).
//!
//! Every create, upload or fill path that copies title CPU memory into a GPU
//! resource calls [`note`] once with its source address and length. In the
//! measuring build (`telemetry`) the source is classified with one lookup of
//! the streamed-chunk index ([`crate::streamed_chunks::holds`]):
//!
//! - `a`: a class-A (objects) chunk; `b`: a class-B chunk kept in RAM;
//! - `token`: a class-B chunk in VRAM (a token address, copied on the GPU);
//! - `slab`: a small-chunk slab block (its chunk's class is not known);
//! - `heap`: one of the title's four CPU heap arenas (`cpu_heaps`);
//! - `other`: anything else (image data, our own memory, other OS memory).
//!
//! Counters: `content-source/<path>/<class>`, events = copies, units =
//! bytes. A chunk source (`a`, `b`, `token`) also counts per store, by the
//! store vtable booked with the chunk at its map ask
//! ([`crate::streamed_chunks::store_of`], under the book's lock):
//! `content-source/store-NN/a` and `/b` (`b` includes tokens); the slot
//! `NN` of a store vtable is logged once when it is first used.
//!
//! The product build compiles [`note`] to nothing (its arguments are plain
//! integers, so no evaluation cost either). Never a switch: nothing reads a
//! counter to decide.

/// The copy path that took the content.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Path {
    /// Buffer create, by its entry (`buffer::decode::Entry`).
    BufferFunnel,
    BufferHolder,
    BufferBvh,
    BufferCaller,
    BufferResource,
    BufferStreamed,
    BufferCpuWritten,
    BufferReadbackSlots,
    /// The triangle batch's fill end (`buffer::native::fill_complete`).
    BufferFillEnd,
    /// Texture create with a linear source (request `+0x00`).
    TextureLinear,
    /// Texture create with a console image in a resource window (`+0x10`).
    TextureWindow,
}

impl Path {
    /// The path of a buffer create entry. `FilledContent` has no content at
    /// the create (its copy is [`Path::BufferFillEnd`]).
    pub const fn of_buffer(entry: crate::buffer::decode::Entry) -> Option<Path> {
        use crate::buffer::decode::Entry;
        Some(match entry {
            Entry::Funnel => Path::BufferFunnel,
            Entry::Holder => Path::BufferHolder,
            Entry::Bvh => Path::BufferBvh,
            Entry::CallerContent => Path::BufferCaller,
            Entry::ResourceContent => Path::BufferResource,
            Entry::StreamedContent => Path::BufferStreamed,
            Entry::CpuWritten => Path::BufferCpuWritten,
            Entry::ReadbackSlots => Path::BufferReadbackSlots,
            Entry::FilledContent => return None,
        })
    }
}

/// The class of a source address.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    A,
    B,
    Token,
    Slab,
    Heap,
    Other,
}

/// Classifies `address` (pure over the lookups; one index lookup for a
/// chunk, the arena list otherwise).
#[cfg(feature = "telemetry")]
fn classify(address: usize) -> Source {
    use crate::streamed_chunks::{Class, Kind, block_of, gpu};
    if gpu::is_token(address) {
        return Source::Token;
    }
    match block_of(address) {
        Some((_, Kind::SlabBlock)) => Source::Slab,
        Some((Class::Objects, Kind::Chunk)) => Source::A,
        Some((Class::Staging, Kind::Chunk)) => Source::B,
        None => {
            let in_arena = crate::cpu_heaps::arenas().iter().any(|&(base, size)| size != 0 && address >= base && address - base < size);
            if in_arena { Source::Heap } else { Source::Other }
        }
    }
}

/// Counts one content copy of `len` bytes at `address` on `path`.
#[inline]
pub fn note(path: Path, address: u64, len: u64) {
    #[cfg(feature = "telemetry")]
    on::note(path, address as usize, len);
    #[cfg(not(feature = "telemetry"))]
    let _ = (path, address, len);
}

/// Every counter of this module, for the app's registration.
#[cfg(feature = "telemetry")]
pub fn counters() -> Vec<&'static enginehook_telemetry::Counter> {
    on::GRID.iter().flatten().chain(on::STORES.iter().flatten()).chain([&on::STORE_OVERFLOW]).collect()
}

#[cfg(feature = "telemetry")]
mod on {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use enginehook_telemetry::Counter;

    use super::{Path, Source, classify};

    macro_rules! row {
        ($p:literal) => {
            [
                Counter::new(concat!("content-source/", $p, "/a")),
                Counter::new(concat!("content-source/", $p, "/b")),
                Counter::new(concat!("content-source/", $p, "/token")),
                Counter::new(concat!("content-source/", $p, "/slab")),
                Counter::new(concat!("content-source/", $p, "/heap")),
                Counter::new(concat!("content-source/", $p, "/other")),
            ]
        };
    }

    /// `[path][source]`, in the order of [`Path`] and [`Source`].
    pub(super) static GRID: [[Counter; 6]; 11] = [
        row!("buffer-funnel"),
        row!("buffer-holder"),
        row!("buffer-bvh"),
        row!("buffer-caller"),
        row!("buffer-resource"),
        row!("buffer-streamed"),
        row!("buffer-cpu-written"),
        row!("buffer-readback-slots"),
        row!("buffer-fill-end"),
        row!("texture-linear"),
        row!("texture-window"),
    ];

    macro_rules! store {
        ($n:literal) => {
            [Counter::new(concat!("content-source/store-", $n, "/a")), Counter::new(concat!("content-source/store-", $n, "/b"))]
        };
    }

    /// Slots for the title's 31 stores (and one spare).
    const STORE_SLOTS: usize = 32;

    pub(super) static STORES: [[Counter; 2]; STORE_SLOTS] = [
        store!("00"), store!("01"), store!("02"), store!("03"), store!("04"), store!("05"), store!("06"), store!("07"),
        store!("08"), store!("09"), store!("10"), store!("11"), store!("12"), store!("13"), store!("14"), store!("15"),
        store!("16"), store!("17"), store!("18"), store!("19"), store!("20"), store!("21"), store!("22"), store!("23"),
        store!("24"), store!("25"), store!("26"), store!("27"), store!("28"), store!("29"), store!("30"), store!("31"),
    ];

    /// A chunk of a store past the slots, or booked without a store.
    pub(super) static STORE_OVERFLOW: Counter = Counter::new("content-source/store-none");

    /// The store vtable of each slot, claimed in first-seen order.
    static SLOT_STORE: [AtomicUsize; STORE_SLOTS] = [const { AtomicUsize::new(0) }; STORE_SLOTS];

    fn slot_of(store: usize) -> Option<usize> {
        if store == 0 {
            return None;
        }
        for (slot, held) in SLOT_STORE.iter().enumerate() {
            match held.compare_exchange(0, store, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => {
                    let base = crate::streamed_chunks::gpu::image_base();
                    tracing::info!(
                        slot,
                        store_vtable = %format_args!("title+{:#x}", store.wrapping_sub(base)),
                        "content-source store slot"
                    );
                    return Some(slot);
                }
                Err(current) if current == store => return Some(slot),
                Err(_) => {}
            }
        }
        None
    }

    pub(super) fn note(path: Path, address: usize, len: u64) {
        let source = classify(address);
        GRID[path as usize][source as usize].add(len);
        let column = match source {
            Source::A => 0,
            Source::B | Source::Token => 1,
            _ => return,
        };
        let store = crate::streamed_chunks::store_of(address).unwrap_or(0);
        match slot_of(store) {
            Some(slot) => STORES[slot][column].add(len),
            None => STORE_OVERFLOW.add(len),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_buffer_entry_with_content_at_the_create_has_a_path() {
        use crate::buffer::decode::Entry;
        assert_eq!(Path::of_buffer(Entry::ResourceContent), Some(Path::BufferResource));
        assert_eq!(Path::of_buffer(Entry::StreamedContent), Some(Path::BufferStreamed));
        assert_eq!(Path::of_buffer(Entry::FilledContent), None);
    }

    #[cfg(feature = "telemetry")]
    #[test]
    fn the_grid_follows_the_path_and_source_order() {
        assert_eq!(on::GRID[Path::BufferResource as usize][Source::A as usize].name(), "content-source/buffer-resource/a");
        assert_eq!(on::GRID[Path::TextureWindow as usize][Source::Other as usize].name(), "content-source/texture-window/other");
        assert_eq!(counters().len(), 11 * 6 + 32 * 2 + 1);
    }

    #[cfg(feature = "telemetry")]
    #[test]
    fn an_address_in_no_block_and_no_arena_is_other() {
        assert_eq!(classify(0x1000), Source::Other);
        assert_eq!(classify(crate::streamed_chunks::gpu::TOKEN_BASE), Source::Token);
    }
}
