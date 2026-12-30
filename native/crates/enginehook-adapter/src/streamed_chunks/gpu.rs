//! Class-B chunks in VRAM.
//!
//! A class-B chunk of a store whose GPU content no CPU code reads is one
//! DEFAULT-heap buffer booked in the `ResourceBook`, taken at the read of its
//! first piece ([`super::fill`]); DirectStorage writes the pieces there
//! (GDeflate, decompressed on the GPU); the buffer constructs are views of it
//! and the texture constructs detile from it on the GPU. The engine still
//! needs an address for the chunk: its own bookkeeping only stores it,
//! relocates by `dest - source` and carves slab chunks by arithmetic, so it
//! gets a **token**, a non-canonical address with no memory behind it. Any CPU
//! dereference of a token faults at the reading instruction (`#GP`), loudly,
//! never a silent read; the crash loader names the instruction.
//!
//! - Token space: `TOKEN_BASE + slot << 28`, slot < [`SLOTS`], the upper half
//!   of the 48-bit space `[2^47, 2^48)`: every address of it is non-canonical
//!   (bit 47 set, bits 48..63 clear). A chunk is at most 256 MiB
//!   ([`MAX_CHUNK`]); a slot is taken again only after every other slot
//!   ([`Slots`]).
//! - Why the low 48 bits: the engine keeps every chunk's address a second
//!   time, packed, in the resource's page map. The resource constructor writes
//!   `address | size code` (a chunk below 0xF001 bytes:
//!   `(size & 0xFFF0) << 44`, bits 48..59; a larger one: 64 KiB units in the
//!   low 16 bits and bit 63), and the store's map query (module slot `+0x70`)
//!   unpacks it with `& 0xFFFF_FFFF_FFF0` (small) or `& 0x7FFF_FFFF_FFFF_0000`
//!   (large). Both remove paths rebuild the record's map from it before the
//!   give-back, so a token must keep every bit it has inside bits 16..47
//!   ([`PAGE_MAP_ADDRESS_BITS`]). The earlier bit-62 tokens lost their tag
//!   there and came back as `slot << 32`
//!   (`streamed-chunks-unknown-base base=0xd400000000`).
//! - The lock-free token index ([`find`]) answers `holds` for a token the way
//!   the granule index answers a RAM block.
//! - The store of the chunk ask: the hook of the map ask (`chunk_map_alloc`)
//!   resolves the record's module with the engine's own registry lookup and
//!   keeps its vtable for the asks of that map ([`with_store`]). A store
//!   listed as CPU-read ([`set_stores`], the site row field
//!   `cpu_store_vtables`) keeps its class B in RAM; one whose class B is
//!   prebuilt acceleration structures (`facts_store_vtables`) gets a token
//!   without memory ([`crate::packed_bvh`]); every other store's class B is a
//!   GPU chunk. The same stores by the engine's file type (row fields
//!   `cpu_store_file_types`, `facts_store_file_types`, the conversion's key)
//!   must agree, checked at each resolution ([`file_type_agrees`]).
//! - Small class-B chunks ([`SLAB_MAX`]) stay in the RAM slab: a 4 KiB slab
//!   block is shared by chunks of every store.

use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use enginehook_contract::refusal::Refusal;

use super::Class;

/// The address bits the engine's resource page map keeps.
pub const PAGE_MAP_ADDRESS_BITS: u32 = 48;
/// The first token: bit 47 set, bits 48..63 clear, so every token address is
/// non-canonical and survives the page map's packing.
pub const TOKEN_BASE: usize = 1 << (PAGE_MAP_ADDRESS_BITS - 1);
/// One slot's span, 256 MiB. From the data: the largest class B of any
/// resource in the shipped archives is 0x2604000 bytes (39.9 MiB, a texture
/// dictionary; census of every resource of every archive, `asset_census`), so
/// the span is 6.7 times the largest chunk; the blocks of [`super::unwritten`]
/// together are below 90 MiB. A larger ask stops by name with its size
/// ([`TOO_LARGE`]).
const SLOT_SHIFT: u32 = 28;
/// The slots that fill `[2^47, 2^48)`: 524,288. Far above the chunks alive at
/// once (the streamer's pools have 2,304 records of at most 4 chunks each);
/// their number is how long a given-back token stays empty. The city asks
/// about 700 token chunks a second, so a freed token is another chunk's after
/// about twelve minutes (with the 32,768 slots of a 4 GiB span: 40 seconds).
pub const SLOTS: usize = 1 << (PAGE_MAP_ADDRESS_BITS - 1 - SLOT_SHIFT);

