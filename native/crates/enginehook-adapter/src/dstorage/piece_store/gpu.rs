// VINT, 2026-12-30. Direct geometry loads use the same chunk and queue proofs.
//! Seam `create/streamed-chunks-gpu`, piece reads: a page-list piece whose
//! destination is a GPU chunk's token address is loaded by DirectStorage from
//! the `pieces` store's GDeflate entry straight into the chunk's VRAM buffer,
//! at the token's offset. Direct supplies the original archive and codec
//! to the storage backend instead, always keeping the token opaque.
//!
//! - **Decision**: the streamer's page-list read (site
//!   [`super::pieces::Site::Pages`]); the destination is a token address only when
//!   the chunk ask made a GPU chunk ([`crate::streamed_chunks::fill`]). A token is
//!   never a CPU address, so every codec at a token is served here. A piece of a
//!   chunk that came back with its content is not read.
//! - **Entry**: [`super::pieces::KIND_GDEFLATE`], written by the conversion for
//!   every class-B piece (`piece_store::convert`), keyed like every piece. None is
//!   [`super::pieces::PIECE_MISSING`]; another kind is [`GPU_ENTRY`].
//! - **Completion**: the load's copy-clock value is booked on the chunk's key
//!   (`ResourceBook::load`) and its proof is enqueued behind the request on the
//!   title's queue (`Command::Loaded`): the batch's status completes only once
//!   it is reached.

use std::sync::Mutex;

use enginehook_cache::Place;
use enginehook_contract::plan::{BufferFlags, BufferPlan, Dst, Load, Plan, Purpose, StoredCodec};
use enginehook_contract::refusal::Refusal;
use enginehook_core::resources::{Content, Key as ResourceKey, QueueUse};
use enginehook_telemetry::reload::{self, Event, Op};
use enginehook_telemetry::{count, counters};

use super::pieces::{ENTRY_SHAPE, KIND_GDEFLATE, NOT_INSTALLED, PIECE_MISSING, Served, key};
use crate::dstorage::title::request::{Codec, Read};
use crate::device::DeviceOwner;
use crate::streamed_chunks::fill::{self, Buffers, Piece, Source};

counters! {
    pub GPU_LOADS = "dstorage/pieces-gpu-loads";
    pub GPU_LOAD_BYTES = "dstorage/pieces-gpu-load-bytes";
    // Pieces of a chunk whose buffer came back with its content (units: bytes).
    pub GPU_HELD_BYTES = "dstorage/pieces-gpu-held-bytes";
}

/// A piece at a token address whose store entry is not a GDeflate entry.
pub const GPU_ENTRY: Refusal = Refusal::new("stored-piece-gpu-entry");
/// No device, or no DirectStorage queue on it, for a GPU piece.
pub const GPU_NO_STORAGE: Refusal = Refusal::new("stored-piece-gpu-no-storage");

/// The DirectStorage file id of the store's data file (opened once).
static GPU_FILE: Mutex<Option<u32>> = Mutex::new(None);

/// The load that serves `read` at `offset` in its GPU chunk from `entry` of
/// the data file `file` (pure).
pub fn gpu_load(read: &Read, entry: Place, file: u32, offset: u64) -> Result<Load, Refusal> {
    if entry.kind != KIND_GDEFLATE {
        return Err(GPU_ENTRY);
    }
    if entry.raw_len != read.destination_size || entry.stored_len == 0 {
        return Err(ENTRY_SHAPE);
    }
    Ok(Load { file, offset: entry.offset, stored_len: entry.stored_len, raw_len: entry.raw_len, codec: StoredCodec::GDeflate, dst: Dst::Buffer { offset } })
}

/// The request's original archive range and the chunk-relative destination.
/// The token address is deliberately absent from the returned load.
pub(super) fn direct_load(read: &Read, file: u32, offset: u64) -> Result<Load, Refusal> {
    if read.source_size == 0 || read.destination_size == 0 { return Err(ENTRY_SHAPE); }
    let codec = match read.codec {
        Codec::Zlib => StoredCodec::Zlib,
        Codec::Plain if read.source_size == read.destination_size => StoredCodec::Plain,
        _ => return Err(ENTRY_SHAPE),
    };
    Ok(Load { file, offset: read.offset, stored_len: read.source_size, raw_len: read.destination_size, codec, dst: Dst::Buffer { offset } })
}

