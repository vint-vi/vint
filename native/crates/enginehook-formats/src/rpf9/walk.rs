//! Every range-table piece of an RPF9 archive, nested archives included, with
//! its file offset and class: what the title's read paths can request, listed without
//! the title.
//!
//! - File offset of a piece: the archive base chain + the entry offset + (resource
//!   entries) the 16-byte header slot + the `source + pad` of the earlier pieces.
//!   Checked per entry: the pieces must end exactly at the entry's stored size, else
//!   [`STORED_SIZE`].
//! - Class: a resource's logical bytes are `[objects][gpu]` (the page list in chunk
//!   order, class A first); a piece is class A when its destination range ends at or
//!   below the objects size, class B when it starts at or after it; across the
//!   boundary is [`STRADDLES`]. A file entry's pieces land in the fiDevice read
//!   buffer (CPU).
//! - File type: a resource piece carries its entry's file type (row byte
//!   16), the key of the engine's streaming module for the entry.
//! - A nested archive is a plain file entry (no range table, stored size = logical
//!   size, not encrypted) whose bytes start with the archive magic the title's open
//!   checks; it is walked at its base.
//! - Encrypted entries (`0x2860…`) take the plain CPU read, never a range table:
//!   skipped.

use super::Error;
use super::cipher::KeyMaterial;
use super::toc::{ATTR_ENCRYPTED, ATTR_FILE, ATTR_RESOURCE, FileEntry, HEADER, Header, MAGIC, Piece, Resource, Toc, ranges};

pub const STORED_SIZE: Error = Error("rpf9-stored-size");
pub const STRADDLES: Error = Error("rpf9-piece-straddles");
pub const READ: Error = Error("rpf9-read");
pub const DEPTH: Error = Error("rpf9-nesting-depth");
/// A table of contents that would end past the end of the file.
pub const TOC_PAST_FILE: Error = Error("rpf9-toc-past-file");

/// Nesting levels walked below the outer archive (the census sees one).
pub const MAX_DEPTH: u32 = 3;

/// Where a piece lands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    /// A resource's class-A chunk: C++ objects, CPU memory.
    Objects,
    /// A resource's class-B chunk: GPU content.
    Gpu,
    /// A file entry's range table: the fiDevice read buffer, CPU memory.
    File,
}

/// One piece at its archive file offset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Located {
    pub offset: u64,
    pub piece: Piece,
    pub class: Class,
    /// Its first inflated byte in the entry: 0 starts another entry.
    pub logical: u64,
    /// The resource entry it is of; `None` for a file entry.
    pub resource: Option<Resource>,
}

/// Counts of one walk.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Census {
    pub archives: u64,
    pub resources: u64,
    pub files: u64,
    pub encrypted: u64,
    pub pieces: u64,
}

/// The pieces of `entry` placed from `start` (one entry's range table).
pub fn place(pieces: &[Piece], start: u64, stored: u64, resource: Option<&Resource>, visit: &mut dyn FnMut(Located)) -> Result<(), Error> {
    let header_slot = if resource.is_some() { 16 } else { 0 };
    let mut at = start + header_slot;
    let mut logical = 0u64;
    for p in pieces {
        let end = logical + u64::from(p.destination);
        let class = match resource {
            None => Class::File,
            Some(r) if end <= u64::from(r.objects) => Class::Objects,
            Some(r) if logical >= u64::from(r.objects) => Class::Gpu,
            Some(_) => return Err(STRADDLES),
        };
        visit(Located { offset: at, piece: *p, class, logical, resource: resource.copied() });
        at += u64::from(p.source) + u64::from(p.pad);
        logical = end;
    }
    if at - start != stored {
        return Err(STORED_SIZE);
    }
    Ok(())
}

/// Walks the archive whose TOC starts at `base` of the file of `size` bytes
/// `read` reads (`read(offset, buf)` fills `buf` exactly): every piece, in
/// entry order. The header's TOC size is a value of the file: it is held
/// against `size` before any memory is asked for it ([`TOC_PAST_FILE`]).
pub fn walk(read: &mut dyn FnMut(u64, &mut [u8]) -> Result<(), Error>, keys: &KeyMaterial, size: u64, base: u64, depth: u32, census: &mut Census, visit: &mut dyn FnMut(Located)) -> Result<(), Error> {
    if depth > MAX_DEPTH {
        return Err(DEPTH);
    }
    let mut head = [0u8; HEADER];
    read(base, &mut head)?;
    let header = Header::parse(&head)?;
    if base.checked_add(u64::from(header.toc)).is_none_or(|end| end > size) {
        return Err(TOC_PAST_FILE);
    }
    let mut bytes = vec![0u8; header.toc as usize];
    bytes[..HEADER].copy_from_slice(&head);
    read(base + HEADER as u64, &mut bytes[HEADER..])?;
    let toc = Toc::open(bytes, keys)?;
    census.archives += 1;
    for entry in 0..toc.entries() {
        if toc.row(ATTR_ENCRYPTED, entry)?.is_some() {
            census.encrypted += 1;
            continue;
        }
        let table = ranges(&toc, entry)?;
        if let Some(row) = toc.row(ATTR_RESOURCE, entry)? {
            census.resources += 1;
            let r = Resource::of(&toc, row)?;
            if let Some(pieces) = table {
                census.pieces += pieces.len() as u64;
                place(&pieces, base + r.offset, r.stored, Some(&r), visit)?;
            }
        } else if let Some(row) = toc.row(ATTR_FILE, entry)? {
            census.files += 1;
            let f = FileEntry::of(&toc, row)?;
            match table {
                Some(pieces) => {
                    census.pieces += pieces.len() as u64;
                    place(&pieces, base + f.offset, f.stored, None, visit)?;
                }
                None if f.stored == f.logical && f.stored >= HEADER as u64 => {
                    let mut magic = [0u8; 4];
                    read(base + f.offset, &mut magic)?;
                    if u32::from_le_bytes(magic) == MAGIC {
                        walk(read, keys, size, base + f.offset, depth + 1, census, visit)?;
                    }
                }
                None => {}
            }
        }
    }
    Ok(())
}
