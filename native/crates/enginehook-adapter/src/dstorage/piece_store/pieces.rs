// VINT, 2026-12-30. Direct uses the original request on the CPU decode pool.
//! Seam `content/stored-reencoded-reads`, play side: the archive zlib pieces
//! bound for CPU memory are served from the `pieces` store the conversion
//! ([`super::convert`]) filled before play, so no zlib inflate runs for
//! them. VINT, 2026-12-30. Selective mode can instead keep a verified
//! CPU-source marker under the same exact key. Only these entries admit
//! source zlib reads into RAM in Selective. Direct uses the validated archive
//! catalog instead. No GPU token is used as a pointer by either route.
//!
//! - **Decision**: the CPU read sites that walk an RPF9 range table: the streamer's page-list read
//!   ([`crate::dstorage::title::hooks::read_cpu_pages`]) and the compressed-range fiDevice read
//!   ([`crate::dstorage::title::hooks::read_cpu_device`]) mark the thread ([`at_site`]); each piece reaches
//!   `EnqueueRequest` as one request (offset, source and destination sizes).
//! - **Class** (read at the hook, never from the store): a fiDevice range read
//!   lands in the caller's CPU buffer; a page-list piece lands in a streamed
//!   chunk whose class the engine passed at its ask
//!   ([`crate::streamed_chunks::block_of`]), or in a GPU chunk's VRAM
//!   buffer when the ask gave a token address (seam
//!   `create/streamed-chunks-gpu`: [`super::gpu`] loads the piece's
//!   [`KIND_GDEFLATE`] entry with DirectStorage). Class A (objects) and fiDevice
//!   pieces are served from the store, every time: a missing entry is
//!   [`PIECE_MISSING`]. So is a class-B piece in a CPU chunk: only a store
//!   the site row keeps in CPU memory asks one, and the conversion stores
//!   the class-B pieces of exactly those stores for the CPU (raw or LZ4, by
//!   the entry's file type, the engine's key of its store). A slab-block
//!   destination is served from the store too: the slab is one instance, so
//!   its block's class does not name the small chunk's, but the entry the
//!   conversion wrote from the TOC does: raw or LZ4 is CPU content, and a
//!   [`KIND_GDEFLATE`] entry (a small class-B chunk of a GPU store, in RAM
//!   because the slab is) keeps the title's zlib read.
//! - **fiDevice reads of a resource**: its class-B pieces land in the caller's CPU buffer; the conversion stores the
//!   class-B pieces of a GPU store as [`KIND_GDEFLATE`] (the TOC's fact), and at this site such a zlib piece keeps the
//!   title's zlib read; a CPU store's is raw or LZ4 and served. A GPU entry under a CPU chunk is [`CLASS_MISMATCH`].
//! - **Prebuilt acceleration structures** (seam `rt/packed-bvh-facts`): their class-B pieces have no entry. Bound for the
//!   chunk without memory they are not read at all; a fiDevice read keeps the
//!   title's zlib read. What the title's code asks of them is one
//!   [`KIND_FACTS`] entry per archive, read whole at [`install`].
//! - **Entry**: per piece, raw ([`KIND_RAW`]: read straight into the
//!   destination, no decode) or LZ4 ([`KIND_LZ4`], decoded on the pool), by
//!   how well it compresses ([`codec_for`], measured).

use std::cell::Cell;
use std::sync::OnceLock;

use enginehook_cache::{AssetStore, Identity, Key, Place};
use enginehook_contract::refusal::Refusal;
use enginehook_telemetry::{count, counters};

use crate::dstorage::title::com::File;
use crate::dstorage::title::request::{Codec, Read};
use crate::streamed_chunks::{self, Class, Kind, Target};

counters! {
    pub LZ4_HITS = "dstorage/stored-lz4-hits";
    pub LZ4_BYTES = "dstorage/stored-lz4-bytes";
    pub RAW_HITS = "dstorage/stored-raw-hits";
    pub RAW_BYTES = "dstorage/stored-raw-bytes";
    pub SOURCE_HITS = "dstorage/cpu-source-hits";
    pub SOURCE_BYTES = "dstorage/cpu-source-bytes";
    // Zlib pieces that keep the title's read: class B of a GPU store, read
    // into a fiDevice buffer or into a slab block.
    pub ZLIB_CLASS_B = "dstorage/pieces-zlib-class-b";
    pub ZLIB_SLAB = "dstorage/pieces-zlib-slab";
}

