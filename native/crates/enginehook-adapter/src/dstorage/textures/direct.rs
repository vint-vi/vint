//! VINT, 2026-12-31. Direct texture upgrades. Only captured offsets, sizes
//! and archive identities leave the title thread. All file reads, decode and
//! detiling run on the storage workers. The reserved staging window is never
//! dereferenced, even if DirectStorage replays a request after a retry.

use std::cell::RefCell;
use std::fs::File;
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};

use enginehook_contract::plan::Dst;
use enginehook_contract::proof::Proof;
use enginehook_contract::refusal::Refusal;
use enginehook_d3d12::texture::stored::{ChainSource, footprint_len};
use enginehook_telemetry::timed;

use super::engine::{READ_STAGING, SLOT_MISMATCH};
use super::load::{Dest, host_dst, issue_load};
use super::stream::{LayoutRecord, StreamRead, StreamTexture};
use crate::device::DeviceOwner;
use crate::dstorage::piece_store::{convert, direct, gpu};
use crate::dstorage::texture_store::stored::{NO_READS, ReadId};
use crate::dstorage::texture_store::units::{Span, coarsest_mip, spans};
use crate::dstorage::title::decode_pool::Decoder;
use crate::dstorage::title::request::{Codec, Read};

const CODEC: Refusal = Refusal::new("direct-texture-codec");
const MEMORY: Refusal = Refusal::new("direct-texture-memory");

fn codec(read: &ReadId) -> Result<Codec, Refusal> {
    let codec = Codec::of_code(read.codec).ok_or(CODEC)?;
    if read.source_size == 0 || read.destination_size == 0 || (codec == Codec::Plain && read.source_size != read.destination_size) {
        return Err(CODEC);
    }
    Ok(codec)
}

/// Partial upgrades may leave unrequested finer or coarser mips and array
/// slice gaps untouched. Every byte of each requested span must be covered
/// exactly once. The last read may extend into padding beyond the image.
fn validate(ids: &mut [ReadId], units: &[Span], image: usize, window: usize) -> Result<bool, Refusal> {
    let archive = ids.first().ok_or(NO_READS)?.archive;
    if units.is_empty() || image > window || window > super::capture::WINDOW_BYTES { return Err(READ_STAGING); }
    ids.sort_unstable_by_key(|r| r.staging_offset);
    let mut end = 0;
    let mut bc = false;
    for id in ids.iter() {
        let next = id.staging_offset.checked_add(u64::from(id.destination_size));
        if id.archive != archive || id.staging_offset < end || next.is_none_or(|n| n > window as u64) {
            direct::report_failure(id.archive, id.offset, READ_STAGING);
            return Err(READ_STAGING);
        }
        end = next.ok_or(READ_STAGING)?;
        let kind = codec(id).inspect_err(|&e| direct::report_failure(id.archive, id.offset, e))?;
        bc |= matches!(kind, Codec::Bcpack { .. } | Codec::ZlibBcpack { .. });
    }
    for span in units {
        if span.lo >= span.hi || span.hi > image as u64 { return Err(READ_STAGING); }
        let mut covered = span.lo;
        for r in ids.iter() {
            if r.staging_offset > covered || covered >= span.hi { break; }
            covered = covered.max(r.staging_offset + u64::from(r.destination_size));
        }
        if covered < span.hi {
            let id = ids.iter().find(|r| r.staging_offset > covered).unwrap_or(&ids[0]);
            direct::report_failure(id.archive, id.offset, READ_STAGING);
            return Err(READ_STAGING);
        }
    }
    Ok(bc)
}

/// Rebase the destination on owned bytes only, including when retrying.
pub(in crate::dstorage) fn decode_into(decoder: &mut Decoder, id: &ReadId, packed: &[u8], image: &mut [u8]) -> Result<(), Refusal> {
    let codec = codec(id)?;
    let at = usize::try_from(id.staging_offset).map_err(|_| READ_STAGING)?;
    let end = at.checked_add(id.destination_size as usize).ok_or(READ_STAGING)?;
    let dst = image.get_mut(at..end).ok_or(READ_STAGING)?;
    if packed.len() != id.source_size as usize { return Err(CODEC); }
    if codec == Codec::Plain {
        dst.copy_from_slice(packed);
        return Ok(());
    }
    decoder.decode(packed, Read {
        codec, offset: id.offset, source_size: id.source_size,
        destination: dst.as_mut_ptr(), destination_size: id.destination_size,
    })
}

#[derive(Default)]
struct Work {
    decoder: Decoder,
    packed: Vec<u8>,
    staging: Vec<u8>,
}
thread_local! { static WORK: RefCell<Work> = RefCell::new(Work::default()); }

fn grow(buf: &mut Vec<u8>, len: usize) -> Result<&mut [u8], Refusal> {
    if buf.len() < len {
        buf.try_reserve_exact(len - buf.len()).map_err(|_| MEMORY)?;
        buf.resize(len, 0);
    }
    Ok(&mut buf[..len])
}

struct Input<'a> {
    id: ReadId,
    file: &'a File,
}

// Count actual worker reads, including a retry, once per original
// archive range consumed. The memory recipe may serve several ranges.
#[cfg(feature = "telemetry")]
enginehook_telemetry::counters! {
    pub DIRECT_BYTES = "texture-stream/direct-source-bytes";
    pub DIRECT_DECODE = "texture-stream/direct-decode-time";
}

