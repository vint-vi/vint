//! `create/streamed-resource-chunks`: the memory of the streamed resources'
//! chunks.
//!
//! The streaming manager (one per process) gives every resource file it loads
//! a resource map: class-A (virtual) chunks hold the resource's C++ objects,
//! relocated and built in place by the CPU; class-B (physical) chunks hold the
//! bytes the GPU objects are made from (texture bits, buffer data). The engine
//! decides every chunk of one map: a chunk of at most 0x800 bytes goes to the
//! manager's small-chunk slab (`manager + 0xBBF8`), which takes 4 KiB blocks
//! for itself; a larger chunk is asked directly. Both asks went to the
//! DStorage arena, which carves from the console page pool the port does not
//! create.
//!
//! Here every one of those asks is answered by what reads the chunk. A
//! chunk the CPU reads (class A, and class B of the stores the site row
//! lists as CPU stores) is ordinary committed read-write memory (`memory`:
//! one `VirtualAlloc` per block, whole blocks reused by size class). A
//! class-B chunk of any other store has no memory: the engine gets a token
//! ([`gpu`]) and the bytes go from the store on disk into a buffer in video
//! memory ([`fill`]), or nowhere when nothing reads them ([`unwritten`], the
//! stores whose facts were taken at the conversion). Every give-back of the
//! same blocks returns what the ask took:
//!
//! - a slab block (4 KiB), asked by the slab's alloc and freed by its free.
//!
//! Class A is CPU-only. Class B is the source of the GPU objects: in RAM the
//! texture and buffer construct seams copy it once into default-heap
//! objects; behind a token the buffer constructs are views of the chunk's
//! buffer and the texture constructs detile out of it on the GPU.
//! The class is the engine's own argument (`setnb dl` / `[slab+0x30]`,
//! from the chunk's index against the map's class-A count).
//!
//! A chunk can be given back in two pieces. A tail give-back decommits the
//! tail's pages and shortens the booked block; the head give-back later
//! releases the whole allocation. Any other give-back inside a block is a
//! named stop.
//!
//! A chunk between 60 and 64 KiB is cut another way: the second record gets
//! the whole chunk and a page count (`word [map+2]` = kept bytes >> 12), and
//! the engine hands that map to the arena, which gives back the pages past the
//! count. The hook at that jump does the same on the booked block
//! (`page_count`); any other map shape is a named stop with its header and
//! entries.

pub mod gpu;
#[cfg(feature = "telemetry")]
pub mod held;
#[cfg(feature = "telemetry")]
pub mod what_if;
mod consumed;
pub mod fill;
mod index;
mod install;
mod memory;
mod page_count;
mod placed;
mod sums;
mod unwritten;
// The chunk probe (diagnostic build only): `probe`.
#[cfg(feature = "chunk-probe")]
mod probe;
#[cfg(feature = "chunk-probe")]
pub use probe::COUNTERS as PROBE_COUNTERS;
#[cfg(feature = "chunk-probe")]
mod probe_install;
#[cfg(all(test, feature = "chunk-probe"))]
mod tests_probe;
// The chunk probe's forced load (diagnostic build only): `probe_all`.
#[cfg(feature = "chunk-probe-all")]
mod probe_all;
#[cfg(feature = "chunk-probe-all")]
mod probe_all_install;
#[cfg(feature = "chunk-probe-all")]
mod probe_all_run;
#[cfg(feature = "chunk-probe")]
mod probe_readers;
#[cfg(all(test, feature = "chunk-probe-all"))]
mod tests_probe_all;
#[cfg(feature = "chunk-probe-all")]
pub(crate) use probe_all_run::loading_context as probe_all_loading_context;
#[cfg(test)]
pub(crate) mod tests;
#[cfg(test)]
mod tests_placed;
#[cfg(test)]
mod tests_index;
#[cfg(test)]
mod tests_gpu;
#[cfg(test)]
mod tests_fill;
#[cfg(test)]
mod tests_unwritten;
#[cfg(test)]
mod tests_consumed;

use std::collections::BTreeMap;
use std::ffi::c_void;
use std::sync::Condvar;

use enginehook_contract::refusal::{Refusal, Value, hex, stop_with};
use enginehook_telemetry::count;
use enginehook_telemetry::reload::{self, Event, Op};
use windows_sys::Win32::System::Memory::{MEM_DECOMMIT, VirtualFree};

pub use install::{audit, chunk_map_alloc, class_b_written, install, install_table, store_file_types};
pub use page_count::page_count_map;
pub use consumed::{note as texture_copied, particles_placed};
pub use placed::texture_dictionary_placed;
pub use unwritten::{external_slot_taken, unwritten_block_ask};

/// The seam name of the site rows.
pub const SEAM: &str = "create/streamed-resource-chunks";

