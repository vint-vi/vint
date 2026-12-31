//! The converted-asset cache of streamed texture mips and its DirectStorage
//! queue.
//!
//! The title's streams are zlib or BCPack on disk;
//! DirectStorage decompresses only GDeflate on the GPU. So each upgrade's
//! mips are converted **once, before play** (mandatory: the boot runs the
//! conversion when its stamp does not match, [`super::stamp`];
//! `enginehook prewarm` runs the same step; [`super::prewarm`]: the
//! engine's reads from the archives, CPU inflate, detile into the
//! copyable-footprint image, GDeflate) into the `assets` cache, and play
//! loads them with DirectStorage straight into the slot texture: no CPU
//! read, inflate, detile or staging copy. Play has no other producer for
//! them.
//!
//! - Unit and key ([`super::units`]): one mip (or the mip tail) of
//!   one slice, keyed by its own facts: descriptor, plan facts, subresources,
//!   archive identity (the store's path under the title root, size, write
//!   time), the logical store range of its bytes and their codecs, and the
//!   converter version; never the upgrade that read it.
//! - A hit is a load from a sealed pack (play never writes the cache, so
//!   every pack is an earlier process's).
//! - A miss is `STRICT STOP stored-texture-missing` naming the asset
//!   (`textures::load`): the record is listed ([`super::convert_list`]) and
//!   the stamp marked stale first, so the next boot converts it. Play never
//!   decodes, compresses or stores a streamed texture.
//! - Install: at device creation, the DirectStorage DLLs from the product's
//!   directory (beside `enginehook.exe`), the cache under the boot's cache
//!   root, the boot's stamp on disk and the list. Any missing is a named
//!   refusal (`STRICT STOP`).

use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use enginehook_cache::{AssetStore, Identity, Key, Place};
use enginehook_contract::plan::{Dst, Load, StoredCodec};
use enginehook_contract::refusal::Refusal;
use enginehook_d3d12::storage::GpuStorage;
use enginehook_telemetry::{count, counters};

use crate::dstorage::title::com::File;
use crate::dstorage::title::request::Read;
use crate::device::DeviceOwner;

counters! {
    pub STORED_HITS = "stored/hits";
    // Units appended to the converted-asset list (each key once).
    pub STORED_LISTED = "stored/listed";
}

/// Cache entry kind: one upgrade's mips as a copyable-footprint image.
pub const KIND_TEXTURE_MIPS: u8 = 1;
/// Bumped whenever the converted image or the key changes. Every unit key
/// hashes it ([`super::units::unit_key`]), so an entry of another
/// version is never hit; the `assets` manifest names it too, so a new
/// version starts a store beside the old one (no entry of the old one could be hit again).
pub const CONVERTER_VERSION: &str = "texture-units-2";
/// The `assets` manifest's image field: the store is content-keyed. A unit's
/// key hashes every input of its converted bytes (descriptor, plan facts,
/// subresources, archive identity, byte range, codecs, converter version)
/// and none of them is the title image, so a new image keeps every entry;
/// what the new image changes in the engine's reads changes the keys play
/// asks, never the bytes under a key.
pub const CONTENT_KEYED: &str = "content-keyed";
/// DirectStorage staging: the largest decompressed request, a texture
/// stream's mips or a geometry piece (a few MiB at most; the factory default
/// is 32 MiB).
pub const STAGING: u32 = 64 << 20;
/// DirectStorage queue capacity: entries in flight (a load takes one, its
/// batch's close two) and status entries (one per batch). The maximum
/// (`DSTORAGE_MAX_QUEUE_CAPACITY`): the loading burst issues about 27k loads
/// a second; a full queue defers loads to the storage worker, a larger one
/// defers fewer. The cost is host bookkeeping only (queue entries, status
/// entries, the ledger's records).
pub const CAPACITY: u16 = 0x2000;

