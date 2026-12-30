//! An RPF9 table of contents: header, decryption, attribute lookup and the
//! rows the read paths use. Pure: bytes in, facts out.

use super::Error;
use super::cipher::{KeyMaterial, cbc_decrypt};

pub const MAGIC: u32 = 0x5250_4639;
/// The plain header the open reads first.
pub const HEADER: usize = 64;

/// File entry (`q0` offset/16 and flag, `q1` stored size/16, `q2` logical size).
pub const ATTR_FILE: u64 = 0x33F7_0DFA_F2C5_0989;
/// Resource entry (class-A size, class-B size, stored size/16, offset/16).
pub const ATTR_RESOURCE: u64 = 0xBA18_0AFB_232D_1B4B;
/// Range table header.
pub const ATTR_RANGES: u64 = 0xE0C1_2D7A_5D48_84C5;
/// Payload key record: an encrypted entry.
pub const ATTR_ENCRYPTED: u64 = 0x2860_30A3_58A7_89FB;

pub const NOT_RPF9: Error = Error("rpf9-header");
pub const LAYOUT_ARM: Error = Error("rpf9-layout-arm");
pub const CIPHER_ARM: Error = Error("rpf9-cipher-arm");
pub const SECTION: Error = Error("rpf9-section");
pub const INDEX_WIDTH: Error = Error("rpf9-index-width");
pub const ROW: Error = Error("rpf9-row");

fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    b.get(at..at + 2).map(|s| u16::from_le_bytes([s[0], s[1]]))
}
fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    b.get(at..at + 4).map(|s| u32::from_le_bytes([s[0], s[1], s[2], s[3]]))
}
fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    b.get(at..at + 8).map(|s| u64::from_le_bytes(s.try_into().unwrap_or_default()))
}
const fn up(x: usize, a: usize) -> usize {
    x.div_ceil(a) * a
}

/// The plain header fields (section 2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    /// TOC size (fixed + variable part).
    pub toc: u32,
    /// End of the fixed part.
    pub fixed_end: u32,
    pub directory: u16,
    pub records: u32,
    pub attributes: u16,
    pub variable: u16,
    pub entries: u32,
    pub width: u8,
    pub layout: u8,
    pub encryption: u8,
    pub plain_tail: u32,
}

impl Header {
    pub fn parse(h: &[u8]) -> Result<Header, Error> {
        if u32_at(h, 0) != Some(MAGIC) || h.len() < HEADER {
            return Err(NOT_RPF9);
        }
        let g32 = |at| u32_at(h, at).ok_or(NOT_RPF9);
        let g16 = |at| u16_at(h, at).ok_or(NOT_RPF9);
        let header = Header {
            toc: g32(4)?,
            fixed_end: g32(8)?,
            directory: g16(0x1A)?,
            records: g32(0x1C)?,
            attributes: g16(0x20)?,
            variable: g16(0x22)?,
            entries: g32(0x24)?,
            width: h[0x2C],
            layout: h[0x2D],
            encryption: h[0x2E],
            plain_tail: g32(0x30)?,
        };
        if header.toc < header.fixed_end || (header.fixed_end as usize) < HEADER || header.variable > header.attributes {
            return Err(NOT_RPF9);
        }
        if header.layout & 1 == 0 {
            // Not decoded, no shipped TOC uses it.
            return Err(LAYOUT_ARM);
        }
        if !matches!(header.width, 1 | 2 | 4) {
            return Err(INDEX_WIDTH);
        }
        Ok(header)
    }

    /// Start of the record area.
    pub fn records_at(&self) -> usize {
        HEADER + up(8 * usize::from(self.directory), 16)
    }
}

/// One attribute descriptor (`{hash, rows, offset, stride}`, 24 bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Descriptor {
    hash: u64,
    offset: u32,
    stride: u16,
}

/// A decrypted table of contents.
pub struct Toc {
    pub header: Header,
    bytes: Vec<u8>,
    descriptors: Vec<Descriptor>,
    fixed_index: usize,
    fixed_data: usize,
    variable_index: usize,
    variable_data: usize,
}