enginehook_telemetry::counters! {
    pub ALLOC_REQUESTS = "streamed-chunks/alloc-requests";
    pub ALLOC_A = "streamed-chunks/alloc-a";
    pub ALLOC_B = "streamed-chunks/alloc-b";
    pub ALLOC_REFUSED = "streamed-chunks/alloc-refused";
    pub FREE_REQUESTS = "streamed-chunks/free-requests";
    pub FREE_A = "streamed-chunks/free-a";
    pub FREE_B = "streamed-chunks/free-b";
    pub FREE_REFUSED = "streamed-chunks/free-refused";
    // Of free-a/free-b: the tails given back before their head (bytes).
    pub FREE_TAIL = "streamed-chunks/free-tail";
    // The engine heap free of a pointer no allocator owns:
    // requests = in-chunk (a no-op, as the console's resource memory) + refused.
    pub HEAP_FREE_REQUESTS = "streamed-chunks/heap-free-requests";
    pub HEAP_FREE_IN_CHUNK = "streamed-chunks/heap-free-in-chunk";
    pub HEAP_FREE_REFUSED = "streamed-chunks/heap-free-refused";
    // The lock-free index lookup of that free (time per lookup).
    pub HEAP_FREE_LOOKUP = "streamed-chunks/heap-free-lookup";
    // The class-B chunks of a placed texture dictionary (units = chunks):
    // requests = released + kept-slab + refused; released-bytes = the
    // committed bytes given back to the OS.
    pub PLACED_B_REQUESTS = "streamed-chunks/placed-b-requests";
    pub PLACED_B_RELEASED = "streamed-chunks/placed-b-released";
    pub PLACED_B_KEPT_SLAB = "streamed-chunks/placed-b-kept-slab";
    pub PLACED_B_REFUSED = "streamed-chunks/placed-b-refused";
    pub PLACED_B_RELEASED_BYTES = "streamed-chunks/placed-b-released-bytes";
    // A cached block handed out again (units = bytes of the ask): zeroed
    // (larger than `memory::REUSED_AS_IS_PAGES`) or as its last holder left it.
    pub REUSE_ZEROED = "streamed-chunks/reuse-zeroed";
    pub REUSE_AS_IS = "streamed-chunks/reuse-as-is";
    // Of the larger ones, class B the title's reads write whole: not zeroed.
    pub REUSE_LOADED = "streamed-chunks/reuse-loaded";
    // Class-B chunks in VRAM behind a token (units = bytes): asked, given back; and those of CPU-read
    // stores kept in RAM.
    pub GPU_ALLOC = "streamed-chunks/gpu-alloc";
    pub GPU_FREE = "streamed-chunks/gpu-free";
    // Pieces that did not follow the bytes their GPU chunk had read
    // (units = bytes): a chunk read twice, or a read meant for another chunk.
    pub GPU_PIECE_UNORDERED = "streamed-chunks/gpu-piece-unordered";
    pub CPU_STORE_B = "streamed-chunks/cpu-store-b";
    // Class-B chunks of prebuilt acceleration structures, a token without
    // memory (units = bytes).
    pub FACTS_B = "streamed-chunks/facts-b";
    // Blocks asked only as a texture's placement (units = bytes): asked by the engine, answered without memory.
    pub UNWRITTEN_ASKS = "streamed-chunks/unwritten-asks";
    pub UNWRITTEN_B = "streamed-chunks/unwritten-b";
    // Particle assets placed; units = the texture bytes given back to the OS.
    pub CONSUMED_BYTES = "streamed-chunks/particle-textures-released-bytes";
    // Place write-backs answered as no-ops (units = maps).
    pub B_WRITTEN = "streamed-chunks/b-written";
    // Class-B entries of a placed texture dictionary that are GPU chunks: their
    // buffers are given back there (not in gpu-free).
    pub PLACED_B_GPU = "streamed-chunks/placed-b-gpu";
}

/// The bytes of one slab block: the slab asks `0x1000` (`mov ecx, 1000h`) and
/// gives the same back (`mov edx, 1000h`).
pub const SLAB_BLOCK: usize = 0x1000;

const UNEXPECTED_CLASS: Refusal = Refusal::new("streamed-chunks-unexpected-class");
const ZERO_SIZE: Refusal = Refusal::new("streamed-chunks-zero-size");
const SLAB_BLOCK_SIZE: Refusal = Refusal::new("streamed-chunks-slab-block-size");
const OS_REFUSED: Refusal = Refusal::new("streamed-chunks-os-refused");
const UNKNOWN_BASE: Refusal = Refusal::new("streamed-chunks-unknown-base");
const SIZE_MISMATCH: Refusal = Refusal::new("streamed-chunks-size-mismatch");
const CLASS_MISMATCH: Refusal = Refusal::new("streamed-chunks-class-mismatch");
const KIND_MISMATCH: Refusal = Refusal::new("streamed-chunks-kind-mismatch");
const OS_RELEASE_FAILED: Refusal = Refusal::new("streamed-chunks-os-release-failed");
/// A give-back inside a booked block that does not end at the block's end.
const INNER_NOT_TAIL: Refusal = Refusal::new("streamed-chunks-inner-not-tail");
const OS_DECOMMIT_FAILED: Refusal = Refusal::new("streamed-chunks-os-decommit-failed");
/// The engine heap free got a pointer no allocator and no live chunk owns.
const HEAP_FREE_UNOWNED: Refusal = Refusal::new("title-heap-free-unowned-pointer");

/// The chunk class the engine passes.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Class {
    /// Class A (virtual): the resource's objects, CPU-only.
    Objects,
    /// Class B (physical): the GPU objects' source bytes, in RAM or behind a
    /// token in video memory ([`Home`]).
    Staging,
}

impl Class {
    /// The engine's class byte: 0 = A, 1 = B. Anything else is refused.
    pub fn decode(class: u32) -> Result<Class, Refusal> {
        match class & 0xFF {
            0 => Ok(Class::Objects),
            1 => Ok(Class::Staging),
            _ => Err(UNEXPECTED_CLASS),
        }
    }
}

/// Which engine ask made the block; its give-back must be the same kind.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// A chunk asked directly by the engine.
    Chunk,
    /// A 4 KiB block of the small-chunk slab.
    SlabBlock,
}