/// The reload trace's record of one read issued into `into`.
pub(in crate::dstorage) fn trace_load(into: u64, load: &Load, proof: &enginehook_contract::proof::Proof) {
    let disk = load.stored_len;
    // VINT, 2026-12-31. A memory recipe is a token, not a disk read.
    #[cfg(feature = "telemetry")]
    let disk = if matches!(load.codec, StoredCodec::Texture | StoredCodec::TextureBc) { 0 } else { disk };
    reload::record(Event {
        who: into,
        what: reload::content(u64::from(load.file), load.offset),
        a: u64::from(disk),
        b: u64::from(load.raw_len),
        // The value of the DirectStorage queue the read went to.
        d: proof.loads.iter().copied().max().unwrap_or(0),
        ..Event::new(Op::Load)
    });
}

/// The chunks' buffers in the device owner's `ResourceBook`.
struct Booked<'a>(&'a DeviceOwner);

impl Buffers for Booked<'_> {
    fn retained(&self, name: Content, size: u64) -> Result<Option<ResourceKey>, Refusal> {
        crate::dstorage::retention::kept_buffer(self.0, name, size)
    }

    fn create(&self, size: u64) -> Result<ResourceKey, Refusal> {
        let plan = BufferPlan { size, stride: 0, flags: BufferFlags::default(), purpose: Purpose::GpuOnly };
        self.0.book().create(Plan::Buffer(plan)).map(|(key, _)| key)
    }

    fn release(&self, key: ResourceKey) -> Result<(), Refusal> {
        self.0.book().release(key, QueueUse::NONE)
    }
}

/// Serves the piece `read` of the archive `archive` at a token address: a load
/// into its chunk, or nothing when the chunk holds it already or keeps no
/// bytes.
pub(super) fn serve(read: &Read, archive: u64) -> Result<Served, Refusal> {
    // VINT, 2026-12-30. Facts have no load. Distinguish an actual read
    // from a chunk that already has its content.
    #[cfg(feature = "telemetry")]
    use crate::dstorage::title::reread::Class;
    let owner = crate::device::owner().ok_or(GPU_NO_STORAGE)?;
    let source = Source { archive, offset: read.offset };
    let (chunk, offset) = match fill::piece(read.destination as usize, u64::from(read.destination_size), source, &Booked(owner))? {
        Some(Piece::Load(chunk, offset)) => (chunk, offset),
        Some(Piece::Held) => {
            #[cfg(feature = "telemetry")]
            Class::Geometry.record(archive, read, true);
            count!(GPU_HELD_BYTES, u64::from(read.destination_size));
            return Ok(Served::Nothing);
        }
        Some(Piece::Facts(chunk, offset)) => {
            return crate::packed_bvh::piece(archive, read.offset, read.destination_size, chunk, offset).map(|()| Served::Nothing);
        }
        None => return Err(crate::streamed_chunks::gpu::OUTSIDE),
    };
    #[cfg(feature = "telemetry")]
    Class::Geometry.record(archive, read, false);
    let load = if super::direct::installed() {
        let storage = owner.book().backend().storage().ok_or(GPU_NO_STORAGE)?;
        let id = super::direct::gpu_file(archive, read.offset, read.source_size, |path| storage.open_file(path))?;
        direct_load(read, id, offset)?
    } else {
        converted_load(owner, read, archive, offset)?
    };
    let proof = owner.book().load(chunk, &load)?;
    trace_load(read.destination as u64, &load, &proof);
    count!(GPU_LOADS);
    count!(GPU_LOAD_BYTES, u64::from(load.raw_len));
    Ok(Served::Loaded(proof))
}

fn converted_load(owner: &DeviceOwner, read: &Read, archive: u64, offset: u64) -> Result<Load, Refusal> {
    let pieces = super::pieces::store().ok_or(NOT_INSTALLED)?;
    let entry = pieces.get(key(archive, read.offset, read.source_size, read.destination_size)).ok_or(PIECE_MISSING)?;
    let id = {
        let mut file = GPU_FILE.lock().unwrap_or_else(|p| p.into_inner());
        match *file {
            Some(id) => id,
            None => {
                let storage = owner.book().backend().storage().ok_or(GPU_NO_STORAGE)?;
                *file.insert(storage.open_file(&pieces.data_path())?)
            }
        }
    };
    gpu_load(read, entry, id, offset)
}