impl Toc {
    /// Decrypts `bytes` (the first `header.toc` bytes of the archive) and lays
    /// out its sections (sections 2 and 3).
    pub fn open(mut bytes: Vec<u8>, keys: &KeyMaterial) -> Result<Toc, Error> {
        let header = Header::parse(&bytes)?;
        if bytes.len() != header.toc as usize {
            return Err(SECTION);
        }
        let records = header.records_at();
        let records_len = header.records as usize;
        let tail = header.plain_tail as usize;
        let fixed_end = header.fixed_end as usize;
        if records + records_len > fixed_end || tail > records_len {
            return Err(SECTION);
        }
        if header.encryption != 0 {
            // The `& 1` arm is the only one shipped.
            if header.encryption & 1 == 0 || header.encryption >> 1 != keys.stage1_selector {
                return Err(CIPHER_ARM);
            }
            let alg = keys.algorithm(keys.stage1_algorithm_index)?;
            let schedule = keys.schedule(keys.stage1_key_id, alg)?;
            let ranges = [(HEADER, up(8 * usize::from(header.directory), 16)), (records, records_len - tail)];
            cbc_decrypt(keys, &schedule, &keys.stage1_iv, &mut bytes, &ranges)?;
        }
        // Stage 2: the directory's type-1 record names the key.
        let key_record = (0..usize::from(header.directory)).find_map(|i| {
            let at = HEADER + 8 * i;
            (u16_at(&bytes, at) == Some(1)).then(|| u32_at(&bytes, at + 4)).flatten()
        });
        if let Some(offset) = key_record {
            let at = records + offset as usize;
            let id = u32_at(&bytes, at).ok_or(SECTION)?;
            let index = u16_at(&bytes, at + 4).ok_or(SECTION)?;
            let iv: [u8; 16] = bytes.get(at + 6..at + 22).and_then(|s| s.try_into().ok()).ok_or(SECTION)?;
            let schedule = keys.schedule(id, keys.algorithm(index)?)?;
            let start = records + records_len - tail;
            cbc_decrypt(keys, &schedule, &iv, &mut bytes, &[(start, fixed_end - start)])?;
            if header.toc > header.fixed_end {
                let len = header.toc as usize - fixed_end;
                cbc_decrypt(keys, &schedule, &iv, &mut bytes, &[(fixed_end, len)])?;
            }
        }
        let desc_at = up(records + records_len, 16);
        let attributes = usize::from(header.attributes);
        let mut descriptors = Vec::with_capacity(attributes);
        for i in 0..attributes {
            let at = desc_at + 24 * i;
            descriptors.push(Descriptor {
                hash: u64_at(&bytes, at).ok_or(SECTION)?,
                offset: u32_at(&bytes, at + 12).ok_or(SECTION)?,
                stride: u16_at(&bytes, at + 16).ok_or(SECTION)?,
            });
        }
        let width = usize::from(header.width);
        let entries = header.entries as usize;
        let fixed = attributes - usize::from(header.variable);
        let fixed_index = up(desc_at + 24 * attributes, width);
        let fixed_data = up(fixed_index + width * entries * fixed, 8);
        let variable_index = up(fixed_end, width);
        let variable_data = up(variable_index + width * entries * usize::from(header.variable), 8);
        Ok(Toc { header, bytes, descriptors, fixed_index, fixed_data, variable_index, variable_data })
    }

    /// The decrypted bytes.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    pub fn entries(&self) -> u32 {
        self.header.entries
    }

    /// Whether the table has attribute `hash` at all.
    pub fn has_attribute(&self, hash: u64) -> bool {
        self.descriptors.iter().any(|d| d.hash == hash)
    }

    /// The TOC offset of entry `entry`'s row of attribute `hash`, or `None` when
    /// it has none.
    pub fn row(&self, hash: u64, entry: u32) -> Result<Option<usize>, Error> {
        let Some(a) = self.descriptors.iter().position(|d| d.hash == hash) else { return Ok(None) };
        let d = self.descriptors[a];
        let width = usize::from(self.header.width);
        let fixed = self.descriptors.len() - usize::from(self.header.variable);
        let (index, data, count, column) = if a < fixed {
            (self.fixed_index, self.fixed_data, fixed, a)
        } else {
            (self.variable_index, self.variable_data, usize::from(self.header.variable), a - fixed)
        };
        let at = index + width * (entry as usize * count + column);
        let slot = self.bytes.get(at..at + width).ok_or(ROW)?;
        let slot = slot.iter().rev().fold(0u64, |v, &b| (v << 8) | u64::from(b));
        if slot == (1u64 << (8 * width)) - 1 {
            return Ok(None);
        }
        let row = data + d.offset as usize + slot as usize * usize::from(d.stride);
        if row + usize::from(d.stride) > self.bytes.len() {
            return Err(ROW);
        }
        Ok(Some(row))
    }

    pub fn u32_at(&self, at: usize) -> Result<u32, Error> {
        u32_at(&self.bytes, at).ok_or(ROW)
    }
    pub fn u64_at(&self, at: usize) -> Result<u64, Error> {
        u64_at(&self.bytes, at).ok_or(ROW)
    }
    pub fn u8_at(&self, at: usize) -> Result<u8, Error> {
        self.bytes.get(at).copied().ok_or(ROW)
    }
}