/// Where a block's bytes are.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Home {
    /// Committed memory of this seam at the block's base.
    Ram,
    /// A GPU chunk before its first read: a token, no buffer yet ([`fill`]).
    Asked,
    /// A GPU chunk: the booked VRAM buffer behind the token base ([`gpu`]).
    Vram(enginehook_core::resources::Key),
    /// A token with nothing behind it: a texture's placement nobody reads or
    /// writes ([`unwritten`]), or a texture dictionary's chunk once its
    /// textures are made ([`placed`]).
    Nowhere,
    /// A token with nothing behind it whose readers are answered from what
    /// the conversion kept ([`crate::packed_bvh`]).
    Facts,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Block {
    size: usize,
    class: Class,
    kind: Kind,
    generation: u64,
    /// The pages the allocation committed ([`memory::take`]).
    committed: usize,
    /// No page of it was decommitted: reusable whole once given back.
    whole: bool,
    /// Class B whose pages went back after its texture dictionary's place
    /// (`placed`): still booked, released at the engine's give-back.
    released: bool,
    /// Pages in its middle given back ([`consumed`]).
    dropped: usize,
    /// Class B of a store whose texture bytes go at its place ([`consumed`]).
    textures: bool,
    /// Where the block's bytes are.
    home: Home,
    /// What the reads put into a GPU chunk.
    fill: fill::Fill,
    /// The store vtable of the map that asked it (0: none, e.g. a slab
    /// block): the measuring build's per-store content-source counters.
    #[cfg(feature = "telemetry")]
    store: usize,
}

impl Block {
    /// Its base is an address of this seam's memory, not a token.
    fn in_ram(&self) -> bool {
        self.home == Home::Ram
    }

    /// Committed bytes: one whose tail went back counts what it keeps.
    fn ram_bytes(&self) -> usize {
        if self.whole {
            self.committed * memory::PAGE
        } else if self.dropped != 0 {
            (self.committed - self.dropped) * memory::PAGE
        } else {
            self.size.next_multiple_of(memory::PAGE)
        }
    }
}

struct Book {
    /// Ordered by base: a tail give-back finds the block that holds it.
    /// Every change of a block's pages goes through [`Book::reindex`] or
    /// [`Book::remove`], which keep [`INDEX`] in step under the same lock.
    /// A block is written through [`Book::change`] alone: [`Book::sums`].
    live: BTreeMap<usize, Block>,
    /// What the reports ask of all of `live`, kept at each change.
    sums: sums::Sums,
    next_generation: u64,
    /// The token slots of GPU chunks.
    slots: gpu::Slots,
    /// The byte ranges of live blocks a texture's create has copied, by base
    /// ([`consumed`]).
    consumed: BTreeMap<usize, Vec<(usize, usize)>>,
    /// The bases of live RAM blocks with pages on their way back to the OS
    /// ([`return_pages`]); one entry per decommit under way, nearly always
    /// empty.
    leaving: Vec<usize>,
}

/// The book's lock-free address index (`index`): the pointer queries of the
/// title heap free read it without the lock.
static INDEX: index::Index = index::Index::new();

impl Book {
    /// Books a block and indexes its pages; a refusal books nothing.
    fn insert(&mut self, base: usize, block: Block) -> Result<(), Refusal> {
        if !block.in_ram() {
            gpu::INDEX.publish(base, pages(block.size) * 0x1000);
            self.live.insert(base, block);
            return Ok(());
        }
        INDEX.publish_block(base, page_end(base, block.size), block.committed * memory::PAGE, block.class, block.kind == Kind::SlabBlock)?;
        self.sums.add(&block);
        self.live.insert(base, block);
        Ok(())
    }

    /// Writes a live block, `None` when `base` has none: the one way to, so
    /// that the sums follow whatever `f` changes of it.
    fn change<R>(&mut self, base: usize, f: impl FnOnce(&mut Block) -> R) -> Option<R> {
        let block = self.live.get_mut(&base)?;
        self.sums.sub(block);
        let out = f(block);
        self.sums.add(block);
        Some(out)
    }

    /// Rewrites the index of a live block after its size changed (a tail
    /// cut): its granules now end at the new page end, or hold nothing.
    fn reindex(&self, base: usize) {
        let Some(block) = self.live.get(&base) else { return };
        if !block.in_ram() {
            return;
        }
        let span = block.committed * memory::PAGE;
        let end = page_end(base, block.size);
        if end == base || INDEX.publish_block(base, end, span, block.class, block.kind == Kind::SlabBlock).is_err() {
            // A shorter block of an indexed one always fits; an empty one
            // holds no address.
            INDEX.clear(base, span);
        }
    }

    /// Unbooks a block and clears its granules (before its memory is reused).
    fn remove(&mut self, base: usize) -> Option<Block> {
        let block = self.live.remove(&base)?;
        if !block.in_ram() {
            gpu::INDEX.clear(base);
            if block.home == Home::Facts {
                crate::packed_bvh::unbind(base);
            }
            if gpu::is_token(base) {
                self.slots.give(gpu::slot_of(base) as u32);
            }
            return Some(block);
        }
        self.sums.sub(&block);
        INDEX.clear(base, block.committed * memory::PAGE);
        if block.textures {
            self.consumed.remove(&base);
        }
        // A probed chunk leaves the probe's list before its pages go back.
        #[cfg(feature = "chunk-probe")]
        probe::forget(base);
        Some(block)
    }
}

/// Every live block by its base: an address this seam got from the OS, or a
/// token ([`gpu`]).
static BOOK: enginehook_telemetry::lock::TimedMutex<Option<Book>> = enginehook_telemetry::lock::TimedMutex::new(&BOOK_LOCK, None);
/// Per streamed chunk ask and give-back.
static BOOK_LOCK: enginehook_telemetry::lock::LockStats = enginehook_telemetry::lock::LockStats::new("adapter/streamed-chunks-book");