/// The store kind (folder under the cache root).
pub const STORE_KIND: &str = "pieces";
/// The store's identity version: bumped whenever the key or the meaning of
/// an entry kind changes (the whole store is then rebuilt).
pub const STORE_VERSION: &str = "rpf9-pieces-2";
/// The conversion's version (the stamp's): bumped whenever which pieces are
/// stored, or how, changes. A new version walks every archive again;
/// pieces stored under the earlier rule stay, and a piece whose rule
/// changed is superseded in place (`rpf9-pieces-3`: the class-B pieces of
/// a CPU store move from GDeflate to raw or LZ4; `rpf9-pieces-4`: the
/// MapData store, type 0x49, left the CPU stores, its class-B pieces go back
/// to GDeflate; `rpf9-pieces-5`: the BvhDwd store, type 0x10, joins the CPU
/// stores; MapData, type 0x49, and DwdStore, type 0x04, are CPU stores
/// again since this version without a bump; `rpf9-pieces-6`: the class-B
/// pieces of prebuilt acceleration structures leave the store, one
/// [`KIND_FACTS`] entry per archive joins it). Since then without a bump:
/// drawables, fragments and drawable dictionaries, types 0x02, 0x03 and
/// 0x04, left the CPU stores. The stamp lists the store
/// types itself (`convert::stamp_text`), so a change of the
/// `map_alloc` row's lists needs no bump.
pub const CONVERTER_VERSION: &str = "rpf9-pieces-6";
/// Entry kinds: the inflated bytes as they are, or one LZ4 block of them.
pub const KIND_RAW: u8 = 1;
pub const KIND_LZ4: u8 = 2;
/// No payload: the TOC states the piece is class B, whose producer is the
/// title's zlib read (version 1 only; version 2 writes [`KIND_GDEFLATE`]).
pub const KIND_TITLE: u8 = 3;
/// A class-B piece (the TOC's fact), its bytes as one GDeflate stream:
/// DirectStorage decompresses it on the GPU into a GPU chunk.
pub const KIND_GDEFLATE: u8 = 4;
/// What the title's code reads of an archive's prebuilt acceleration
/// structures ([`crate::packed_bvh::table`]), under [`facts_key`]. The entry
/// says no version of its own and a walk keeps one that fits
/// ([`super::facts::kept`]): a change of its layout, or of what its records
/// hold, takes a new kind.
pub const KIND_FACTS: u8 = 5;
/// VINT, 2026-12-30. A verified zlib range for CPU memory. The checked
/// manifest carries the kind, full piece key and destination size. A byte
/// of padding gives the writer a real extent to checkpoint and reclaim.
/// Older conversion rules do not accept this kind and rebuild that piece.
pub(super) const KIND_CPU_SOURCE: u8 = 6;
/// A piece is stored raw when its LZ4-HC block is larger than this share
/// (in percent) of its raw size, LZ4 otherwise. Measured:
/// cold, HC9 reads faster than raw at every size (69 vs 44,
/// 199 vs 161, 598 vs 510 MB/s out below 16 KiB, 16-64 KiB, from 64 KiB) and
/// stores 0.43-0.61 of the bytes; cached, raw saves at most about 0.09 ms of
/// worker CPU per MB, off the frame path. A piece that barely compresses
/// gains no read and pays the decode, so it stays raw.
pub const RAW_ABOVE_PERCENT: u64 = 90;

pub const NOT_INSTALLED: Refusal = Refusal::new("stored-pieces-not-installed");
pub const INSTALLED_TWICE: Refusal = Refusal::new("stored-pieces-installed-twice");
/// The conversion did not finish for this image and these archives.
pub const INCOMPLETE: Refusal = Refusal::new("stored-pieces-incomplete");
/// A zlib piece for CPU memory with no store entry.
pub const PIECE_MISSING: Refusal = Refusal::new("stored-piece-missing");
/// An entry whose kind or sizes do not fit the request.
pub const ENTRY_SHAPE: Refusal = Refusal::new("stored-piece-entry-shape");
/// A page-list piece whose destination is in no streamed chunk.
pub const DESTINATION_UNBOOKED: Refusal = Refusal::new("stored-piece-destination-unbooked");
/// A GPU entry (class-B marker or GDeflate) for a destination in CPU memory
/// at the page site (a class-A chunk, or a class-B chunk of a CPU store
/// the conversion did not store for the CPU).
pub const CLASS_MISMATCH: Refusal = Refusal::new("stored-piece-class-mismatch");
/// The store's data file could not be opened.
pub const DATA_OPEN: Refusal = Refusal::new("stored-pieces-data-open");

/// The store identity: independent of the image (the pieces are the
/// archives' bytes; a changed archive is a new key), versioned.
pub fn identity() -> Identity {
    Identity { image_hash: String::new(), producer: "enginehook-rpf9-pieces".to_owned(), producer_version: STORE_VERSION.to_owned() }
}