// Every token, its last byte included, lies in the page map's address bits,
// and its base is 64 KiB aligned (the large-chunk unpack clears bits 0..15).
const _: () = assert!(TOKEN_BASE + (SLOTS << SLOT_SHIFT) <= 1 << PAGE_MAP_ADDRESS_BITS);
const _: () = assert!(TOKEN_BASE.is_multiple_of(1 << 16));
/// The largest GPU chunk: one slot's span.
pub const MAX_CHUNK: usize = 1 << SLOT_SHIFT;

/// The largest chunk the engine takes from its small-chunk slab, whatever the
/// store.
pub const SLAB_MAX: u32 = 0x800;

/// Every token slot is in use.
pub const SLOTS_FULL: Refusal = Refusal::new("streamed-chunks-gpu-slots-full");
/// A class-B chunk past one slot's span.
pub const TOO_LARGE: Refusal = Refusal::new("streamed-chunks-gpu-chunk-too-large");
/// A class-B chunk ask outside the map-ask hook: its store is unknown, so is
/// where its content lives.
pub const STORE_UNKNOWN: Refusal = Refusal::new("streamed-chunks-gpu-store-unknown");
/// The record's module did not resolve (null module or vtable).
pub const STORE_UNRESOLVED: Refusal = Refusal::new("streamed-chunks-gpu-store-unresolved");
/// A resolved store whose vtable and file type disagree with the row: one
/// list names it as a CPU store, the other does not (the conversion keys on
/// the type, the chunk ask on the vtable).
pub const STORE_FILE_TYPE: Refusal = Refusal::new("streamed-chunks-gpu-store-file-type");
/// A GPU chunk is given back or placed and no device owner is there.
pub const NO_DEVICE: Refusal = Refusal::new("streamed-chunks-gpu-no-device");
/// A give-back of part of a GPU chunk: the engine cuts class A only.
pub const TAIL: Refusal = Refusal::new("streamed-chunks-gpu-tail");
/// A piece read into a GPU chunk from another archive than the chunk's first
/// piece: the title enqueued it for a chunk it gave back, and the token is
/// another chunk's now. Loading it would put one resource's bytes into
/// another's buffer.
pub const FOREIGN: Refusal = Refusal::new("streamed-chunks-gpu-piece-foreign");
/// A range that names a GPU chunk but does not lie inside it.
pub const OUTSIDE: Refusal = Refusal::new("streamed-chunks-gpu-range-outside");
/// A create that reads content from a token with no buffer: a chunk nothing
/// was read into yet, one whose facts were taken at the conversion, or a
/// texture's placement (`super::unwritten`). Its caller's row is missing or
/// wrong.
pub const NO_CONTENT: Refusal = Refusal::new("streamed-chunks-unwritten-block-content");

/// The image's page-map unpack clears a bit some token base has: a give-back
/// of that chunk would name an address no ask handed out.
pub const OUTSIDE_PAGE_MAP: Refusal = Refusal::new("streamed-chunks-gpu-token-outside-page-map");

/// Every bit a token base may have: the base, every slot bit; the chunk's
/// own offsets never enter the page map.
const TOKEN_BITS: u64 = (TOKEN_BASE | ((SLOTS - 1) << SLOT_SHIFT)) as u64;

/// Checks one address mask of the engine's page-map unpack (the
/// `page-map-mask` rows): it keeps every token bit (install, pure).
pub fn fits_page_map(mask: u64) -> Result<(), Refusal> {
    if TOKEN_BITS & !mask == 0 { Ok(()) } else { Err(OUTSIDE_PAGE_MAP) }
}

/// Whether `address` is in the token space.
#[inline]
pub const fn is_token(address: usize) -> bool {
    address >= TOKEN_BASE && address < TOKEN_BASE + (SLOTS << SLOT_SHIFT)
}

