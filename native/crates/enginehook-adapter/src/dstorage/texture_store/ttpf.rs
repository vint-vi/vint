//! The title's `.ttpf` texture stores read without the title, for
//! `enginehook prewarm`. Pure: bytes in, facts
//! out; every rule mirrors the engine function named at it.
//!
//! - **RDS5 container**: dword `+0` `RDS5`, dword `+4` node count, `count`
//!   8-byte nodes at `+0x10`, a 16-byte trailer after them. A node's logical
//!   start is page `(E >> 30) & 0x3FFFFF`; the last node is the end sentinel.
//! - **Request split**: a logical range becomes one request per node
//!   ([`split`]); a typed node (`E & 0x3C000000`) is read whole.
//! - **ETPF table**: logical `+0` the 16-byte header (magic `ETPF`, byte `+5`
//!   bit 1, dword `+8` entry count), then the 16-byte pairs `(a1, a2)`; the
//!   page's base page is `a2 & 0x1FFFFF`.
//! - **Layout record** ([`layout_record`]): the 56-byte record the engine
//!   builds from one pair.
//! - **Stream offset**: `(base + start[s] * planes) << 12`.

use std::io::Read as _;
use std::os::windows::fs::FileExt;
use std::path::Path;

use enginehook_contract::refusal::Refusal;

use crate::dstorage::textures::stream::{RECORD_BYTES, backing_bytes, desc_shape};

/// Not an RDS5 store (every shipped `.ttpf` is one).
pub const NOT_RDS5: Refusal = Refusal::new("prewarm-not-rds5");
/// The ETPF header or its pairs are not where the parser reads them.
pub const ETPF_HEADER: Refusal = Refusal::new("prewarm-etpf-header");
/// A range the engine's split stops on (`int3`): a typed node not read
/// whole, a range before its node or past the sentinel.
pub const NODE_SPLIT: Refusal = Refusal::new("prewarm-node-split");
/// The store could not be read.
pub const STORE_IO: Refusal = Refusal::new("prewarm-store-io");
/// An XG-branch pair whose descriptor has no layout.
pub const XG_LAYOUT: Refusal = Refusal::new("prewarm-xg-layout");

/// Stream byte sizes the pair's `a2` indexes (5 bits).
pub const SIZES: [u32; 32] = [
    0x0, 0x1000, 0x2000, 0x3000, 0x4000, 0x5000, 0x6000, 0x7000, 0x8000, 0xb000, 0xc000, 0x10000, 0x18000, 0x20000, 0x30000,
    0x40000, 0x80000, 0x100000, 0x200000, 0x400000, 0x16000, 0x12000, 0x50000, 0x60000, 0x90000, 0xc0000, 0x110000, 0x180000,
    0x210000, 0, 0, 0,
];

const RDS5: u32 = 0x3553_4452;
const ETPF: u32 = 0x4650_5445;
const TYPED: u64 = 0x3C00_0000;

/// One request of the split: what `EnqueueRequest` receives.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chunk {
    /// Logical offset of the request's first byte.
    pub logical: u64,
    pub physical: u64,
    pub source_size: u32,
    pub destination_size: u32,
    /// `DSTORAGE_REQUEST_OPTIONS` as the split writes them.
    pub options: u64,
}

fn vpage(e: u64) -> u64 {
    (e >> 30) & 0x3F_FFFF
}

/// The engine's split of `size` logical bytes at `logical` over the node table
/// `nodes` (the RDS5 arm), in request order.
pub fn split(nodes: &[u64], mut logical: u64, mut size: u64) -> Result<Vec<Chunk>, Refusal> {
    if nodes.len() < 2 {
        return Err(NOT_RDS5);
    }
    // The binary search: the last node whose page is at or below the
    // target, over every node after the first (the sentinel included).
    let target = (logical >> 12) & 0x3F_FFFF;
    let mut i = nodes[1..].partition_point(|&e| vpage(e) <= target);
    let mut out = Vec::new();
    while size != 0 {
        if i + 1 >= nodes.len() {
            return Err(NODE_SPLIT);
        }
        let (e, next) = (nodes[i], nodes[i + 1]);
        let vstart = vpage(e) << 12;
        if logical < vstart {
            return Err(NODE_SPLIT);
        }
        let len = u64::from(((next >> 30) as u32).wrapping_sub((e >> 30) as u32).wrapping_shl(12));
        let chunk = size.min(len);
        let typed = e & TYPED != 0;
        if typed && (logical != vstart || size < len) {
            return Err(NODE_SPLIT);
        }
        let physical = u64::from(((e as u32).wrapping_shl(8)).wrapping_add((logical - vstart) as u32));
        let source_size = if typed {
            ((next as u32).wrapping_sub(e as u32)).wrapping_shl(8).wrapping_sub((e >> 52) as u32)
        } else {
            chunk as u32
        };
        let t = (e >> 26) & 0xF;
        let mut options = u64::from(e & 0x2000_0000 != 0);
        if t < 8 {
            options |= 2 * t;
        }
        options |= match t {
            9 => 0x20,
            0xB => 0x60,
            0xC => 0x40,
            0xD => 0x80,
            _ => 0,
        };
        out.push(Chunk { logical, physical, source_size, destination_size: chunk as u32, options });
        i += 1;
        logical += chunk;
        size -= chunk;
    }
    Ok(out)
}