/// The key of a piece: archive identity ([`crate::dstorage::texture_store::stored::archive_identity`]),
/// file offset, source and destination sizes (pure).
pub fn key(archive: u64, offset: u64, source: u32, destination: u32) -> Key {
    let mut b = [0u8; 24];
    b[..8].copy_from_slice(&archive.to_le_bytes());
    b[8..16].copy_from_slice(&offset.to_le_bytes());
    b[16..20].copy_from_slice(&source.to_le_bytes());
    b[20..].copy_from_slice(&destination.to_le_bytes());
    Key::from_content(xxhash_rust::xxh3::xxh3_128(&b).to_le_bytes())
}

/// The key of an archive's [`KIND_FACTS`] entry: no piece starts there.
pub fn facts_key(archive: u64) -> Key {
    key(archive, u64::MAX, 0, 0)
}

/// The entry kind of a piece of `raw` bytes whose LZ4 block is `lz4` bytes.
pub fn codec_for(raw: u64, lz4: u64) -> u8 {
    if lz4 * 100 > raw * RAW_ABOVE_PERCENT { KIND_RAW } else { KIND_LZ4 }
}

/// The read site of the current thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Site {
    /// The compressed-range fiDevice read: the caller's CPU buffer.
    Device,
    /// The streamer's page list: streamed chunks.
    Pages,
}

thread_local! {
    static SITE: Cell<Option<Site>> = const { Cell::new(None) };
}

/// Classify a CPU request after excluding GPU tokens and captured texture
/// reads. VINT, 2026-12-30. Only zlib at a piece site is eligible for the store.
#[cfg(feature = "telemetry")]
pub(in crate::dstorage) fn cpu_demand(archive: u64, read: &Read) {
    use crate::dstorage::title::reread::Class;
    let class = if read.codec == Codec::Zlib && SITE.with(Cell::get).is_some() { Class::Processor } else { Class::OtherCpu };
    class.record(archive, read, false);
}

/// Runs `body` as read site `site` (the hooks of [`crate::dstorage::title::hooks::read_cpu_device`]
/// and [`crate::dstorage::title::hooks::read_cpu_pages`], and tests).
pub(crate) fn at_site<R>(site: Site, body: impl FnOnce() -> R) -> R {
    struct Restore(Option<Site>);
    impl Drop for Restore {
        fn drop(&mut self) {
            SITE.with(|s| s.set(self.0));
        }
    }
    let _restore = Restore(SITE.with(|s| s.replace(Some(site))));
    body()
}

/// Who produces a piece, decided at the hook (pure).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Producer {
    /// Not a range-table site, or no zlib piece: the request as the title
    /// stated it.
    Title,
    /// A GPU chunk's token: the piece is loaded into the chunk's buffer,
    /// held there already, or not used ([`super::gpu::serve`]).
    Gpu,
    /// A fiDevice buffer: the store, required; class B of a GPU store keeps
    /// the title's zlib read.
    Device,
    /// A slab chunk (class and store unknown at the block): as `Device`.
    Slab,
    /// A chunk holding class A or class B of a CPU store: the store,
    /// required, and only an entry for the CPU.
    Chunk,
}

/// The producer of a piece at `site` into the destination `target`; `zlib`
/// says whether the title's read is a zlib piece (pure). The one place that
/// decides it: a token of the page list goes to the GPU whatever its coding;
/// every other read that is not zlib stays the title's.
pub fn producer(site: Option<Site>, target: Target, zlib: bool) -> Result<Producer, Refusal> {
    match (site, target) {
        (Some(Site::Pages), Target::Gpu) => Ok(Producer::Gpu),
        _ if !zlib => Ok(Producer::Title),
        (None, _) => Ok(Producer::Title),
        (Some(Site::Device), _) => Ok(Producer::Device),
        (Some(Site::Pages), Target::Ram(_, Kind::SlabBlock)) => Ok(Producer::Slab),
        (Some(Site::Pages), Target::Ram(Class::Staging | Class::Objects, Kind::Chunk)) => Ok(Producer::Chunk),
        (Some(Site::Pages), Target::NotOurs) => Err(DESTINATION_UNBOOKED),
    }
}

/// The read that serves `read` from `entry` (pure): raw lands in place, LZ4
/// is decoded on the pool.
pub fn stored_read(read: Read, entry: Place) -> Result<Read, Refusal> {
    if entry.raw_len != read.destination_size || entry.stored_len == 0 {
        return Err(ENTRY_SHAPE);
    }
    let codec = match entry.kind {
        KIND_RAW if entry.stored_len == entry.raw_len => Codec::Plain,
        KIND_LZ4 => Codec::Lz4,
        _ => return Err(ENTRY_SHAPE),
    };
    Ok(Read { codec, offset: entry.offset, source_size: entry.stored_len, destination: read.destination, destination_size: read.destination_size })
}

