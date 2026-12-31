//! VINT, 2026-12-31. Optional read-only check of the original streamed
//! ranges. Verify the same codecs as play, including zlib checksums. Raw
//! ranges can be checked for readability and size only. Never prepare a
//! cache, open a device or use a title destination.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

use enginehook_contract::progress::{Signal, note};
use enginehook_contract::refusal::Refusal;
use enginehook_formats::rpf9::{cipher::KeyMaterial, toc::CODEC_ZLIB, walk};

use super::{Catalog, Source, CHANGED, RANGE};
use crate::dstorage::piece_store::{convert::{self, ARCHIVE_IO, CANCELLED}, rpf9_keys};
use crate::dstorage::texture_store::{stored::ReadId, walk::Walked};
use crate::dstorage::textures::direct::decode_into;
use crate::dstorage::title::{decode_pool::Decoder, request::Codec};

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub files: usize,
    pub requests: u64,
    pub source_bytes: u64,
    pub decoded_bytes: u64,
}

fn running(cancel: &AtomicBool) -> Result<(), Refusal> {
    if cancel.load(Ordering::Relaxed) { Err(CANCELLED) } else { Ok(()) }
}

/// The RPF walk includes nested archives. Check the GPU and BVH ranges
/// as well as the processor pieces, regardless of the selected renderer.
fn requests(root: &Path, src: &Source, archive: u64, keys: &KeyMaterial, cancel: &AtomicBool) -> Result<Vec<ReadId>, Refusal> {
    let mut reads = Vec::new();
    if src.rpf {
        let file = src.file.as_ref().ok_or(ARCHIVE_IO)?;
        let mut read = |at, buf: &mut [u8]| {
            if cancel.load(Ordering::Relaxed) { return Err(walk::READ); }
            note(Signal::Convert);
            convert::read_exact_at(file, at, buf).map_err(|_| walk::READ)
        };
        walk::walk(&mut read, keys, src.len, 0, 0, &mut walk::Census::default(), &mut |l| {
            let codec = if l.piece.codec == CODEC_ZLIB { Codec::Zlib } else { Codec::Plain };
            reads.push(ReadId {
                archive, offset: l.offset, source_size: l.piece.source, destination_size: l.piece.destination,
                codec: codec.code(), staging_offset: 0,
            });
        }).map_err(|why| if cancel.load(Ordering::Relaxed) { CANCELLED } else { Refusal::new(why.0) })?;
    } else {
        let walked = Walked::open(root, &src.path)?;
        if walked.archive != archive { return Err(CHANGED); }
        for page in 0..walked.store.pages.len() {
            running(cancel)?;
            for record in walked.records(page)?.0 {
                // Each request is checked independently. No staging window is reserved.
                reads.extend(record.reads.into_iter().map(|r| ReadId { staging_offset: 0, ..r.id }));
            }
        }
    }
    // Shared texture pages can describe the same range more than once.
    reads.sort_unstable_by_key(|r| (r.offset, r.source_size, r.destination_size, r.codec));
    reads.dedup();
    Ok(reads)
}

#[derive(Default)]
struct Work {
    decoder: Decoder,
    source: Vec<u8>,
    output: Vec<u8>,
    report: Report,
}

fn resize(bytes: &mut Vec<u8>, size: u32) -> Result<(), Refusal> {
    let size = size as usize;
    bytes.try_reserve_exact(size.saturating_sub(bytes.len())).map_err(|_| Refusal::new("verify-game-files-memory"))?;
    bytes.resize(size, 0);
    Ok(())
}

impl Work {
    fn verify(&mut self, id: &ReadId, len: u64, read: impl FnOnce(&mut [u8]) -> Result<(), Refusal>) -> Result<(), Refusal> {
        if id.source_size == 0 || id.destination_size == 0
            || id.offset.checked_add(u64::from(id.source_size)).is_none_or(|end| end > len)
        {
            return Err(RANGE);
        }
        resize(&mut self.source, id.source_size)?;
        read(&mut self.source)?;
        resize(&mut self.output, id.destination_size)?;
        decode_into(&mut self.decoder, id, &self.source, &mut self.output)?;
        self.report.requests += 1;
        self.report.source_bytes += u64::from(id.source_size);
        self.report.decoded_bytes += u64::from(id.destination_size);
        Ok(())
    }
}

/// Check the catalog under a shared read lock. Progress uses a zero-based
/// file index and completed/total unique ranges in the current file.
pub fn check(
    title_dir: &Path,
    image: &[u8],
    image_hash: &str,
    cancel: &AtomicBool,
    progress: convert::Progress<'_>,
) -> Result<Report, Refusal> {
    running(cancel)?;
    let catalog = Catalog::scan(title_dir, true)?;
    let keys = rpf9_keys::material(image, image_hash)?;
    let mut work = Work::default();
    let files = catalog.0.len();
    for (index, (&archive, src)) in catalog.0.iter().enumerate() {
        running(cancel)?;
        let file = src.file.as_ref().ok_or(ARCHIVE_IO)?;
        progress(&src.relative, index, files, 0, 0);
        let reads = requests(title_dir, src, archive, &keys, cancel).inspect_err(|&r| {
            if r != CANCELLED {
                tracing::error!(archive = %src.relative, refusal = r.name(), "game files: invalid archive index");
            }
        })?;
        let total = reads.len().max(1) as u64;
        for (i, id) in reads.iter().enumerate() {
            running(cancel)?;
            work.verify(id, src.len, |out| convert::read_exact_at(file, id.offset, out).map_err(|_| ARCHIVE_IO))
                .inspect_err(|r| tracing::error!(archive = %src.relative, offset = id.offset, refusal = r.name(), "game files: invalid range"))?;
            note(Signal::Convert);
            let done = i as u64 + 1;
            if done < total && done.is_multiple_of(64) {
                progress(&src.relative, index, files, done, total);
            }
        }
        progress(&src.relative, index, files, total, total);
        work.report.files += 1;
    }
    running(cancel)?;
    Ok(work.report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cancellation_precedes_opening_any_files() {
        let cancel = AtomicBool::new(true);
        assert_eq!(check(Path::new(""), &[], "", &cancel, &|_, _, _, _, _| unreachable!()), Err(CANCELLED));
    }

    #[test]
    fn only_complete_readable_streams_count() {
        let mut work = Work::default();
        let raw = [7u8; 4096];
        let mut compressed = vec![0; zlib_rs::compress_bound(raw.len())];
        let (bytes, _) = zlib_rs::compress_slice(&mut compressed, &raw, zlib_rs::DeflateConfig::default());
        let len = bytes.len() as u64;
        let mut id = ReadId {
            archive: 1, offset: 0, source_size: len as u32, destination_size: raw.len() as u32,
            codec: Codec::Zlib.code(), staging_offset: 0,
        };
        work.verify(&id, len, |out| { out.copy_from_slice(bytes); Ok(()) }).unwrap();
        assert_eq!(work.output, raw);
        assert_eq!(work.verify(&id, len - 1, |_| unreachable!()), Err(RANGE));
        assert!(work.verify(&id, len, |out| { out.copy_from_slice(bytes); out[0] ^= 1; Ok(()) }).is_err());
        id.codec = Codec::Plain.code();
        assert!(work.verify(&id, len, |_| Ok(())).is_err());
        assert_eq!(work.report.requests, 1);
        assert_eq!(work.report.source_bytes, len);
        assert_eq!(work.report.decoded_bytes, raw.len() as u64);
    }
}