fn with_book<R>(f: impl FnOnce(&mut Book) -> R) -> R {
    with_book_settled(&[], f)
}

/// Blocks [`each_live`] reads per hold of the book's lock.
#[cfg(feature = "telemetry")]
const CENSUS_RUN: usize = 256;

/// Shows `f` every live block, in address order: the measuring build's list
/// of blocks every 30 s ([`ram_blocks`]), the one report that still walks
/// the book (the sums are [`Book::sums`]). The lock is taken for
/// [`CENSUS_RUN`] blocks at a time and given back in between. The answer is
/// not one moment of the book: a block booked or given back between two runs
/// is counted or not by where its base lies. With nothing else changing the
/// book it is exact.
#[cfg(feature = "telemetry")]
fn each_live(mut f: impl FnMut(usize, &Block)) {
    let mut from = 0;
    loop {
        let next = with_book(|book| {
            let mut run = book.live.range(from..);
            for (&base, block) in run.by_ref().take(CENSUS_RUN) {
                f(base, block);
            }
            run.next().map(|(&base, _)| base)
        });
        match next {
            Some(base) => from = base,
            None => return,
        }
    }
}

/// Told when pages of a live block have gone back ([`return_pages`]).
static RETURNED: Condvar = Condvar::new();

/// [`with_book`] once no block of `bases` has pages on their way back to the
/// OS: the callers that take a block out of the book, after which its memory
/// is released or reused. A decommit is a system call and runs with the lock
/// dropped; the block it works on stays booked until it has ended, so its
/// address range stays this seam's reservation and nobody else can be given
/// it in between. Nothing commits pages of a live block again
/// ([`memory::take`] alone commits, a new or a given-back block), so the
/// decommit only ever takes pages the book has already written off.
fn with_book_settled<R>(bases: &[usize], f: impl FnOnce(&mut Book) -> R) -> R {
    let mut guard = BOOK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    while guard.as_ref().is_some_and(|book| bases.iter().any(|base| book.leaving.contains(base))) {
        guard = RETURNED.wait(guard).unwrap_or_else(|poisoned| poisoned.into_inner());
    }
    let book = guard.get_or_insert_with(|| Book {
        live: BTreeMap::new(),
        next_generation: 1,
        slots: gpu::Slots::default(),
        consumed: BTreeMap::new(),
        leaving: Vec::new(),
        sums: sums::Sums::default(),
    });
    f(book)
}

/// Decommits `ranges` (`(address, bytes)`) of the live block at `head`, which
/// the book wrote off and whose base it put in [`Book::leaving`] under the
/// lock the caller has just dropped; then lets the block's give-back go on.
/// The system call is made with no lock held: every ask, give-back and read
/// of another chunk goes on meanwhile.
fn return_pages(head: usize, ranges: &[(usize, usize)]) -> Result<(), Refusal> {
    // SAFETY: committed pages of an allocation this seam made and still
    // books (`with_book_settled`), which the book no longer counts.
    let failed = ranges.iter().any(|&(at, bytes)| unsafe { VirtualFree(at as *mut c_void, bytes, MEM_DECOMMIT) } == 0);
    with_book(|book| {
        if let Some(at) = book.leaving.iter().position(|&base| base == head) {
            book.leaving.swap_remove(at);
        }
    });
    RETURNED.notify_all();
    if failed { Err(OS_DECOMMIT_FAILED) } else { Ok(()) }
}

fn count_alloc(class: Class, _size: usize) {
    match class {
        Class::Objects => count!(ALLOC_A, _size),
        Class::Staging => count!(ALLOC_B, _size),
    }
}

fn count_free(class: Class, _size: usize) {
    match class {
        Class::Objects => count!(FREE_A, _size),
        Class::Staging => count!(FREE_B, _size),
    }
}

/// The reload trace's record of a new class-B chunk, or of a class-A one large
/// enough to be zeroed on reuse, with the store it is for (its address in the
/// title's image).
fn trace_made(class: Class, base: usize, size: usize, card: bool) {
    #[cfg(feature = "telemetry")]
    if class == Class::Staging || size > memory::REUSED_AS_IS_PAGES * memory::PAGE {
        let store = gpu::current_store().wrapping_sub(gpu::image_base()) as u64;
        reload::record(Event { what: base as u64, a: size as u64, extra: trace_place(class, card), d: store, ..Event::new(Op::ChunkMade) });
    }
    #[cfg(not(feature = "telemetry"))]
    let _ = (class, base, size, card);
}

/// Where a chunk is, as the reload trace writes it: 0 class B in RAM, 1 class
/// B on the card, 2 class A.
fn trace_place(class: Class, card: bool) -> u8 {
    match class {
        Class::Staging => u8::from(card),
        Class::Objects => 2,
    }
}

/// The place a zeroed block of `class` is measured under.
fn zero_site(class: Class) -> enginehook_telemetry::zeroed::Site {
    match class {
        Class::Staging => enginehook_telemetry::zero_site!(STREAMED_CONTENT),
        Class::Objects => enginehook_telemetry::zero_site!(STREAMED_OBJECTS),
    }
}