/// The file type of an entry with no type (the module-by-type table answers it
/// with none).
pub const NO_FILE_TYPE: u8 = 0xFF;

/// A resource entry (`0xBA18…`, 20 bytes: sizes, stored size, offset,
/// file type byte 16, flag byte 17).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Resource {
    /// Class-A (virtual) bytes: the objects.
    pub objects: u32,
    /// Class-B (physical) bytes: the GPU content.
    pub gpu: u32,
    pub stored: u64,
    pub offset: u64,
    /// The entry's file type, row byte 16 (device slot `+0x2C0`: resource row
    /// `+16`). The engine registers the entry with the streaming module of this
    /// type (the table a module fills at its registration from its own type).
    pub file_type: u8,
}

impl Resource {
    pub fn of(toc: &Toc, row: usize) -> Result<Resource, Error> {
        Ok(Resource {
            objects: toc.u32_at(row)? & 0x7FFF_FFF0,
            gpu: toc.u32_at(row + 4)? & 0xFFFF_FFF0,
            stored: u64::from(toc.u32_at(row + 8)?) * 16,
            offset: u64::from(toc.u32_at(row + 12)?) * 16,
            file_type: toc.u8_at(row + 16)?,
        })
    }
}

/// A file entry (`0x33F7…`, 24 bytes).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileEntry {
    pub offset: u64,
    pub stored: u64,
    pub logical: u64,
}

impl FileEntry {
    pub fn of(toc: &Toc, row: usize) -> Result<FileEntry, Error> {
        const M40: u64 = (1 << 40) - 1;
        Ok(FileEntry {
            offset: (toc.u64_at(row)? & M40) * 16,
            stored: (toc.u64_at(row + 8)? & M40) * 16,
            logical: toc.u64_at(row + 16)? & ((1 << 44) - 1),
        })
    }
}

/// One range-table piece.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Piece {
    pub source: u32,
    pub pad: u32,
    pub destination: u32,
    /// 3 = zlib; else stored.
    pub codec: u8,
}

/// The zlib codec value.
pub const CODEC_ZLIB: u8 = 3;

pub const RANGE_FORMAT: Error = Error("rpf9-range-format");

/// Decodes range entry `e` of `format` (section 5).
pub fn piece(e: u64, format: u8) -> Result<Piece, Error> {
    let p = match format {
        2 => {
            let pad = ((e >> 58) & 0xF) as u32;
            Piece { source: (((e >> 28) & 0xFFF_FFF0) as u32).wrapping_sub(pad), pad, destination: ((e << 4) & 0xFFF_FFF0) as u32, codec: (e >> 62) as u8 }
        }
        3 => {
            let w0 = (e & 0xFFFF) as u32;
            let w1 = ((e >> 16) & 0xFFFF) as u32;
            Piece { source: 0x10000 - w1, pad: w1 & 0xF, destination: 0x10000 - w0, codec: ((e >> 60) & 3) as u8 }
        }
        4 => {
            let pad = ((e >> 52) & 0xF) as u32;
            Piece { source: (((e >> 24) & 0xFFF_FFF0) as u32).wrapping_sub(pad), pad, destination: (e & 0xFFF_FFFF) as u32, codec: ((e >> 56) & 3) as u8 }
        }
        _ => return Err(RANGE_FORMAT),
    };
    Ok(p)
}

/// Entry `entry`'s range table (row `{u32 rel, u16 count, u8, u8 format}`,
/// entries at `row + rel`), or `None` when it has none.
pub fn ranges(toc: &Toc, entry: u32) -> Result<Option<Vec<Piece>>, Error> {
    let Some(row) = toc.row(ATTR_RANGES, entry)? else { return Ok(None) };
    let rel = toc.u32_at(row)? as usize;
    let count = usize::from(u16::from_le_bytes([toc.u8_at(row + 4)?, toc.u8_at(row + 5)?]));
    let format = toc.u8_at(row + 7)?;
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        out.push(piece(toc.u64_at(row + rel + 8 * i)?, format)?);
    }
    Ok(Some(out))
}
