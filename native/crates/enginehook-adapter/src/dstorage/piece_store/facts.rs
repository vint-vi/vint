//! Seam `rt/packed-bvh-facts`, conversion side: of every resource whose GPU
//! part is prebuilt acceleration structures, the words the title's code reads
//! go into one [`KIND_FACTS`] entry per archive; the bytes themselves are
//! stored nowhere.
//!
//! A resource's objects part is inflated whole (its root record says where the
//! structures are) and of its GPU part only the pieces that hold a structure's
//! asked words. An entry that is there and names what the walk found is kept
//! ([`kept`]).

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use enginehook_cache::AssetStore;
use enginehook_contract::progress::{Signal, note};
use enginehook_contract::refusal::Refusal;
use enginehook_formats::packed_bvh;
use enginehook_formats::rpf9::toc::CODEC_ZLIB;
use enginehook_formats::rpf9::walk::{Class, Located};
use libdeflater::Decompressor;

use super::pieces::{KIND_FACTS, facts_key};
use super::convert::{ARCHIVE_IO, CANCELLED, PANICKED, read_exact_at, unpack};
use crate::packed_bvh::table::{self, Resource, Table};
use crate::streamed_chunks::gpu::{FileTypes, Placement, SLAB_MAX};

/// A resource whose pieces are not an objects part and a GPU part behind it.
pub const PIECES: Refusal = Refusal::new("packed-bvh-pieces");

/// Whether the GPU part `l`'s resource has is kept as facts only: the store's
/// file type says so and its chunk is no small one, which shares the RAM slab
/// with every store (pure).
pub fn facts_only(l: &Located, types: &FileTypes) -> bool {
    l.resource.is_some_and(|r| types.placement(r.file_type) == Placement::Facts && r.gpu > SLAB_MAX)
}

/// Adds a piece of such a resource, in the walk's order, to the pieces of its
/// resource.
pub fn group(resources: &mut Vec<Vec<Located>>, l: Located) {
    match resources.last_mut() {
        Some(pieces) if l.logical != 0 => pieces.push(l),
        _ => resources.push(vec![l]),
    }
}

/// Where the GPU part of the resource with these `pieces` is in the archive:
/// the offset of its first piece, and the bytes from there to the end of the
/// last one (pure).
fn place(pieces: &[Located]) -> Option<(u64, u32)> {
    let gpu = &pieces[pieces.partition_point(|l| l.class == Class::Objects)..];
    let (first, last) = (gpu.first()?, gpu.last()?);
    Some((first.offset, u32::try_from((last.offset + u64::from(last.piece.source)).checked_sub(first.offset)?).ok()?))
}

struct Failed(Refusal);

impl From<packed_bvh::Error> for Failed {
    fn from(e: packed_bvh::Error) -> Self {
        Self(Refusal::new(e.0))
    }
}

/// The records of the resource with these `pieces`.
pub fn resource(file: &std::fs::File, pieces: &[Located], inflater: &mut Decompressor) -> Result<Resource, Refusal> {
    let of = pieces.first().and_then(|l| l.resource).ok_or(PIECES)?;
    let (objects, gpu) = pieces.split_at(pieces.partition_point(|l| l.class == Class::Objects));
    let (start, len) = place(pieces).ok_or(PIECES)?;
    let mut bytes = Vec::with_capacity(of.objects as usize);
    for l in objects {
        bytes.append(&mut inflated(file, l, inflater)?);
    }
    // The piece read last: a structure's words are mostly in one.
    let mut held: Option<(usize, Vec<u8>)> = None;
    let records = packed_bvh::records(&bytes, of.gpu, |mut at, mut out| {
        while !out.is_empty() {
            let logical = u64::from(of.objects) + u64::from(at);
            let i = gpu.partition_point(|l| l.logical <= logical).checked_sub(1).ok_or(Failed(PIECES))?;
            if held.as_ref().is_none_or(|(have, _)| *have != i) {
                held = Some((i, inflated(file, &gpu[i], inflater).map_err(Failed)?));
            }
            let from = held.as_ref().and_then(|(_, b)| b.get((logical - gpu[i].logical) as usize..)).filter(|b| !b.is_empty()).ok_or(Failed(PIECES))?;
            let n = from.len().min(out.len());
            out[..n].copy_from_slice(&from[..n]);
            out = &mut out[n..];
            at += n as u32;
        }
        Ok::<(), Failed>(())
    })
    .map_err(|e| e.0)?;
    Ok(Resource { start, len, records })
}