/// The token of `slot`.
pub const fn token(slot: u32) -> usize {
    TOKEN_BASE + ((slot as usize) << SLOT_SHIFT)
}

/// The slot of a token address.
pub(crate) const fn slot_of(address: usize) -> usize {
    (address - TOKEN_BASE) >> SLOT_SHIFT
}

/// The chunk's first byte, of any token address in it.
pub(crate) const fn base_of(address: usize) -> usize {
    token(slot_of(address) as u32)
}

/// Where a class-B chunk of the current map lives.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Placement {
    /// RAM (a store listed as CPU-read).
    Cpu,
    /// A booked VRAM buffer behind a token.
    Gpu,
    /// A token without memory: the conversion kept what the title reads
    /// ([`crate::packed_bvh`]).
    Facts,
}

thread_local! {
    /// The store vtable of the map being asked on this thread (0 = none).
    static STORE: Cell<usize> = const { Cell::new(0) };
}

/// Runs `body` with `vtable` as the store of the chunk asks it makes.
pub fn with_store<R>(vtable: usize, body: impl FnOnce() -> R) -> R {
    struct Leave(usize);
    impl Drop for Leave {
        fn drop(&mut self) {
            STORE.with(|s| s.set(self.0));
        }
    }
    let before = STORE.with(|s| s.replace(vtable));
    let _leave = Leave(before);
    body()
}

/// The stores with another class B than a GPU chunk, by vtable,
/// image-relative (row fields `cpu_store_vtables`, `facts_store_vtables`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stores {
    pub cpu: Vec<usize>,
    pub facts: Vec<usize>,
}

static STORES: OnceLock<Stores> = OnceLock::new();
/// The image base the vtable RVAs are relative to.
static IMAGE_BASE: OnceLock<usize> = OnceLock::new();

/// Records the listed stores (install, once).
pub fn set_stores(image_base: usize, stores: Stores) {
    let _ = IMAGE_BASE.set(image_base);
    let _ = STORES.set(stores);
}

/// The same stores by file type (row fields `module_file_type_offset`,
/// `cpu_store_file_types`, `facts_store_file_types`): the module's own type
/// field and the types.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileTypes {
    pub offset: usize,
    pub cpu: Vec<u8>,
    pub facts: Vec<u8>,
}

impl FileTypes {
    /// Where the class B of the stores of `file_type` lives (pure).
    pub fn placement(&self, file_type: u8) -> Placement {
        if self.facts.contains(&file_type) {
            Placement::Facts
        } else if self.cpu.contains(&file_type) {
            Placement::Cpu
        } else {
            Placement::Gpu
        }
    }
}

static FILE_TYPES: OnceLock<FileTypes> = OnceLock::new();

/// Records the listed stores by file type (install, once).
pub fn set_file_types(types: FileTypes) {
    let _ = FILE_TYPES.set(types);
}

/// The module type of a store that no archive entry names (the base
/// constructor's default; the registration skips it).
const NO_FILE_TYPE: u32 = 0xFF;

/// Parses a row field of file types: comma-separated hexadecimal file types
/// (`0x…`, each below 0xFF), empty for none. A malformed item is `None`.
pub fn parse_file_types(field: &str) -> Option<Vec<u8>> {
    parse_vtables(field)?.into_iter().map(|t| u8::try_from(t).ok().filter(|&t| t != 0xFF)).collect()
}

/// Whether the store of `vtable` with the module file type `file_type`
/// is placed alike by both lists (pure). A store with no file type is in the
/// vtable list only.
pub fn file_type_agrees(vtable: usize, file_type: u32, image_base: usize, stores: &Stores, types: &FileTypes) -> Result<(), Refusal> {
    // No file type: no archive entry has this store, so the conversion never
    // places its content and the vtable list alone decides.
    if file_type == NO_FILE_TYPE {
        return Ok(());
    }
    let by_type = u8::try_from(file_type).map_or(Placement::Gpu, |t| types.placement(t));
    if placement_of(vtable, image_base, stores)? == by_type { Ok(()) } else { Err(STORE_FILE_TYPE) }
}

