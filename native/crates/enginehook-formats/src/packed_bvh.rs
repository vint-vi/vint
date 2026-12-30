//! What the title's CPU code reads of a prebuilt acceleration-structure
//! resource's GPU part.
//!
//! The resource's objects part starts with the root record: the structure
//! count (`+0x10`, 16 bits), a pointer to one 64-bit size word per structure
//! (`+0x18`) and a pointer to the GPU part (`+0x20`), whose bytes are the
//! structures one after the other. Of each structure the title reads two
//! offsets (`+0x20`, `+0x28`) and the first dword of its header, nothing else:
//! one [`Record`] of 16 bytes stands for all of it.

use std::fmt;

/// A named refusal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Error(pub &'static str);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "packed BVH: {}", self.0)
    }
}

impl std::error::Error for Error {}

/// The root record, or what it points at, is not inside the objects part.
pub const ROOT: Error = Error("packed-bvh-root");
/// The root's GPU pointer is not the start of the resource's GPU part.
pub const GPU_POINTER: Error = Error("packed-bvh-gpu-pointer");
/// The structures' sizes do not add up to the GPU part.
pub const SIZES: Error = Error("packed-bvh-sizes");
/// A structure's header is not inside the structure, or a value is past 32 bits.
pub const HEADER: Error = Error("packed-bvh-header");

/// The addresses a stored resource gives its two parts.
const OBJECTS_BASE: u64 = 0x5000_0000;
const GPU_BASE: u64 = 0x6000_0000;
const COUNT_AT: usize = 0x10;
const SIZES_AT: usize = 0x18;
const GPU_AT: usize = 0x20;
/// The bits of a size word that are the size; the others are other fields.
const SIZE_MASK: u64 = 0x3F_FFFF_FFFF;
/// A GPU part is rounded up to at most this (16 bytes for a small one).
const ROUNDING: u64 = 0x1_0000;
/// Where a structure's two offsets are, and the header's place when the first
/// is below the second.
const END_AT: u32 = 0x20;
const HEADER_LEN_AT: usize = 8;
const HEADER_DEFAULT: u32 = 0x38;

/// One structure as the title's readers see it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub struct Record {
    /// Of the structure in the GPU part.
    pub offset: u32,
    /// Of the header in the structure.
    pub header: u32,
    /// The structure's word at `+0x28`.
    pub size: u32,
    /// The header's first dword.
    pub word: u32,
}

/// Bytes of a stored [`Record`].
pub const RECORD: usize = 16;

impl Record {
    pub fn to_bytes(self) -> [u8; RECORD] {
        let mut out = [0; RECORD];
        for (to, value) in out.chunks_exact_mut(4).zip([self.offset, self.header, self.size, self.word]) {
            to.copy_from_slice(&value.to_le_bytes());
        }
        out
    }

    pub fn from_bytes(b: &[u8; RECORD]) -> Self {
        let word = |i: usize| u32::from_le_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]]);
        Self { offset: word(0), header: word(4), size: word(8), word: word(12) }
    }
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    b.get(at..at.checked_add(8)?)?.try_into().ok().map(u64::from_le_bytes)
}

/// The place and size of every structure of a resource whose objects part is
/// `objects` and whose GPU part has `gpu` bytes. A size of zero is a structure
/// the title treats as absent: not listed.
pub fn structures(objects: &[u8], gpu: u32) -> Result<Vec<(u32, u32)>, Error> {
    let count = objects.get(COUNT_AT..COUNT_AT + 2).map(|b| u16::from_le_bytes([b[0], b[1]])).ok_or(ROOT)?;
    if u64_at(objects, GPU_AT) != Some(GPU_BASE) {
        return Err(GPU_POINTER);
    }
    let sizes = u64_at(objects, SIZES_AT).and_then(|at| at.checked_sub(OBJECTS_BASE)).and_then(|at| usize::try_from(at).ok()).ok_or(ROOT)?;
    let mut out = Vec::with_capacity(usize::from(count));
    let mut at = 0u64;
    for i in 0..usize::from(count) {
        let size = sizes.checked_add(i * 8).and_then(|at| u64_at(objects, at)).ok_or(ROOT)? & SIZE_MASK;
        let end = at + size;
        if end > u64::from(gpu) {
            return Err(SIZES);
        }
        if size != 0 {
            out.push((at as u32, size as u32));
        }
        at = end;
    }
    // The GPU part is the structures and nothing else, up to its rounding.
    if u64::from(gpu) - at >= ROUNDING {
        return Err(SIZES);
    }
    Ok(out)
}

/// The records of a resource, by offset. `read(at, out)` fills `out` with the
/// GPU part's bytes at `at`.
pub fn records<E: From<Error>>(objects: &[u8], gpu: u32, mut read: impl FnMut(u32, &mut [u8]) -> Result<(), E>) -> Result<Vec<Record>, E> {
    structures(objects, gpu)?
        .into_iter()
        .map(|(offset, size)| {
            if size < HEADER_DEFAULT + 4 {
                return Err(HEADER.into());
            }
            let mut words = [0u8; 16];
            read(offset + END_AT, &mut words)?;
            let (end, len) = (u64_at(&words, 0).ok_or(HEADER)?, u64_at(&words, HEADER_LEN_AT).ok_or(HEADER)?);
            let header = end.checked_sub(len).unwrap_or(u64::from(HEADER_DEFAULT));
            let (Ok(header), Ok(len)) = (u32::try_from(header), u32::try_from(len)) else { return Err(HEADER.into()) };
            if header.checked_add(4).is_none_or(|e| e > size) {
                return Err(HEADER.into());
            }
            let mut word = [0u8; 4];
            read(offset + header, &mut word)?;
            Ok(Record { offset, header, size: len, word: u32::from_le_bytes(word) })
        })
        .collect()
}

#[cfg(test)]
#[path = "packed_bvh/tests.rs"]
mod tests;