/// One `.ttpf` page entry: its pair and base page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Page {
    pub a1: u64,
    pub a2: u64,
}

impl Page {
    pub fn base(&self) -> u64 {
        self.a2 & 0x1F_FFFF
    }
}

/// The logical offset of stream `stream` of a page.
pub fn stream_offset(base: u64, record: &crate::dstorage::textures::stream::LayoutRecord, stream: u32) -> u64 {
    (base + u64::from(record.start[stream as usize]) * u64::from(record.planes)) << 12
}

/// The node table of an RDS5 header; `head` holds at least the first
/// `0x10 + 8 * count` bytes.
pub fn nodes(head: &[u8]) -> Result<Vec<u64>, Refusal> {
    let word = |at: usize| head.get(at..at + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    if word(0) != Some(RDS5) {
        return Err(NOT_RDS5);
    }
    let count = word(4).ok_or(NOT_RDS5)? as usize;
    let table = head.get(0x10..0x10 + 8 * count).ok_or(NOT_RDS5)?;
    Ok(table.chunks_exact(8).map(|b| u64::from_le_bytes(b.try_into().unwrap_or_default())).collect())
}

/// Bytes `logical..logical + out.len()` of a store, where every node they
/// touch is plain (the ETPF table): node by node, each at its physical
/// offset.
pub fn read_plain(file: &std::fs::File, nodes: &[u64], mut logical: u64, mut out: &mut [u8]) -> Result<(), Refusal> {
    while !out.is_empty() {
        let i = nodes.partition_point(|&e| vpage(e) << 12 <= logical);
        if i == 0 || i >= nodes.len() {
            return Err(ETPF_HEADER);
        }
        let (e, next) = (nodes[i - 1], nodes[i]);
        if e & TYPED != 0 {
            return Err(ETPF_HEADER);
        }
        let vstart = vpage(e) << 12;
        let take = ((vpage(next) << 12) - logical).min(out.len() as u64) as usize;
        let physical = (e & 0xFF_FFFF) << 8;
        let (now, rest) = std::mem::take(&mut out).split_at_mut(take);
        read_exact_at(file, physical + (logical - vstart), now)?;
        out = rest;
        logical += take as u64;
    }
    Ok(())
}

fn read_exact_at(file: &std::fs::File, mut offset: u64, mut out: &mut [u8]) -> Result<(), Refusal> {
    while !out.is_empty() {
        let n = file.seek_read(out, offset).map_err(|_| STORE_IO)?;
        if n == 0 {
            return Err(STORE_IO);
        }
        offset += n as u64;
        out = &mut out[n..];
    }
    Ok(())
}

/// An open store: its node table and pages.
pub struct Store {
    pub file: std::fs::File,
    pub nodes: Vec<u64>,
    pub pages: Vec<Page>,
}

impl Store {
    /// Opens `path` and reads its node table and ETPF pairs.
    pub fn open(path: &Path) -> Result<Store, Refusal> {
        let mut file = std::fs::File::open(path).map_err(|_| STORE_IO)?;
        let mut head = vec![0u8; 0x10];
        file.read_exact(&mut head).map_err(|_| NOT_RDS5)?;
        let count = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
        if u32::from_le_bytes([head[0], head[1], head[2], head[3]]) != RDS5 {
            return Err(NOT_RDS5);
        }
        // VINT, 2026-12-31. A file check may encounter a corrupt count.
        // Both tables are stored plain and cannot exceed the whole file.
        let len = file.metadata().map_err(|_| STORE_IO)?.len();
        if 0x10 + 8 * count as u64 > len {
            return Err(NOT_RDS5);
        }
        head.resize(0x10 + 8 * count, 0);
        read_exact_at(&file, 0, &mut head)?;
        let nodes = nodes(&head)?;
        let mut etpf = [0u8; 16];
        read_plain(&file, &nodes, 0, &mut etpf)?;
        let pairs = u32::from_le_bytes([etpf[8], etpf[9], etpf[10], etpf[11]]);
        if 0x10 + 16 * u64::from(pairs) > len {
            return Err(ETPF_HEADER);
        }
        let pages = pages(&etpf, |at, out| read_plain(&file, &nodes, at, out))?;
        Ok(Store { file, nodes, pages })
    }

    /// The split of a logical range of this store.
    pub fn split(&self, logical: u64, size: u64) -> Result<Vec<Chunk>, Refusal> {
        split(&self.nodes, logical, size)
    }

    /// The physical bytes of one request.
    pub fn read(&self, chunk: &Chunk, out: &mut [u8]) -> Result<(), Refusal> {
        read_exact_at(&self.file, chunk.physical, out)
    }
}

/// The pairs after the ETPF header `head` (byte `+5` bit 1, count at `+8`);
/// `read` reads logical bytes.
pub fn pages(head: &[u8; 16], read: impl FnOnce(u64, &mut [u8]) -> Result<(), Refusal>) -> Result<Vec<Page>, Refusal> {
    if u32::from_le_bytes([head[0], head[1], head[2], head[3]]) != ETPF || head[5] & 2 == 0 {
        return Err(ETPF_HEADER);
    }
    let n = u32::from_le_bytes([head[8], head[9], head[10], head[11]]) as usize;
    let mut raw = vec![0u8; 16 * n];
    read(16, &mut raw)?;
    Ok(raw
        .chunks_exact(16)
        .map(|p| Page { a1: u64::from_le_bytes(p[..8].try_into().unwrap_or_default()), a2: u64::from_le_bytes(p[8..].try_into().unwrap_or_default()) })
        .collect())
}

pub fn descriptor(a1: u64, a2: u64) -> [u8; 14] {
    let xg_branch = xg(a1, a2);
    let format = ((a1 >> 35) & 0x7F) as u8;
    let mut d = [0u8; 14];
    d[0..2].copy_from_slice(&((a1 & 0x3FFF) as u16 + 1).to_le_bytes());
    d[2..4].copy_from_slice(&(((a1 >> 14) & 0x3FFF) as u16 + 1).to_le_bytes());
    d[4..6].copy_from_slice(&(((a1 >> 42) & 0x7FF) as u16 + 1).to_le_bytes());
    d[6] = ((a1 >> 53) & 3) as u8;
    d[7] = format;
    d[8] = 4 * u8::from(xg_branch) + 5;
    d[9] = 0;
    d[10] = (((a1 >> 32) & 7) as u32 + ((a1 as u32) >> 28)) as u8;
    // Depth formats (bit mask 0x80010000100000, or 118): byte 11 set, byte 12
    // set for 20 and 118; the sixth argument is 0, so no other format sets 11.
    let depth = (format <= 0x37 && (0x0080_0100_0010_0000u64 >> format) & 1 != 0) || format == 118;
    d[11] = u8::from(depth);
    d[12] = u8::from(format == 20 || format == 118);
    d[12] = (16 * u8::from(xg_branch)) | (d[12] & 0xAF) | 0x40;
    d[13] = ((a1 >> 48) as u8 & 0x80) | ((a1 >> 54) as u8 & 0x40);
    d
}

/// Whether the builder takes its XG branch.
pub fn xg(a1: u64, a2: u64) -> bool {
    a1 & 0x0700_0000_0000_0000 == 0 && a2 & 0x0018_0000_0000_0000 == 0
}

/// The 56-byte layout record the engine builds from `(a1, a2)`: words,
/// descriptor, stream table, planes, stride and backing bytes (the fields the
/// stream plan reads; `+0x16` and `+0x30` are not built).
pub fn layout_record(a1: u64, a2: u64) -> Result<[u8; RECORD_BYTES], Refusal> {
    let word0 = a1 as u32;
    let word1 = (a1 >> 32) as u32;
    let sel = word1 & 7;
    let n = sel + u32::from(word0 >= 0x1000_0000);
    let mut b = [0u8; RECORD_BYTES];
    b[0..4].copy_from_slice(&word0.to_le_bytes());
    b[4..8].copy_from_slice(&word1.to_le_bytes());
    let desc = descriptor(a1, a2);
    b[8..0x16].copy_from_slice(&desc);
    let put16 = |b: &mut [u8; RECORD_BYTES], at: usize, v: u16| b[at..at + 2].copy_from_slice(&v.to_le_bytes());
    if xg(a1, a2) {
        xg_table(&mut b, &desc, sel, n)?;
        return Ok(b);
    }
    let kind = desc[6];
    let array = u16::from_le_bytes([desc[4], desc[5]]);
    let size = desc_shape(&desc).map(|(_, l)| l.size).unwrap_or(0);
    let bytes = backing_bytes(size);
    b[0x2C..0x30].copy_from_slice(&(bytes as u32).to_le_bytes());
    let flag = word1 & 0x0800_0000 != 0;
    let mut planes = if kind == 3 { 1 } else { array };
    if a2 & 0x0007_FFFF_FFE0_0000 == 0 {
        // No stream table: one stream of the whole backing.
        let pages = bytes.div_ceil(4096) as u16;
        put16(&mut b, 0x20, pages);
        put16(&mut b, 0x22, pages);
        put16(&mut b, 0x28, planes);
        return Ok(b);
    }
    if flag {
        planes = 1;
    }
    put16(&mut b, 0x28, planes);
    let max = (word1 >> 24) & 7;
    let sizes = [21, 26, 31, 36].map(|shift| SIZES[((a2 >> shift) & 0x1F) as usize] >> 12);
    let mut run = 0u32;
    for stream in 0..n as usize {
        let slot = n as usize - 1 - stream;
        let own = sizes[stream];
        let cumulative = run + own;
        let (start, count) = if (stream as u32) < max && !flag { (0, cumulative) } else { (run, own) };
        put16(&mut b, 0x18 + 2 * slot, start as u16);
        put16(&mut b, 0x20 + 2 * slot, count as u16);
        run = cumulative;
    }
    Ok(b)
}

/// The native computer's tiling over the descriptor's layout (tail at tile 0
/// of each slice, standard mips above it), packed as the engine packs it
/// (`start | width << 16 | height << 24`), the mips from `sel` on merged into
/// one entry, then the record fields.
fn xg_table(b: &mut [u8; RECORD_BYTES], desc: &[u8; 14], sel: u32, n: u32) -> Result<(), Refusal> {
    let (shape, l) = desc_shape(desc).map_err(|_| XG_LAYOUT)?;
    let tile = 1u64 << 16;
    let total = (l.size / tile) as u32;
    let per_slice = total / shape.depth;
    let standard = l.first_tail_mip.min(shape.mips) as usize;
    let mut e = [0u32; 17];
    let mut tiles = 0u32;
    for (m, entry) in e.iter_mut().enumerate().take(standard) {
        let mip = &l.mips[m];
        let (w, h) = (mip.pitch / l.block[0], mip.rows / l.block[1]);
        tiles += (w & 0xFF) * (h & 0xFF);
        *entry = ((mip.offset / tile) as u32 & 0xFFFF) | ((w & 0xFF) << 16) | (h << 24);
    }
    if standard < shape.mips as usize {
        e[standard] = ((per_slice.wrapping_sub(tiles)) & 0xFF) << 16 | 1 << 24;
    }
    let mut k = standard;
    while k as u32 > sel {
        let (lo, hi) = (e[k - 1], e[k]);
        let merged = (lo >> 16 & 0xFF) * (lo >> 24) + (hi >> 16 & 0xFF);
        e[k - 1] = (hi & 0xFFFF) | (merged & 0xFF) << 16 | 1 << 24;
        k -= 1;
    }
    for j in 0..n as usize {
        let start = 16 * (e[j] & 0xFFFF) as u16;
        let count = 16 * ((e[j] >> 16 & 0xFF) * (e[j] >> 24)) as u16;
        b[0x18 + 2 * j..0x1A + 2 * j].copy_from_slice(&start.to_le_bytes());
        b[0x20 + 2 * j..0x22 + 2 * j].copy_from_slice(&count.to_le_bytes());
    }
    b[0x16..0x18].copy_from_slice(&(total as u16).to_le_bytes());
    b[0x28..0x2A].copy_from_slice(&(shape.depth as u16).to_le_bytes());
    b[0x2A..0x2C].copy_from_slice(&(16 * per_slice as u16).to_le_bytes());
    b[0x2C..0x30].copy_from_slice(&(total << 16).to_le_bytes());
    Ok(())
}

#[cfg(test)]
#[path = "tests_ttpf.rs"]
mod tests;