/// Parses a row field of store vtables: comma-separated hexadecimal RVAs
/// (`0x…`), empty for none. A malformed item is `None`.
pub fn parse_vtables(field: &str) -> Option<Vec<usize>> {
    field
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| s.strip_prefix("0x").and_then(|h| usize::from_str_radix(h, 16).ok()))
        .collect()
}

/// The placement of the class-B chunks the current map asks for (pure over
/// the store and the table).
pub fn placement_of(store: usize, image_base: usize, stores: &Stores) -> Result<Placement, Refusal> {
    if store == 0 {
        return Err(STORE_UNKNOWN);
    }
    Ok(if is_listed(store, image_base, &stores.facts) {
        Placement::Facts
    } else if is_listed(store, image_base, &stores.cpu) {
        Placement::Cpu
    } else {
        Placement::Gpu
    })
}

/// The stores whose texture bytes are released at their place, image-relative.
static TEXTURE_RELEASE: OnceLock<Vec<usize>> = OnceLock::new();

/// Records the stores whose texture bytes are released (install, once).
pub(super) fn set_texture_release(rvas: Vec<usize>) {
    let _ = TEXTURE_RELEASE.set(rvas);
}

/// Whether the map this thread is asking is of such a store
/// (`super::consumed`).
pub(super) fn releases_textures() -> bool {
    let store = STORE.with(Cell::get);
    let base = IMAGE_BASE.get().copied().unwrap_or(0);
    store != 0 && TEXTURE_RELEASE.get().is_some_and(|rvas| rvas.iter().any(|&rva| base.wrapping_add(rva) == store))
}

/// The stores whose class B the title's file reads write whole before the
/// place reads it, image-relative.
static LOADED: OnceLock<Vec<usize>> = OnceLock::new();

/// Records the stores whose class B is written whole by reads (install, once).
pub(super) fn set_loaded(rvas: Vec<usize>) {
    let _ = LOADED.set(rvas);
}

/// Whether the map this thread is asking is of such a store: its class-B
/// chunks need no zeroing.
pub(super) fn loads_whole() -> bool {
    let base = IMAGE_BASE.get().copied().unwrap_or(0);
    is_listed(STORE.with(Cell::get), base, LOADED.get().map_or(&[], Vec::as_slice))
}

/// Whether `store` is one of `rvas` (pure); no store is in no list.
pub(super) fn is_listed(store: usize, image_base: usize, rvas: &[usize]) -> bool {
    store != 0 && rvas.iter().any(|&rva| image_base.wrapping_add(rva) == store)
}

/// The store vtable of the map this thread is asking (0 outside a map ask):
/// the measuring build books it with each block (`content_source`).
#[cfg(feature = "telemetry")]
pub(super) fn current_store() -> usize {
    STORE.with(Cell::get)
}

/// The image base the store vtables are relative to (0 before install).
#[cfg(feature = "telemetry")]
pub fn image_base() -> usize {
    IMAGE_BASE.get().copied().unwrap_or(0)
}

/// The placement for the current thread's map ask.
pub fn placement() -> Result<Placement, Refusal> {
    let store = STORE.with(Cell::get);
    let base = IMAGE_BASE.get().copied().unwrap_or(0);
    placement_of(store, base, STORES.get().ok_or(STORE_UNRESOLVED)?)
}

/// The slots in use and the free ones (kept under the chunk book's lock).
///
/// A slot never used goes out first, then the one given back longest ago: a
/// token of a freed chunk that the engine still holds finds an empty slot
/// (no chunk, a named refusal at its use) for as long as possible, instead of
/// the next chunk that would have taken the slot at once and answered for it.
#[derive(Default)]
pub(super) struct Slots {
    next: u32,
    free: VecDeque<u32>,
}

impl Slots {
    pub(super) fn take(&mut self) -> Result<u32, Refusal> {
        if (self.next as usize) < SLOTS {
            self.next += 1;
            return Ok(self.next - 1);
        }
        self.free.pop_front().ok_or(SLOTS_FULL)
    }

    pub(super) fn give(&mut self, slot: u32) {
        self.free.push_back(slot);
    }
}