/// The store's answer for a required piece of `producer` (pure): the store's
/// read, or `None` for a GPU store's class-B piece in a fiDevice buffer or a
/// slab block (the title's zlib read).
pub fn on_entry(producer: Producer, read: Read, entry: Place) -> Result<Option<Read>, Refusal> {
    if matches!(entry.kind, KIND_TITLE | KIND_GDEFLATE) {
        return if matches!(producer, Producer::Device | Producer::Slab) { Ok(None) } else { Err(CLASS_MISMATCH) };
    }
    stored_read(read, entry).map(Some)
}

/// The store's answer for a required piece of the archive `archive`:
/// [`on_entry`] of its entry; no entry is [`PIECE_MISSING`] (zlib is no
/// producer for a required piece).
pub fn from_store(store: &AssetStore, archive: u64, producer: Producer, read: Read) -> Result<Option<Read>, Refusal> {
    match cpu_read(store, false, archive, producer, read)? {
        CpuRead::Existing(result) => Ok(result),
        CpuRead::Source => Err(CLASS_MISMATCH),
    }
}

/// A source request is distinct from a class-B slab or device exception.
/// Missing or malformed entries are never permission to read the archive.
fn cpu_read(store: &AssetStore, compact: bool, archive: u64, producer: Producer, read: Read) -> Result<CpuRead, Refusal> {
    let entry = store.get(key(archive, read.offset, read.source_size, read.destination_size)).ok_or(PIECE_MISSING)?;
    if entry.kind == KIND_CPU_SOURCE {
        if !compact || !matches!(producer, Producer::Chunk | Producer::Device | Producer::Slab) {
            return Err(CLASS_MISMATCH);
        }
        if read.codec != Codec::Zlib || read.source_size == 0 || read.destination_size == 0
            || entry.stored_len != 1 || entry.raw_len != read.destination_size
        {
            return Err(ENTRY_SHAPE);
        }
        return Ok(CpuRead::Source);
    }
    Ok(CpuRead::Existing(on_entry(producer, read, entry)?))
}

#[derive(Debug, PartialEq, Eq)]
enum CpuRead {
    Source,
    Existing(Option<Read>),
}

struct Pieces {
    store: AssetStore,
    compact: bool,
    /// The store's data file, opened once; its reference is never released.
    data: *const File,
}

// SAFETY: `data` is a leaked file object shared by reference like the
// title's own (its methods take their locks).
unsafe impl Send for Pieces {}
unsafe impl Sync for Pieces {}

static PIECES: OnceLock<Pieces> = OnceLock::new();

/// The installed store (play), if any.
pub(super) fn store() -> Option<&'static AssetStore> {
    PIECES.get().map(|p| &p.store)
}

/// What `EnqueueRequest` does with a request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::dstorage) enum Served {
    /// Executes this read of this file on the title's queue.
    Read(Read, *const File),
    /// DirectStorage loaded the piece into its GPU chunk; the
    /// proof the batch's status waits for.
    Loaded(enginehook_contract::proof::Proof),
    /// Nothing: the piece's bytes are not used on this machine.
    Nothing,
}

/// Opens the finished store for play (boot, after the conversion finished):
/// the conversion's stamp must name this image and these archives, whose
/// acceleration-structure records are read here.
pub fn install(cache_root: &std::path::Path, stamp: &str) -> Result<(), Refusal> {
    if super::direct::installed() { return Err(INSTALLED_TWICE); }
    if !super::convert::stamp_matches(cache_root, stamp) {
        return Err(INCOMPLETE);
    }
    let (store, table) = super::convert::open_store(cache_root, stamp)?;
    // The selected policy may have changed before the play lock was taken.
    if !super::convert::finished(cache_root, stamp) {
        return Err(INCOMPLETE);
    }
    crate::packed_bvh::set_table(table)?;
    let data = crate::dstorage::title::com::open_host_file(&store.data_path()).map_err(|_| DATA_OPEN)?;
    let compact = super::convert::selective(stamp);
    PIECES.set(Pieces { store, compact, data }).map_err(|_| INSTALLED_TWICE)
}