/// Commits and books one block. `Err` is the named refusal, nothing booked.
pub fn alloc(size: usize, class: u32, kind: Kind) -> Result<*mut c_void, Refusal> {
    let class = Class::decode(class)?;
    if size == 0 {
        return Err(ZERO_SIZE);
    }
    if kind == Kind::SlabBlock && size != SLAB_BLOCK {
        return Err(SLAB_BLOCK_SIZE);
    }
    // The OS call (or the reuse and its zeroing) runs before the book's
    // lock: the lock covers the map insert only. 4 KiB aligned at least, as
    // the slab and the streamer's tail cut need.
    let loaded = class == Class::Staging && kind == Kind::Chunk && gpu::loads_whole();
    let (base, committed) = if loaded { memory::take_loaded(size) } else { memory::take(pages(size), zero_site(class)) }?;
    let booked = with_book(|book| {
        let generation = book.next_generation;
        book.next_generation += 1;
        book.insert(
            base,
            Block {
                size,
                class,
                kind,
                generation,
                committed,
                whole: true,
                released: false,
                dropped: 0,
                textures: class == Class::Staging && kind == Kind::Chunk && gpu::releases_textures(),
                home: Home::Ram,
                fill: fill::Fill::default(),
                #[cfg(feature = "telemetry")]
                store: gpu::current_store(),
            },
        )
    });
    if let Err(refusal) = booked {
        memory::give(base, committed, true)?;
        return Err(refusal);
    }
    count_alloc(class, size);
    trace_made(class, base, size, false);
    Ok(base as *mut c_void)
}

/// Books one GPU chunk of `size` bytes behind a token. Its first read takes
/// the buffer ([`fill`]).
pub fn alloc_gpu(size: usize) -> Result<usize, Refusal> {
    if size == 0 {
        return Err(ZERO_SIZE);
    }
    if size > gpu::MAX_CHUNK {
        return Err(gpu::TOO_LARGE);
    }
    let base = book_token(size, Home::Asked)?;
    count!(ALLOC_B, size);
    count!(GPU_ALLOC, size);
    trace_made(Class::Staging, base, size, true);
    Ok(base)
}

/// Books one chunk of `size` bytes nobody writes or reads ([`unwritten`]): a
/// token, no memory and no buffer.
pub fn alloc_nowhere(size: usize) -> Result<usize, Refusal> {
    if size == 0 {
        return Err(ZERO_SIZE);
    }
    if size > gpu::MAX_CHUNK {
        return Err(gpu::TOO_LARGE);
    }
    let base = book_token(size, Home::Nowhere)?;
    count!(ALLOC_B, size);
    count!(UNWRITTEN_B, size);
    Ok(base)
}

/// Books one chunk of `size` bytes of prebuilt acceleration structures
/// ([`crate::packed_bvh`]): a token, no memory and no buffer.
pub fn alloc_facts(size: usize) -> Result<usize, Refusal> {
    if size == 0 {
        return Err(ZERO_SIZE);
    }
    if size > gpu::MAX_CHUNK {
        return Err(gpu::TOO_LARGE);
    }
    let base = book_token(size, Home::Facts)?;
    count!(ALLOC_B, size);
    count!(FACTS_B, size);
    Ok(base)
}

/// Books a class-B chunk behind the next token.
fn book_token(size: usize, home: Home) -> Result<usize, Refusal> {
    with_book(|book| {
        let slot = book.slots.take()?;
        let base = gpu::token(slot);
        let generation = book.next_generation;
        book.next_generation += 1;
        book.insert(
            base,
            Block {
                size,
                class: Class::Staging,
                kind: Kind::Chunk,
                generation,
                committed: pages(size),
                whole: false,
                released: false,
                dropped: 0,
                textures: false,
                home,
                fill: fill::Fill::default(),
                #[cfg(feature = "telemetry")]
                store: gpu::current_store(),
            },
        )?;
        Ok(base)
    })
}

/// The GPU chunk holding `address .. address + len`: its buffer and the offset
/// of `address` in it. `None` when `address` is no token; a token range not
/// inside one live chunk is [`gpu::OUTSIDE`], one of a chunk without bytes
/// (yet) [`gpu::NO_CONTENT`].
pub fn gpu_range(address: usize, len: u64) -> Result<Option<(enginehook_core::resources::Key, u64)>, Refusal> {
    if !gpu::is_token(address) {
        return Ok(None);
    }
    with_book(|book| {
        let (base, block) = container(book, address).ok_or(gpu::OUTSIDE)?;
        let offset = (address - base) as u64;
        let key = match block.home {
            Home::Vram(key) => key,
            Home::Asked | Home::Facts | Home::Nowhere => return Err(gpu::NO_CONTENT),
            Home::Ram => return Err(gpu::OUTSIDE),
        };
        if offset.checked_add(len).is_none_or(|end| end > block.size as u64) {
            return Err(gpu::OUTSIDE);
        }
        Ok(Some((key, offset)))
    })
}

/// The 4 KiB pages a size covers.
const fn pages(size: usize) -> usize {
    size.div_ceil(0x1000)
}

/// The end of a block's last page.
const fn page_end(base: usize, size: usize) -> usize {
    base + pages(size) * 0x1000
}

/// The live block whose pages hold `address` and starts below it (a tail
/// give-back: its own base is never booked).
fn holder(book: &Book, address: usize) -> Option<(usize, Block)> {
    book.live
        .range(..address)
        .next_back()
        .filter(|(base, block)| address < page_end(**base, block.size))
        .map(|(base, block)| (*base, *block))
}

/// The live block whose pages hold `address`, its own base included (the
/// console's free tests `base <= pointer < end`, 0x3b55..0x3b87).
fn container(book: &Book, address: usize) -> Option<(usize, Block)> {
    book.live
        .range(..=address)
        .next_back()
        .filter(|(base, block)| address < page_end(**base, block.size))
        .map(|(base, block)| (*base, *block))
}

