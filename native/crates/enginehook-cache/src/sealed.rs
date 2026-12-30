//! One whole-file blob with a sealed header: for a store that is one opaque
//! object rather than many keyed entries (a driver's pipeline library).
//!
//! Layout: `EHSEALED` magic, a layout version, the caller's `tag` (whatever
//! identity the blob is only valid for, e.g. adapter and driver version), the
//! payload length and its XXH3-64, then the payload. A write goes to a temp
//! file and is renamed over the old one, so a reader sees the old blob or the
//! new one, never a torn mix.
//!
//! A blob whose tag differs is **stale**: it is removed and the read is a
//! miss. A blob whose header, length or checksum is wrong is **corrupt**: it is
//! removed and the read is a miss too, counted as `cache/corrupt`. Neither is
//! ever handed to the caller.

use std::fs;
use std::path::Path;

use enginehook_contract::refusal::Refusal;
use enginehook_telemetry::{count, counters};

use crate::checksum::checksum;
use crate::refusals::CACHE_IO;

counters! {
    pub SEALED_STALE = "cache/sealed-stale";
    pub SEALED_CORRUPT = "cache/sealed-corrupt";
}

pub const SEALED_MAGIC: [u8; 8] = *b"EHSEALED";
pub const SEALED_VERSION: u32 = 1;
/// Magic, version, reserved word, tag, length, checksum.
pub const SEALED_HEADER_LEN: usize = 40;

/// What a read found.
#[derive(Debug, PartialEq, Eq)]
pub enum Sealed {
    /// No file.
    Missing,
    /// A file for another tag. Only a repairing read removes it.
    Stale,
    /// A damaged file. Only a repairing read removes it.
    Corrupt,
    /// The verified payload.
    Payload(Vec<u8>),
}

/// VINT, 2026-12-30. Inspect a stamp without repairing a damaged or stale
/// file. The launcher must leave all stores untouched until preparation.
pub fn inspect_sealed(path: &Path, tag: u64) -> Result<Sealed, Refusal> {
    match fs::read(path) {
        Ok(bytes) => Ok(verify(bytes, tag)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Sealed::Missing),
        Err(_) => Err(CACHE_IO),
    }
}

/// Reads and verifies the blob at `path` for `tag`. A stale or corrupt file
/// is deleted before returning; only a host I/O failure is an error.
pub fn read_sealed(path: &Path, tag: u64) -> Result<Sealed, Refusal> {
    let verdict = inspect_sealed(path, tag)?;
    match &verdict {
        Sealed::Stale => count!(SEALED_STALE),
        Sealed::Corrupt => count!(SEALED_CORRUPT),
        Sealed::Missing | Sealed::Payload(_) => return Ok(verdict),
    }
    match fs::remove_file(path) {
        Ok(()) => Ok(verdict),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(verdict),
        Err(_) => Err(CACHE_IO),
    }
}

/// The tag in the header of the blob at `path`, without reading the payload:
/// `None` when there is no file or no header. Not a proof that the blob is
/// intact ([`read_sealed`] is).
pub fn sealed_tag(path: &Path) -> Result<Option<u64>, Refusal> {
    let mut head = [0u8; SEALED_HEADER_LEN];
    match fs::File::open(path).and_then(|mut file| std::io::Read::read_exact(&mut file, &mut head)) {
        Ok(()) => Ok((head[..8] == SEALED_MAGIC && u32_at(&head, 8) == SEALED_VERSION).then(|| u64_at(&head, 16))),
        Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::UnexpectedEof) => Ok(None),
        Err(_) => Err(CACHE_IO),
    }
}

fn verify(mut bytes: Vec<u8>, tag: u64) -> Sealed {
    if bytes.len() < SEALED_HEADER_LEN || bytes[..8] != SEALED_MAGIC {
        return Sealed::Corrupt;
    }
    if u32_at(&bytes, 8) != SEALED_VERSION {
        return Sealed::Corrupt;
    }
    let len = u64_at(&bytes, 24);
    let sum = u64_at(&bytes, 32);
    let body_len = (bytes.len() - SEALED_HEADER_LEN) as u64;
    if len != body_len || checksum(&bytes[SEALED_HEADER_LEN..]) != sum {
        return Sealed::Corrupt;
    }
    // The tag is checked after the checksum: a damaged tag is corruption, an
    // intact one that differs is another adapter or driver's blob.
    if u64_at(&bytes, 16) != tag {
        return Sealed::Stale;
    }
    bytes.drain(..SEALED_HEADER_LEN);
    Sealed::Payload(bytes)
}

/// Writes `payload` for `tag` to `path` atomically and durably (temp file,
/// synced, then renamed).
/// Never called from the frame path. Refusals: `cache-disk-full`, `cache-io`.
pub fn write_sealed(path: &Path, tag: u64, payload: &[u8]) -> Result<(), Refusal> {
    let mut out = Vec::with_capacity(SEALED_HEADER_LEN + payload.len());
    out.extend_from_slice(&SEALED_MAGIC);
    out.extend_from_slice(&SEALED_VERSION.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&tag.to_le_bytes());
    out.extend_from_slice(&(payload.len() as u64).to_le_bytes());
    out.extend_from_slice(&checksum(payload).to_le_bytes());
    out.extend_from_slice(payload);
    let tmp = path.with_extension("sealed.tmp");
    enginehook_contract::durable::replace(&tmp, path, &[&out]).map_err(|error| crate::store::refusal_of(&error))
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap_or([0; 4]))
}

fn u64_at(b: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(b[at..at + 8].try_into().unwrap_or([0; 8]))
}

#[cfg(test)]
#[path = "sealed/tests.rs"]
mod tests;