/// What `EnqueueRequest` does for the decoded `read` of `file`: a GPU load
/// for a piece at a token address, nothing for one of a prebuilt acceleration
/// structure, the store's read for a class-A or fiDevice zlib piece, else the
/// title's read.
pub(in crate::dstorage) fn serve(read: Read, file: *const File) -> Result<Served, Refusal> {
    let site = SITE.with(Cell::get);
    // Only the page list's destinations are this seam's blocks.
    let target = if site == Some(Site::Pages) { streamed_chunks::target_of(read.destination as usize) } else { Target::NotOurs };
    let served = match producer(site, target, read.codec == Codec::Zlib)? {
        Producer::Title => return Ok(Served::Read(read, file)),
        Producer::Gpu => {
            // SAFETY: our file object (checked by the caller).
            let archive = unsafe { &*file }.identity();
            super::gpu::serve(&read, archive)
        }
        producer => serve_cpu(read, file, producer).map(|(read, file)| Served::Read(read, file)),
    };
    served.inspect_err(|&refusal| {
        if super::direct::installed() {
            // SAFETY: the checked file is alive until the enqueue returns.
            super::direct::report_failure(unsafe { &*file }.identity(), read.offset, refusal);
        } else if let Some(pieces) = PIECES.get() {
            // SAFETY: as above.
            forget_unfit(&pieces.store, unsafe { &*file }.identity(), &read, refusal);
        }
    })
}

/// The caller stops at `refusal`: when that says the store does not hold what
/// `read` needs, the log gets the entry it has, and the stamp goes, so the next
/// start checks every entry instead of stopping here for ever.
pub(super) fn forget_unfit(store: &AssetStore, archive: u64, read: &Read, refusal: Refusal) {
    if ![PIECE_MISSING, ENTRY_SHAPE, CLASS_MISMATCH, super::gpu::GPU_ENTRY].contains(&refusal) {
        return;
    }
    let entry = store.get(key(archive, read.offset, read.source_size, read.destination_size));
    let forgotten = crate::dstorage::texture_store::stamp::remove(&store.dir().join(super::convert::STAMP)).is_ok();
    tracing::error!(
        refusal = refusal.name(),
        entry_kind = entry.map(|e| e.kind),
        entry_stored = entry.map(|e| e.stored_len),
        entry_raw = entry.map(|e| e.raw_len),
        entry_offset = entry.map(|e| e.offset),
        forgotten,
        "pieces: the store does not hold what this read needs; the next start checks every entry"
    );
}

/// The store's read for a zlib piece of `producer` (a fiDevice buffer, a slab
/// block or a chunk in RAM), or the title's own where the store keeps none.
fn serve_cpu(read: Read, file: *const File, producer: Producer) -> Result<(Read, *const File), Refusal> {
    // VINT, 2026-12-31. Refuse a call before installation without inspecting
    // its file. Once installed, exactly one source owns every CPU read.
    let direct = super::direct::installed();
    let pieces = PIECES.get();
    if !direct && pieces.is_none() { return Err(NOT_INSTALLED); }
    // SAFETY: the installed source receives a live file checked by the caller.
    let archive = unsafe { &*file }.identity();
    if direct {
        // Decode only on the title's existing asynchronous queue. Its
        // inflate_exact checks the precise destination size before retirement.
        if read.codec != Codec::Zlib || read.destination_size == 0 { return Err(ENTRY_SHAPE); }
        super::direct::piece(archive, read.offset, read.source_size)?;
        count!(SOURCE_HITS);
        count!(SOURCE_BYTES, read.destination_size);
        return Ok((read, file));
    }
    let pieces = pieces.ok_or(NOT_INSTALLED)?;
    let stored = match cpu_read(&pieces.store, pieces.compact, archive, producer, read) {
        // A prebuilt acceleration structure into the caller's buffer.
        Err(refusal) if refusal == PIECE_MISSING && producer == Producer::Device && crate::packed_bvh::holds(archive, read.offset) => None,
        Err(refusal) => return Err(refusal),
        Ok(CpuRead::Source) => {
            count!(SOURCE_HITS);
            count!(SOURCE_BYTES, read.destination_size);
            return Ok((read, file));
        }
        Ok(CpuRead::Existing(stored)) => stored,
    };
    let Some(stored) = stored else {
        if producer == Producer::Slab {
            count!(ZLIB_SLAB);
        } else {
            count!(ZLIB_CLASS_B);
        }
        return Ok((read, file));
    };
    if stored.codec == Codec::Lz4 {
        count!(LZ4_HITS);
        count!(LZ4_BYTES, read.destination_size);
    } else {
        count!(RAW_HITS);
        count!(RAW_BYTES, read.destination_size);
    }
    Ok((stored, pieces.data))
}

#[cfg(test)]
#[path = "tests_pieces.rs"]
mod tests;