/// The token index: per slot, the chunk's page end in bytes from its token
/// (0 = free). Written under the book's lock, read lock-free.
pub(super) struct Index {
    ends: OnceLock<Box<[AtomicU64]>>,
}

impl Index {
    pub(super) const fn new() -> Self {
        Self { ends: OnceLock::new() }
    }

    fn table(&self) -> &[AtomicU64] {
        self.ends.get_or_init(|| (0..SLOTS).map(|_| AtomicU64::new(0)).collect())
    }

    /// Publishes the chunk at `base` (a token) of `span` bytes (its pages).
    pub(super) fn publish(&self, base: usize, span: usize) {
        self.table()[slot_of(base)].store(span as u64, Ordering::Release);
    }

    pub(super) fn clear(&self, base: usize) {
        self.table()[slot_of(base)].store(0, Ordering::Release);
    }

    /// The chunk whose pages hold the token `address`: `(base, page end, B)`.
    #[inline]
    pub(super) fn find(&self, address: usize) -> Option<(usize, usize, Class)> {
        if !is_token(address) {
            return None;
        }
        let base = token(slot_of(address) as u32);
        let span = self.ends.get()?[slot_of(address)].load(Ordering::Acquire) as usize;
        (address - base < span).then_some((base, base + span, Class::Staging))
    }
}

/// The token index of the one chunk book.
pub(super) static INDEX: Index = Index::new();

/// The engine's registry lookup of a record id (returning the module object)
/// and its two globals.
#[derive(Clone, Copy, Debug)]
pub struct Registry {
    pub lookup: usize,
    pub table: usize,
    pub count: usize,
}

static REGISTRY: OnceLock<Registry> = OnceLock::new();

pub(super) fn set_registry(registry: Registry) {
    let _ = REGISTRY.set(registry);
}

type Lookup = extern "system" fn(u64, u64, u32) -> usize;

/// The store vtable and module of the record whose map is at `map` (`record + 8`): the
/// record's id `[record + 0]` through the engine's own lookup, then the module's
/// vtable `[module]`. The module's file type (`[module + offset]`, row field
/// `module_file_type_offset`) must place the store as its vtable does
/// ([`file_type_agrees`]).
///
/// # Safety
/// `map` is the live map of a streamer record (`record + 8`).
pub(super) unsafe fn store_of(map: usize) -> Result<(usize, usize), Refusal> {
    // SAFETY: by this function's contract.
    let module = unsafe { module_of(map) }?;
    // SAFETY: a live module object of the engine's registry.
    let vtable = unsafe { (module as *const usize).read_unaligned() };
    if vtable == 0 {
        return Err(STORE_UNRESOLVED);
    }
    let types = FILE_TYPES.get().ok_or(STORE_UNRESOLVED)?;
    // SAFETY: the module's type field.
    let file_type = unsafe { ((module + types.offset) as *const u32).read_unaligned() };
    let base = IMAGE_BASE.get().copied().unwrap_or(0);
    file_type_agrees(vtable, file_type, base, STORES.get().ok_or(STORE_UNRESOLVED)?, types)?;
    #[cfg(feature = "telemetry")]
    super::held::note(vtable, file_type);
    Ok((vtable, module))
}

/// The module object of the record whose map is at `map`.
///
/// # Safety
/// As [`store_of`].
unsafe fn module_of(map: usize) -> Result<usize, Refusal> {
    let registry = REGISTRY.get().ok_or(STORE_UNRESOLVED)?;
    // SAFETY: by this function's contract; the registry globals are the
    // image's (site row fields).
    unsafe {
        let id = ((map - 8) as *const u32).read_unaligned();
        // The lookup traps on the empty id.
        if id & 0x0FFF_FFFF == 0x0FFF_FFFF {
            return Err(STORE_UNRESOLVED);
        }
        let table = (registry.table as *const u64).read_unaligned();
        let count = u64::from((registry.count as *const u16).read_unaligned());
        let lookup = std::mem::transmute::<usize, Lookup>(registry.lookup);
        let module = lookup(table, count, id);
        if module == 0 {
            return Err(STORE_UNRESOLVED);
        }
        Ok(module)
    }
}