/// The bytes of one piece.
fn inflated(file: &std::fs::File, l: &Located, inflater: &mut Decompressor) -> Result<Vec<u8>, Refusal> {
    let mut source = enginehook_telemetry::zeroed!(ARCHIVE_READ, l.piece.source, vec![0u8; l.piece.source as usize]);
    read_exact_at(file, l.offset, &mut source).map_err(|_| ARCHIVE_IO)?;
    if l.piece.codec != CODEC_ZLIB {
        return if l.piece.source == l.piece.destination { Ok(source) } else { Err(PIECES) };
    }
    let mut out = enginehook_telemetry::zeroed!(INFLATE_PIECE, l.piece.destination, vec![0u8; l.piece.destination as usize]);
    unpack(file, l, inflater, &source, &mut out)?;
    Ok(out)
}

/// The structures in the entry the store has for the archive `identity`, when
/// nothing has to be computed: its bytes pass their checksum, it is of today's
/// kind, decodes, and names exactly the `resources` the walk found. The key
/// holds the archive's path, size and time, so it is of the same bytes.
pub(super) fn kept(store: &AssetStore, identity: u64, resources: &[Vec<Located>]) -> Option<u64> {
    let mut entry = Vec::new();
    let why = match store.read_stored(facts_key(identity), &mut entry) {
        Ok(None) => return None,
        Ok(Some(place)) if place.kind != KIND_FACTS => "another kind",
        Ok(Some(_)) => {
            // A resource without a place: the conversion refuses it by name.
            let places = resources.iter().map(|pieces| place(pieces)).collect::<Option<Vec<_>>>()?;
            match table::structures_at(&entry, places) {
                Some(structures) => return Some(structures as u64),
                None => "not the resources of the archive",
            }
        }
        Err(refusal) => refusal.name(),
    };
    tracing::warn!(archive = format_args!("{identity:016x}"), why, "packed BVH: the stored entry does not count, it is computed again");
    None
}

/// Writes the entry of the archive `identity` from its `resources` on
/// `threads` workers, also when it has none: play asks every archive for one.
/// `progress(done, total)` counts resources. Answers how many structures there are.
#[allow(clippy::too_many_arguments)]
pub(super) fn convert(store: &AssetStore, file: &std::fs::File, identity: u64, resources: &[Vec<Located>], threads: usize, cancel: &AtomicBool, progress: &(dyn Fn(u64, u64) + Sync)) -> Result<u64, Refusal> {
    let total = resources.len() as u64;
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let made = Mutex::new(Ok(Vec::with_capacity(resources.len())));
    std::thread::scope(|scope| {
        for _ in 0..threads.min(resources.len()) {
            scope.spawn(|| {
                enginehook_d3d12::workers::below_normal();
                let mut inflater = Decompressor::new();
                while let Some(pieces) = resources.get(next.fetch_add(1, Ordering::Relaxed)) {
                    if cancel.load(Ordering::Relaxed) {
                        break;
                    }
                    let one = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| resource(file, pieces, &mut inflater))).unwrap_or(Err(PANICKED));
                    note(Signal::Convert);
                    let mut made = made.lock().unwrap_or_else(|e| e.into_inner());
                    match (one, made.as_mut()) {
                        (Ok(r), Ok(all)) => all.push(r),
                        (Err(refusal), Ok(_)) => *made = Err(refusal),
                        (_, Err(_)) => break,
                    }
                    drop(made);
                    let now = done.fetch_add(1, Ordering::Relaxed) as u64 + 1;
                    if now.is_multiple_of(256) || now == total {
                        progress(now, total);
                    }
                }
            });
        }
    });
    let mut all = made.into_inner().unwrap_or_else(|e| e.into_inner())?;
    if cancel.load(Ordering::Relaxed) {
        return Err(CANCELLED);
    }
    let structures = all.iter().map(|r| r.records.len() as u64).sum();
    let entry = table::encode(&mut all)?;
    let len = u32::try_from(entry.len()).map_err(|_| table::TABLE)?;
    let key = facts_key(identity);
    if store.contains(key) { store.put_replace_wait(key, KIND_FACTS, len, entry)? } else { store.put_wait(key, KIND_FACTS, len, entry)? }
    Ok(structures)
}

/// Validate every archive, including empty tables, for both inspection and play.
pub(super) fn load(store: &AssetStore, archives: Vec<u64>) -> Result<Table, Refusal> {
    let mut table = Table::default();
    let mut entry = Vec::new();
    for archive in archives {
        match store.read_stored(facts_key(archive), &mut entry)? {
            Some(place) if place.kind == KIND_FACTS => table.add(archive, &entry)?,
            _ => return Err(table::TABLE),
        }
    }
    Ok(table)
}

pub(super) fn read(store: &AssetStore, archives: Vec<u64>) -> Result<Table, Refusal> {
    let table = load(store, archives)?;
    let (resources, structures) = table.len();
    tracing::info!(resources, structures, "packed BVH: what the title reads of them is in memory");
    Ok(table)
}

#[cfg(test)]
#[path = "tests_facts.rs"]
pub(super) mod tests;