/// What a give-back released.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Released {
    /// The whole allocation, base given back.
    Block,
    /// The tail of a block, cut by the streamer's completion; the head stays booked.
    Tail,
}

/// What a whole give-back hands to [`memory::give`] once the book's lock is
/// dropped: `(committed pages, whole)`. A tail's whole pages are decommitted
/// after the lock too; its head's give-back waits for that
/// ([`with_book_settled`]), so the decommit can never race the head's release
/// and reuse.
type Give = Option<Return>;

/// What a whole give-back returns once the book's lock is dropped.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Return {
    /// Committed pages to [`memory::give`] `(pages, whole)`.
    Os(usize, bool),
    /// A GPU chunk's buffer to the `ResourceBook`, with the name of what it
    /// holds when it holds all of it.
    Gpu(enginehook_core::resources::Key, Option<enginehook_core::resources::Content>),
    /// A GPU chunk nothing was read into.
    Unread,
    /// The whole pages of a tail to [`return_pages`]: `(head, first, bytes)`.
    Pages(usize, usize, usize),
}

/// Releases one block, or the tail of one. The book records the give-back
/// under its lock (checks first, nothing changed on a refusal); a whole
/// block goes back after the lock is dropped.
pub fn release(base: usize, size: usize, class: u32, kind: Kind) -> Result<Released, Refusal> {
    let class = Class::decode(class)?;
    let (released, give) = with_book_settled(&[base], |book| book_release(book, base, size, class, kind))?;
    if released == Released::Block && (class == Class::Staging || kind == Kind::Chunk) {
        reload::record(Event { what: base as u64, a: size as u64, extra: trace_place(class, gpu::is_token(base)), ..Event::new(Op::ChunkGone) });
    }
    match give {
        Some(Return::Os(committed, whole)) => memory::give(base, committed, whole)?,
        Some(Return::Gpu(key, name)) => {
            let owner = crate::device::owner().ok_or(gpu::NO_DEVICE)?;
            give_back_buffer(owner, key, name, size as u64)?;
            count!(GPU_FREE, size);
        }
        Some(Return::Unread) => count!(GPU_FREE, size),
        Some(Return::Pages(head, first, bytes)) => return_pages(head, &[(first, bytes)])?,
        None => {}
    }
    count_free(class, size);
    if released == Released::Tail {
        count!(FREE_TAIL, size);
    }
    Ok(released)
}

/// The buffer of a chunk the engine gave back: one that holds a whole named
/// content, proven on the card, stays in the book for the next ask of it
/// (nobody writes it: a chunk's views have no write access). Any other goes
/// after its last GPU consumer: the book waits every booked copy read, the
/// engine queues' issued values and the last buffer view over the chunk.
fn give_back_buffer(
    owner: &crate::device::DeviceOwner,
    key: enginehook_core::resources::Key,
    name: Option<enginehook_core::resources::Content>,
    size: u64,
) -> Result<(), Refusal> {
    match name {
        Some(name) if owner.book().ready(key)? => crate::dstorage::retention::keep(owner, key, name, size),
        _ => owner.book().release(key, enginehook_core::resources::QueueUse::NONE),
    }
}

fn book_release(book: &mut Book, base: usize, size: usize, class: Class, kind: Kind) -> Result<(Released, Give), Refusal> {
        let Some(block) = book.live.get(&base).copied() else {
            return book_tail(book, base, size, class, kind);
        };
        if block.kind != kind {
            return Err(KIND_MISMATCH);
        }
        // The original give-back (the console memory API) is page granular, and the
        // engine's size field may change below a page between ask and give-back
        // (live: asked 156720, given back 156712, same map entry): the block is the
        // same when the pages are.
        if pages(block.size) != pages(size) {
            return Err(SIZE_MISMATCH);
        }
        if block.class != class {
            return Err(CLASS_MISMATCH);
        }
        book.remove(base);
        let give = match block.home {
            Home::Vram(key) => Some(Return::Gpu(key, block.fill.whole(block.size))),
            Home::Asked => Some(Return::Unread),
            Home::Ram => Some(Return::Os(block.committed, block.whole)),
            Home::Nowhere | Home::Facts => None,
        };
        Ok((Released::Block, give))
}

/// The tail `base .. base + size` of a booked chunk: it must end at the
/// chunk's last page (the engine hands over `page end - kept`).
fn book_tail(
    book: &mut Book,
    base: usize,
    size: usize,
    class: Class,
    kind: Kind,
) -> Result<(Released, Give), Refusal> {
    let (head, block) = holder(book, base).ok_or(UNKNOWN_BASE)?;
    if !block.in_ram() {
        return Err(gpu::TAIL);
    }
    if block.kind != kind || kind != Kind::Chunk {
        return Err(KIND_MISMATCH);
    }
    if block.class != class {
        return Err(CLASS_MISMATCH);
    }
    let end = page_end(head, block.size);
    if size == 0 || base.checked_add(size) != Some(end) {
        return Err(INNER_NOT_TAIL);
    }
    // The pages wholly in the tail go back to the OS, once the lock is
    // dropped; a page shared with the head stays committed until the head is
    // given back.
    let first = base.next_multiple_of(0x1000);
    book.change(head, |live| {
        live.size = base - head;
        live.whole &= first >= end;
    });
    book.reindex(head);
    if first >= end {
        return Ok((Released::Tail, None));
    }
    book.leaving.push(head);
    Ok((Released::Tail, Some(Return::Pages(head, first, end - first))))
}