pub const NOT_INSTALLED: Refusal = Refusal::new("stored-not-installed");
pub const INSTALLED_TWICE: Refusal = Refusal::new("stored-installed-twice");
/// No cache root (the boot did not record one).
pub const NO_CACHE_ROOT: Refusal = Refusal::new("stored-no-cache-root");
/// The product's directory (where `dstorage.dll` sits) is unknown.
pub const NO_DLL_DIR: Refusal = Refusal::new("stored-no-dll-dir");
/// A hit whose entry is not a texture-mips image, or is empty.
pub const ENTRY_SHAPE: Refusal = Refusal::new("stored-entry-shape");
/// An upgrade with no captured read: nothing names its content.
pub const NO_READS: Refusal = Refusal::new("stored-no-reads");
/// A streamed-texture unit the conversion did not store (play's stop; the
/// next boot converts it).
pub const TEXTURE_MISSING: Refusal = Refusal::new("stored-texture-missing");
/// An upgrade whose plan the conversion does not take (not a GPU-only
/// detiled slot plan: `slot::shell_plan` makes no other).
pub const TEXTURE_PLAN: Refusal = Refusal::new("stored-texture-plan");
/// A unit whose bytes lie in no single submit: it has no key, so no
/// conversion can store it (the shipped stores have none).
pub const TEXTURE_UNKEYED: Refusal = Refusal::new("stored-texture-unkeyed");

struct Stored {
    store: AssetStore,
    /// The storage file id the single data file was opened as.
    file: Mutex<Option<u32>>,
}

static STORED: OnceLock<Stored> = OnceLock::new();

/// Opens DirectStorage on the owner's device and the finished `assets` store.
pub fn install(owner: &DeviceOwner) -> Result<(), Refusal> {
    let root = crate::boot::cache_root().ok_or(NO_CACHE_ROOT)?;
    let dir: PathBuf = std::env::current_exe().ok().and_then(|exe| exe.parent().map(PathBuf::from)).ok_or(NO_DLL_DIR)?;
    // VINT, 2026-12-31. The Direct catalog owns validation and file lifetime.
    // Only the device queues are common to both paths.
    let direct = crate::dstorage::piece_store::direct::installed();
    if !direct {
        super::stamp::check_installed(root)?;
    }
    let backend = owner.book().backend();
    let storage = GpuStorage::open(&dir, backend.device(), STAGING, CAPACITY)?;
    backend.install_storage(storage)?;
    if direct { return Ok(()); }
    let image_hash = crate::boot::image_blake3().unwrap_or_default();
    adopt_earlier(root)?;
    let store = super::stamp::open_store(root)?;
    super::convert_list::open_for_play(store.dir(), &super::convert_list::identity(image_hash))?;
    STORED.set(Stored { store, file: Mutex::new(None) }).map_err(|_| INSTALLED_TWICE)
}

/// The `assets` cache identity: the producer and the converter version,
/// content-keyed (no image, [`CONTENT_KEYED`]).
pub fn identity() -> Identity {
    Identity { image_hash: CONTENT_KEYED.to_owned(), producer: PRODUCER.to_owned(), producer_version: CONVERTER_VERSION.to_owned() }
}

const PRODUCER: &str = "enginehook-texture-stream";

/// Whether an `assets` manifest of `earlier` holds entries valid under
/// [`identity`] (pure): same producer and converter version, any image
/// (stores written before the identity became content-keyed named the
/// image; their keys are this version's keys).
pub fn adopts(earlier: &Identity) -> bool {
    earlier.producer == PRODUCER && earlier.producer_version == CONVERTER_VERSION
}

/// Rewrites an `assets` manifest [`adopts`] accepts to [`identity`], data
/// untouched, before any open of the kind (the conversion's, the
/// compaction's, play's): an open would start an empty store beside it.
pub fn adopt_earlier(cache_root: &std::path::Path) -> Result<enginehook_cache::Adopted, Refusal> {
    enginehook_cache::adopt_kind(cache_root, super::stamp::STORE_KIND, &identity(), &adopts)
}

/// The identity of an archive at `relative` (its path under the title root,
/// any separator, ASCII case ignored) of `len` bytes written at `written`
/// (ns since the Unix epoch): a changed archive is a new identity, so its old
/// entries are never hit; the install's location is not part of it.
pub fn archive_identity(relative: &[u16], len: u64, written: u64) -> u64 {
    let unit = |u: u16| match u {
        0x2F => 0x5C,
        u if (u16::from(b'A')..=u16::from(b'Z')).contains(&u) => u + 32,
        u => u,
    };
    let mut bytes = Vec::with_capacity(relative.len() * 2 + 16);
    for &u in relative.iter().skip_while(|&&u| u == 0x5C || u == 0x2F) {
        bytes.extend_from_slice(&unit(u).to_le_bytes());
    }
    bytes.extend_from_slice(&len.to_le_bytes());
    bytes.extend_from_slice(&written.to_le_bytes());
    xxhash_rust::xxh3::xxh3_64(&bytes)
}