fn land(inputs: &[Input<'_>], decoder: &mut Decoder, packed: &mut Vec<u8>, staging: &mut [u8]) -> Result<(), Refusal> {
    for Input { id, file } in inputs {
        let src = grow(packed, id.source_size as usize)?;
        convert::read_range(file, id.offset, src).map_err(|_| convert::ARCHIVE_IO)
            .and_then(|()| {
                #[cfg(feature = "telemetry")]
                enginehook_telemetry::count!(DIRECT_BYTES, id.source_size);
                #[cfg(feature = "telemetry")]
                timed!(DIRECT_DECODE);
                decode_into(decoder, id, src, staging)
            })
            .inspect_err(|&r| direct::report_failure(id.archive, id.offset, r))?;
    }
    Ok(())
}

// Share an upgrade's decoded bytes across pending mips and cube faces.
// Never wait for a later queued unit to release space. Under pressure each
// worker can still finish in its own scratch. No cross-upgrade cache.
const SHARE_BYTES: usize = 64 << 20;
static SHARED: AtomicUsize = AtomicUsize::new(0);
struct Shared {
    reserved: usize,
    bytes: Vec<u8>,
}
impl Shared {
    fn reserve(size: usize) -> Option<Self> {
        SHARED.try_update(Relaxed, Relaxed, |n| n.checked_add(size).filter(|&v| v <= SHARE_BYTES)).ok()?;
        Some(Self { reserved: size, bytes: Vec::new() })
    }
}
impl Drop for Shared {
    fn drop(&mut self) { SHARED.fetch_sub(self.reserved, Relaxed); }
}

struct Batch<'a> {
    inputs: Vec<Input<'a>>,
    image: usize,
    window: usize,
    // Units still to start, and the bytes they can reuse.
    pending: Mutex<(usize, Option<Arc<Shared>>)>,
}

impl Batch<'_> {
    fn with_image(&self, started: &AtomicBool, convert: impl FnOnce(&[u8]) -> Result<(), Refusal>) -> Result<(), Refusal> {
        WORK.with_borrow_mut(|work| {
            let result = self.on_worker(work, started, convert);
            // A giant one-off chain cannot establish a new idle high-water
            // mark for every worker. Release its decoder scratch as well.
            if work.staging.capacity() + work.packed.capacity() > 8 << 20 {
                *work = Work::default();
            }
            result
        })
    }

    fn on_worker(&self, work: &mut Work, started: &AtomicBool, convert: impl FnOnce(&[u8]) -> Result<(), Refusal>) -> Result<(), Refusal> {
        let mut pending = self.pending.lock().map_err(|_| MEMORY)?;
        if pending.0 > 1 && pending.1.is_none() && let Some(mut shared) = Shared::reserve(self.window) {
            let bytes = grow(&mut shared.bytes, self.window)?;
            land(&self.inputs, &mut work.decoder, &mut work.packed, bytes)?;
            pending.1 = Some(Arc::new(shared));
        }
        let shared = pending.1.clone();
        if !started.swap(true, Relaxed) {
            pending.0 -= 1;
            if pending.0 == 0 { pending.1 = None; }
        }
        drop(pending);
        if let Some(shared) = shared {
            convert(&shared.bytes[..self.image])
        } else {
            let bytes = grow(&mut work.staging, self.window)?;
            land(&self.inputs, &mut work.decoder, &mut work.packed, bytes)?;
            convert(&bytes[..self.image])
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn issue(slot: usize, owner: &DeviceOwner, record: &LayoutRecord, shape: &StreamTexture, read: StreamRead,
    mut ids: Vec<ReadId>, image: usize, dest: Dest) -> Result<(u64, Proof), Refusal> {
    let coarsest = coarsest_mip(record)?;
    let mut units = spans(shape, read.top, read.first_mip, read.last_mip, coarsest)?;
    let window = image.max(usize::try_from(read.end(record)).map_err(|_| READ_STAGING)?);
    let bc = validate(&mut ids, &units, image, window)?;
    let inputs = ids.into_iter().map(|id| {
        let file = direct::texture(id.archive, id.offset, id.source_size)
            .inspect_err(|&e| direct::report_failure(id.archive, id.offset, e))?;
        Ok(Input { id, file })
    }).collect::<Result<Vec<_>, Refusal>>()?;
    let mips = u32::from(dest.plan.shape.mips);
    if mips == 0 || mips != shape.desc.mips { return Err(SLOT_MISMATCH); }
    units.sort_by_key(|u| std::cmp::Reverse(u.first % mips));
    let backend = owner.book().backend();
    let storage = backend.storage().ok_or(gpu::GPU_NO_STORAGE)?;
    let n = units.len();
    let batch = Arc::new(Batch { inputs, image, window, pending: Mutex::new((n, None)) });
    let mut proof = Proof::NONE;
    timed!(super::STREAM_ISSUE_TIME);
    for Span { first, count, lo, .. } in units {
        let source = batch.inputs.iter().rev().find(|r| r.id.staging_offset <= lo).ok_or(READ_STAGING)?.id;
        let report = move |&r: &Refusal| direct::report_failure(source.archive, source.offset, r);
        let device = backend.device().clone();
        let raw_len = footprint_len(&device, &dest.plan, first, count).inspect_err(report)?;
        let dst = host_dst(Dst::Texture { first, count, top: 0 }, &dest).inspect_err(report)?;
        let coarse = first % mips + count == mips;
        let batch = batch.clone();
        let started = AtomicBool::new(false);
        let guard = storage.direct_texture(raw_len, dst, bc, coarse, move |out| {
            batch.with_image(&started, |bytes| {
                ChainSource::new(&dest.plan, bytes, read.top)
                    .and_then(|chain| chain.convert_into(&device, first, count, out))
                    .inspect_err(report)
            }).inspect_err(|&r| { if r == MEMORY { report(&r); } })
        }).inspect_err(report)?;
        proof = proof.and(issue_load(slot, owner, dest.key, guard.load()).inspect_err(report)?);
    }
    Ok((n as u64, proof))
}

#[cfg(test)]
#[path = "tests_direct.rs"]
mod tests;