/// RAM bytes currently booked, per class `(A, B)` (GPU chunks hold none).
pub fn booked_bytes() -> (usize, usize) {
    with_book(|book| book.sums.booked())
}

/// Commit of the chunks, per use: class A, class B still held in RAM, and the
/// blocks waiting for reuse. A block whose tail went back counts what it
/// keeps, and one whose pages were released counts nothing. Read by the
/// memory watcher, and by the telemetry build once a second: sums the book
/// keeps, no walk ([`Book::sums`]).
pub fn committed_bytes() -> (usize, usize, usize) {
    let (a, b) = with_book(|book| book.sums.committed());
    (a, b, memory::cached_bytes())
}

/// The generation of a live block (tests and stop fields).
pub fn generation(base: usize) -> Option<u64> {
    with_book(|book| book.live.get(&base).map(|block| block.generation))
}

/// The booked size and class byte of a live block (stop fields).
fn booked(base: usize) -> (u64, u64) {
    with_book(|book| {
        book.live.get(&base).map_or((0, u64::MAX), |block| {
            (
                block.size as u64,
                if block.class == Class::Objects { 0 } else { 1 },
            )
        })
    })
}

/// The nearest live block below `address` (stop fields): its base, page end
/// and kind, `(0, 0, "none")` when there is none.
fn below(address: usize) -> (u64, u64, &'static str) {
    with_book(|book| {
        book.live
            .range(..address)
            .next_back()
            .map_or((0, 0, "none"), |(base, block)| {
                (
                    *base as u64,
                    page_end(*base, block.size) as u64,
                    kind_name(block.kind),
                )
            })
    })
}

fn ask(size: usize, class: u32, kind: Kind) -> *mut c_void {
    count!(ALLOC_REQUESTS);
    alloc(size, class, kind).unwrap_or_else(|refusal| {
        count!(ALLOC_REFUSED);
        stop_with(
            SEAM,
            refusal,
            &[
                ("size", Value::U(size as u64)),
                ("class", Value::U(u64::from(class))),
                ("kind", Value::Name(kind_name(kind))),
            ],
        )
    })
}

fn give_back(base: usize, size: usize, class: u32, kind: Kind) {
    count!(FREE_REQUESTS);
    if let Err(refusal) = release(base, size, class, kind) {
        count!(FREE_REFUSED);
        let generation = generation(base).unwrap_or(0);
        let (booked_size, booked_class) = booked(base);
        let (below_base, below_end, below_kind) = below(base);
        let frames = enginehook_seam::stack::title_chain_here(10);
        stop_with(
            SEAM,
            refusal,
            &[
                ("base", hex(base as u64)),
                ("size", Value::U(size as u64)),
                ("class", Value::U(u64::from(class))),
                ("kind", Value::Name(kind_name(kind))),
                ("generation", Value::U(generation)),
                ("booked_size", Value::U(booked_size)),
                ("booked_class", Value::U(booked_class)),
                ("below_base", hex(below_base)),
                ("below_end", hex(below_end)),
                ("below_kind", Value::Name(below_kind)),
                ("title_frames", Value::Show(&frames)),
            ],
        )
    }
}

const fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Chunk => "chunk",
        Kind::SlabBlock => "slab-block",
    }
}

/// Class A is RAM; class B is RAM for a CPU-read store, a token without memory
/// for prebuilt acceleration structures, a GPU chunk for every other store
/// ([`gpu::placement`]) and nothing for a texture's placement ([`unwritten`]).
pub extern "system" fn chunk_alloc(size: usize, class: u32) -> *mut c_void {
    if class & 0xFF != 1 {
        return ask(size, class, Kind::Chunk);
    }
    if unwritten::asked() {
        count!(ALLOC_REQUESTS);
        return alloc_nowhere(size).unwrap_or_else(|refusal| refuse_ask(refusal, size, class)) as *mut c_void;
    }
    let placement = gpu::placement().unwrap_or_else(|refusal| refuse_ask(refusal, size, class));
    match placement {
        gpu::Placement::Cpu => {
            count!(CPU_STORE_B, size);
            ask(size, class, Kind::Chunk)
        }
        gpu::Placement::Facts => {
            count!(ALLOC_REQUESTS);
            alloc_facts(size).unwrap_or_else(|refusal| refuse_ask(refusal, size, class)) as *mut c_void
        }
        gpu::Placement::Gpu => {
            count!(ALLOC_REQUESTS);
            alloc_gpu(size).unwrap_or_else(|refusal| refuse_ask(refusal, size, class)) as *mut c_void
        }
    }
}

#[cold]
#[inline(never)]
fn refuse_ask(refusal: Refusal, size: usize, class: u32) -> ! {
    count!(ALLOC_REFUSED);
    stop_with(SEAM, refusal, &[("size", Value::U(size as u64)), ("class", Value::U(u64::from(class))), ("kind", Value::Name("gpu-chunk"))])
}

pub extern "system" fn slab_block_alloc(size: usize, class: u32) -> *mut c_void {
    ask(size, class, Kind::SlabBlock)
}

pub extern "system" fn chunk_free(base: usize, size: usize, class: u32) {
    give_back(base, size, class, Kind::Chunk)
}

pub extern "system" fn slab_block_free(base: usize, size: usize, class: u32) {
    give_back(base, size, class, Kind::SlabBlock)
}

/// Whether `pointer` lies in a live block's pages, its base included (the
/// block's base, page end and class when it does).
/// Lock-free (`index`): the answer is the book's state at the lookup.
#[inline]
pub fn holds(pointer: usize) -> Option<(usize, usize, Class)> {
    INDEX.find(pointer).or_else(|| gpu::INDEX.find(pointer))
}