/// The size and write time of the host file `path` (wide, no NUL), or zeros.
pub fn file_stamp(path: &[u16]) -> (u64, u64) {
    std::fs::metadata(std::ffi::OsString::from_wide(path))
        .map(|m| {
            let written = m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_nanos() as u64);
            (m.len(), written)
        })
        .unwrap_or((0, 0))
}

/// The archive identity of the host file `host` (wide, NUL-terminated or
/// not) under the title root `root` (the host path of the title's `G:\`): its
/// path under the root; a file outside it keys on its whole host path.
pub fn file_identity_under(root: &[u16], host: &[u16]) -> u64 {
    let path = host.split(|&c| c == 0).next().unwrap_or(&[]);
    let lower = |u: u16| if (u16::from(b'A')..=u16::from(b'Z')).contains(&u) { u + 32 } else { u };
    let root = root.strip_suffix(&[0x5C]).unwrap_or(root);
    let under = path.len() > root.len()
        && path[..root.len()].iter().zip(root).all(|(&a, &b)| lower(a) == lower(b))
        && path[root.len()] == 0x5C;
    let relative = if under { &path[root.len()..] } else { path };
    let (len, written) = file_stamp(path);
    archive_identity(relative, len, written)
}

/// [`file_identity_under`] the title's own root (play: the DirectStorage
/// path resolver's `G:\`).
pub fn file_identity(host: &[u16]) -> u64 {
    file_identity_under(crate::dstorage::paths::title_root(), host)
}

/// One captured read as the key sees it: archive identity, file offset,
/// source and destination sizes, codec, offset in the upgrade's staging.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadId {
    pub archive: u64,
    pub offset: u64,
    pub source_size: u32,
    pub destination_size: u32,
    /// [`crate::dstorage::title::request::Codec::code`].
    pub codec: u8,
    pub staging_offset: u64,
}

impl ReadId {
    /// The identity of `read` from `file` into the staging at `staging`.
    pub fn of(read: &Read, file: &File, staging: usize) -> Self {
        ReadId {
            archive: file.identity(),
            offset: read.offset,
            source_size: read.source_size,
            destination_size: read.destination_size,
            codec: read.codec.code(),
            staging_offset: (read.destination as usize).wrapping_sub(staging) as u64,
        }
    }
}

/// How an upgrade is served.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Serve {
    /// DirectStorage loads the stored image (no CPU read).
    Load(Load),
    /// Not stored: play stops by name ([`TEXTURE_MISSING`]).
    Miss,
}

/// The decision for an entry (pure): a texture-mips entry is a load of its
/// range of the data file into `first..first + count`; none is a miss. Play
/// opens the store for reading only, so every entry is in the finished file.
pub fn serve(entry: Option<Place>, file: impl FnOnce() -> Result<u32, Refusal>, first: u32, count: u32) -> Result<Serve, Refusal> {
    let Some(e) = entry else { return Ok(Serve::Miss) };
    if e.kind != KIND_TEXTURE_MIPS || e.stored_len == 0 || e.raw_len == 0 {
        return Err(ENTRY_SHAPE);
    }
    Ok(Serve::Load(Load {
        file: file()?,
        offset: e.offset,
        stored_len: e.stored_len,
        raw_len: e.raw_len,
        codec: StoredCodec::GDeflate,
        dst: Dst::Texture { first, count, top: 0 },
    }))
}

/// Looks `key` up: [`Serve`] for the upgrade of `first..first + count`.
pub fn lookup(owner: &DeviceOwner, key: Key, first: u32, count: u32) -> Result<Serve, Refusal> {
    let stored = STORED.get().ok_or(NOT_INSTALLED)?;
    let entry = stored.store.get(key);
    // The play store is only ever read: every entry is in the finished data file.
    let file = || -> Result<u32, Refusal> {
        let mut file = stored.file.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(id) = *file {
            return Ok(id);
        }
        let storage = owner.book().backend().storage().ok_or(NOT_INSTALLED)?;
        let id = storage.open_file(&stored.store.data_path())?;
        *file = Some(id);
        Ok(id)
    };
    let serve = serve(entry, file, first, count)?;
    if let Serve::Load(_) = serve {
        count!(STORED_HITS);
    }
    Ok(serve)
}

#[cfg(test)]
#[path = "tests_stored.rs"]
mod tests;