/// The blocks kept for reuse, by base: no chunk of theirs lives.
pub fn kept_for_reuse() -> Vec<usize> {
    memory::cached_blocks()
}

/// What a destination address is to this seam.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Target {
    /// A token of the GPU chunks' space ([`gpu`]): no memory behind it.
    Gpu,
    /// Inside a live block in RAM, of this class and kind.
    Ram(Class, Kind),
    /// No block of this seam.
    NotOurs,
}

/// What `address` is (lock-free): the one answer for a read that must
/// decide where its bytes go.
#[inline]
pub fn target_of(address: usize) -> Target {
    if gpu::is_token(address) {
        return Target::Gpu;
    }
    block_of(address).map_or(Target::NotOurs, |(class, kind)| Target::Ram(class, kind))
}

/// The class and kind of the live block that holds `pointer` (lock-free,
/// as [`holds`]): a slab block's small chunks may be of either class.
#[inline]
pub fn block_of(pointer: usize) -> Option<(Class, Kind)> {
    INDEX.find_block(pointer).map(|((_, _, class), slab)| (class, if slab { Kind::SlabBlock } else { Kind::Chunk }))
}

/// The store vtable booked with the live block that holds `pointer` (0
/// when the block's ask had none). Takes the book's lock: the measuring
/// build only, once per content copy from a chunk (`content_source`).
#[cfg(feature = "telemetry")]
pub fn store_of(pointer: usize) -> Option<usize> {
    with_book(|book| {
        let (base, block) = book.live.range(..=pointer).next_back()?;
        (pointer < base + block.size.max(1)).then_some(block.store)
    })
}

/// A chunk kept in RAM (the measuring build's reader sample).
#[cfg(feature = "telemetry")]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct RamBlock {
    pub base: usize,
    /// Committed.
    pub bytes: usize,
    /// The store vtable's offset in the title's image (0: asked by none).
    pub store: usize,
    /// The file type of the store's module, once a map of it was asked.
    pub file_type: Option<u32>,
    /// A 4 KiB block of the small-chunk slab: it holds chunks of any store.
    pub slab: bool,
    pub generation: u64,
}

/// Every block of `class` whose pages are in RAM, in address order. Takes the
/// book's lock in runs ([`each_live`]): the measuring build only, every 30 s.
#[cfg(feature = "telemetry")]
pub fn ram_blocks(class: Class) -> Vec<RamBlock> {
    let image = gpu::image_base();
    let types = held::file_types();
    let mut kept = Vec::new();
    each_live(|base, b| {
        if b.class == class && b.in_ram() && !b.released {
            kept.push(RamBlock {
                base,
                bytes: b.ram_bytes(),
                store: if b.store == 0 { 0 } else { b.store.wrapping_sub(image) },
                file_type: types.get(&b.store).copied(),
                slab: b.kind == Kind::SlabBlock,
                generation: b.generation,
            });
        }
    });
    kept
}

/// The nearest live block at or above `address` (stop fields): its base and
/// kind, `(0, "none")` when there is none.
fn above(address: usize) -> (u64, &'static str) {
    with_book(|book| {
        book.live
            .range(address..)
            .next()
            .map_or((0, "none"), |(base, block)| {
                (*base as u64, kind_name(block.kind))
            })
    })
}

/// The engine heap free after neither the thread's allocator nor any
/// registered one owned `pointer`, entered from a stub in place of the
/// engine's trap. The console's free returned for a pointer to resource
/// memory, which the streamer owns and gives back itself (an in-place
/// `atArray` of a placed resource that grows or resets frees its old
/// storage). The port's
/// resource memory is this seam's blocks: a pointer in one, its base
/// included (an array whose storage starts a chunk), is the same no-op;
/// anything else is a named stop with the free's caller and the title
/// return addresses above it.
///
/// `returns` is the free's return slot on the title stack (`rsp+48h` of
/// 0x3ab0's frame, the stub's `lea rdx`).
pub extern "system" fn heap_free_unowned(pointer: usize, returns: *const usize) {
    count!(HEAP_FREE_REQUESTS);
    if enginehook_telemetry::timed!(HEAP_FREE_LOOKUP, holds(pointer)).is_some() {
        count!(HEAP_FREE_IN_CHUNK);
        return;
    }
    count!(HEAP_FREE_REFUSED);
    let (below_base, below_end, below_kind) = below(pointer);
    let (above_base, above_kind) = above(pointer);
    // SAFETY: the stub passes the free's return slot on the live title
    // stack of this thread (null only from tests).
    let caller = if returns.is_null() {
        0
    } else {
        // SAFETY: `returns` is not null here: it is the free's return slot, as stated above.
        unsafe { returns.read() }
    };
    let caller = enginehook_seam::stack::describe(caller);
    // The stub has no unwind data: the return addresses are read from the
    // title stack above the free's frame.
    let frames = enginehook_seam::stack::title_returns_above(returns as usize, 12);
    stop_with(
        SEAM,
        HEAP_FREE_UNOWNED,
        &[
            ("pointer", hex(pointer as u64)),
            ("owner", Value::Name("no-title-allocator-no-live-chunk")),
            ("caller", Value::Show(&caller)),
            ("below_base", hex(below_base)),
            ("below_end", hex(below_end)),
            ("below_kind", Value::Name(below_kind)),
            ("above_base", hex(above_base)),
            ("above_kind", Value::Name(above_kind)),
            ("title_returns", Value::Show(&frames)),
        ],
    )
}
