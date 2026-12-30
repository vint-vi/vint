//! Seam `content/texture-stream` (plan layer): one streamed world texture's
//! residency change, decoded once from the engine's layout record into the
//! native read and the mips it fills.
//!
//! The engine record is the 56-byte layout record of the page record; the
//! residency change is the ring entry's current `tag` and wanted `state`, read
//! by the block completion. The read list is the engine's own; natively it
//! lands in staging and only the mips it covers are copied into the slot's one
//! full-chain texture (D1). Nothing here looks at the bytes read.
//!
//! Each stream ends exactly at a mip end of the GFX10 [`Layout`] of the
//! descriptor, the smallest stream starts at 0, and stream `s` ends at mip
//! `s`. Ordinary cubes and arrays do not match and stop by name. Ordinary
//! volumes (kind 3, `SW_4KB_S` thick, planes 1) are one whole-image stream,
//! checked against the layout (`volume_table`).
//!
//! Cubes (kind 2, ordinary branch, record flag `layout+4 & 0x8000000`) are
//! six slice-outer faces ([`Layout`]); every
//! stream `s` is the whole console image of the chain from mip `s`
//! ([`cube_table`]), read standalone and decoded into mips `s..` of the
//! full-chain texture.
//!
//! XG-branch records (descriptor byte 12 bit 4) take their stream table from
//! the texture computer (answered natively from the same [`Layout`]) and are
//! `SW_64KB_D`: both descriptor builds on this path pass the gate (`r9b = 1`),
//! and the gate with byte 12 bit 4 set and bit 3 clear writes `0x10A`. The
//! selector byte (9) is not the mode there.

use enginehook_contract::refusal::Refusal;
use enginehook_contract::texture::{Builder, Desc, Dimension, Layout, Swizzle, builder_layout, format};

/// The record's descriptor names a layout word other than the two its
/// branches write (`0x105` ordinary, `0x10A` XG), or a selector byte that
/// disagrees with its branch bit.
pub const LAYOUT_WORD: Refusal = Refusal::new("texture-stream-layout-word");
/// An XG-branch record whose stream table (planes, slice stride, backing
/// size, 64 KiB stream sizes) disagrees with the [`Layout`] of its descriptor.
pub const XG_TABLE: Refusal = Refusal::new("texture-stream-xg-table");
/// A plane count (`+0x28`) other than the one its branch writes: 1 for an
/// ordinary single-slice 2D texture or a volume (kind 3 forces 1), the array
/// size on the XG branch.
pub const PLANES_UNPORTED: Refusal = Refusal::new("texture-stream-planes-unported");
/// Descriptor kind 0: a streamed 1D texture.
pub const ONE_D_UNPORTED: Refusal = Refusal::new("texture-stream-1d-unported");
/// Descriptor kind 2 without the record's chain flag, or not six faces.
pub const CUBE_UNPORTED: Refusal = Refusal::new("texture-stream-cube-unported");
/// A cube (kind 2) from the XG branch.
pub const CUBE_XG_UNPORTED: Refusal = Refusal::new("texture-stream-cube-xg-unported");
/// A chain-flag record (every stream a standalone image) that is not an
/// ordinary cube.
pub const CHAIN_UNPORTED: Refusal = Refusal::new("texture-stream-chain-unported");
/// A cube whose streams are not each the whole console image of its chain
/// from mip `s` (`count[s]` against the [`Layout`] of [`Desc::chain`]),
/// whose backing (`+0x2C`) is not the full layout's, or whose `max` does not
/// make every state a standalone read.
pub const CUBE_TABLE: Refusal = Refusal::new("texture-stream-cube-table");
/// An ordinary-branch 2D array (stride `+0x2A` is 0 there).
pub const ARRAY_UNPORTED: Refusal = Refusal::new("texture-stream-array-unported");
/// A volume (kind 3) from the XG branch (`SW_64KB_D` 3D).
pub const VOLUME_XG_UNPORTED: Refusal = Refusal::new("texture-stream-volume-xg-unported");
/// A volume whose record is not one whole-image stream: more than one
/// stream, a stream not at 0, or a backing size (`+0x2C`) or stream size
/// other than the [`Layout`] of its descriptor.
pub const VOLUME_TABLE: Refusal = Refusal::new("texture-stream-volume-table");
/// The descriptor has no format row or [`Layout::new`] refuses it.
pub const SHAPE: Refusal = Refusal::new("texture-stream-shape");
/// `tag`/`state` outside the record's stream count, or a stream that does
/// not start where the engine's own read assumes.
pub const STATE: Refusal = Refusal::new("texture-stream-state");
/// A read range that is not a whole set of mips of the layout.
pub const PARTIAL_MIP: Refusal = Refusal::new("texture-stream-partial-mip");

const STREAM_BIND: u16 = 8;
/// Descriptor byte 12 bit 4: the layout builder's XG branch.
const XG_BRANCH: u8 = 0x10;
/// Record `+4` bit 27 (`.ttpf` shape bit 59): every stream is a standalone
/// image (module note "Cubes").
const CHAIN_FLAG: u32 = 0x0800_0000;
/// One 64 KiB tile in 4 KiB units: the XG table's unit.
const TILE_PAGES: u16 = 16;

/// The engine layout record, field by field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LayoutRecord {
    /// `+0x00`: low dword of the `.ttpf` shape qword.
    pub word0: u32,
    /// `+0x04`: high dword (`sel` bits 0-2, flag bit 27, `max` bits 24-26).
    pub word1: u32,
    /// `+0x08`: the 14-byte compact texture descriptor.
    pub desc: [u8; 14],
    /// `+0x18`: stream start, 4 KiB units.
    pub start: [u16; 4],
    /// `+0x20`: stream size, 4 KiB units.
    pub count: [u16; 4],
    /// `+0x28`.
    pub planes: u16,
    /// `+0x2A`.
    pub stride: u16,
    /// `+0x2C`: backing bytes.
    pub bytes: u32,
    /// `+0x30`.
    pub subblock: u16,
}

/// Size of the engine record.
pub const RECORD_BYTES: usize = 0x38;

fn u16_at(b: &[u8; RECORD_BYTES], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8; RECORD_BYTES], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

impl LayoutRecord {
    /// Decodes the record's bytes as the engine stores them.
    pub fn from_bytes(b: &[u8; RECORD_BYTES]) -> Self {
        let mut desc = [0u8; 14];
        desc.copy_from_slice(&b[0x08..0x16]);
        Self {
            word0: u32_at(b, 0x00),
            word1: u32_at(b, 0x04),
            desc,
            start: [0, 1, 2, 3].map(|s| u16_at(b, 0x18 + 2 * s)),
            count: [0, 1, 2, 3].map(|s| u16_at(b, 0x20 + 2 * s)),
            planes: u16_at(b, 0x28),
            stride: u16_at(b, 0x2A),
            bytes: u32_at(b, 0x2C),
            subblock: u16_at(b, 0x30),
        }
    }

    /// `layout+4 & 7`.
    pub fn sel(&self) -> u32 {
        self.word1 & 7
    }

    /// `byte[layout+7] & 7`: the deepest state served by a standalone prefix.
    pub fn max(&self) -> u32 {
        (self.word1 >> 24) & 7
    }

    /// `dword[layout] >= 0x10000000`.
    pub fn adj(&self) -> u32 {
        u32::from(self.word0 >= 0x1000_0000)
    }

    /// Number of streams: a state `v` reads stream `streams() - v`.
    pub fn streams(&self) -> u32 {
        self.sel() + self.adj()
    }

    /// `layout+4 & 0x8000000`: the builder writes `start`/`count` per stream
    /// (never the cumulative prefix) and planes 1, and the finalise skips the view
    /// update while an old block remains. Shipped only on ordinary cubes.
    pub fn chains(&self) -> bool {
        self.word1 & CHAIN_FLAG != 0
    }

    /// Engine (DXGI) format number, compact `+7`.
    pub fn format(&self) -> u32 {
        u32::from(self.desc[7])
    }
}

/// The streamed texture's shape: the portable description, its console layout
/// and the engine format number the booked texture is created with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StreamTexture {
    pub desc: Desc,
    pub format: u32,
    pub layout: Layout,
}

/// Whether the descriptor came from the layout builder's XG branch.
pub fn xg_branch(desc: &[u8; 14]) -> bool {
    desc[12] & XG_BRANCH != 0
}

/// The console mode of a streamed slot: the word both gated descriptor
/// builds on this path write from the record's descriptor (module note).
/// Each branch writes exactly one word; any other is refused by name.
pub fn desc_swizzle(desc: &[u8; 14]) -> Result<Swizzle, Refusal> {
    let word = builder_layout(&Builder { selector: desc[8], gate: true, kind: desc[6], bind: STREAM_BIND, compact_flags: desc[12] });
    match (xg_branch(desc), desc[8], word) {
        (false, 5, 0x105) => Ok(Swizzle::SW_4KB_S),
        (true, 9, 0x10A) => Ok(Swizzle::SW_64KB_D),
        _ => Err(LAYOUT_WORD),
    }
}

/// Decodes the slot texture's shape from the 14-byte compact descriptor (the
/// layout record's `+8`). Ported: the ordinary-branch single-slice 2D shape,
/// the XG-branch 2D shape (single slice or array) and the ordinary-branch
/// volume (kind 3, `SW_4KB_S` thick: the descriptor's `+4` is its depth).
pub fn desc_shape(desc: &[u8; 14]) -> Result<(Desc, Layout), Refusal> {
    let width = u32::from(u16::from_le_bytes([desc[0], desc[1]]));
    let height = u32::from(u16::from_le_bytes([desc[2], desc[3]]));
    let array = u16::from_le_bytes([desc[4], desc[5]]);
    let swizzle = desc_swizzle(desc)?;
    let dimension = match (desc[6], xg_branch(desc)) {
        (0, _) => return Err(ONE_D_UNPORTED),
        (2, true) => return Err(CUBE_XG_UNPORTED),
        (2, false) if array != 6 => return Err(CUBE_UNPORTED),
        // A cube is its six faces as array slices (slice-outer, measured).
        (2, false) => Dimension::Tex2d,
        (3, true) => return Err(VOLUME_XG_UNPORTED),
        (3, false) => Dimension::Tex3d,
        // Ordinary-branch arrays carry stride 0 (`+0x2A`): not ported.
        (1, false) if array > 1 => return Err(ARRAY_UNPORTED),
        (1, _) => Dimension::Tex2d,
        _ => return Err(SHAPE),
    };
    if array == 0 || desc[9] != 0 {
        return Err(SHAPE);
    }
    let fmt = format(u32::from(desc[7])).ok_or(SHAPE)?;
    let shape = Desc {
        dimension,
        width,
        height,
        depth: u32::from(array),
        mips: u32::from(desc[10]),
        element_bytes: fmt.bytes,
        block: fmt.block,
        samples: 1,
        swizzle,
    };
    let layout = Layout::new(&shape).map_err(|_| SHAPE)?;
    Ok((shape, layout))
}

/// Decodes the slot texture's shape from the record (compact descriptor at
/// `layout + 8`) and checks its plane and stream counts; an XG-branch record's
/// table is checked against the layout it was computed from (`+0x2A` =
/// `16 * tiles per slice`, `+0x2C` = `total tiles << 16`, stream sizes whole
/// 64 KiB tiles).
pub fn texture(record: &LayoutRecord) -> Result<StreamTexture, Refusal> {
    let (desc, layout) = desc_shape(&record.desc)?;
    if record.streams() == 0 || record.streams() > 4 || record.streams() > desc.mips {
        return Err(STATE);
    }
    if !xg_branch(&record.desc) {
        match (record.desc[6], record.chains()) {
            (2, false) => return Err(CUBE_UNPORTED),
            (2, true) | (_, false) => {}
            (_, true) => return Err(CHAIN_UNPORTED),
        }
        if record.planes != 1 {
            return Err(PLANES_UNPORTED);
        }
        if record.chains() && cube_table(record, &layout).is_some() {
            return Err(CUBE_TABLE);
        }
        if desc.dimension == Dimension::Tex3d && volume_table(record, &layout).is_some() {
            return Err(VOLUME_TABLE);
        }
    } else if xg_table(record, &layout).is_some() {
        return Err(XG_TABLE);
    }
    Ok(StreamTexture { desc, format: record.format(), layout })
}

/// The first volume-table field that disagrees with `layout`: `(field,
/// record, layout)`, or `None` when the record is one whole-image stream.
///
/// A volume's mips live inside every depth slab of the thick `SW_4KB_S` layout
/// (each slab holds the whole chain), so no mip is a contiguous byte range of
/// the image: only the whole image is a read the native upload can place.
/// Planes 1 and stride 0 for kind 3.
pub fn volume_table(record: &LayoutRecord, layout: &Layout) -> Option<(&'static str, u64, u64)> {
    let backing = backing_bytes(layout.size);
    let checks = [
        ("streams", u64::from(record.streams()), 1),
        ("bytes", u64::from(record.bytes), backing),
        ("start", u64::from(record.start[0]), 0),
        ("stride", u64::from(record.stride), 0),
    ];
    if let Some(bad) = checks.into_iter().find(|(_, have, want)| have != want) {
        return Some(bad);
    }
    // The stream covers the image and stays inside the backing's 64 KiB.
    let pages = u64::from(record.count[0]);
    let (need, room) = (layout.size.div_ceil(4096), backing.next_multiple_of(0x1_0000) >> 12);
    (pages < need || pages > room).then_some(("count_pages", pages, need))
}

/// Kept up to `0x18000`, else rounded up to 64 KiB.
pub fn backing_bytes(size: u64) -> u64 {
    if size < 0x18001 { size } else { size.next_multiple_of(0x1_0000) }
}

/// The console layout of `texture`'s chain from mip `top` on (the image a
/// cube's stream `top` holds); `top` 0 is the texture's own layout.
pub fn chain_layout(texture: &StreamTexture, top: u32) -> Result<Layout, Refusal> {
    if top == 0 {
        return Ok(texture.layout.clone());
    }
    let desc = texture.desc.chain(top).ok_or(CUBE_TABLE)?;
    Layout::new(&desc).map_err(|_| CUBE_TABLE)
}

/// The first cube-table field that disagrees with `layout`: `(field, record,
/// layout)`, or `None` when every stream `s` is the whole console image of
/// the chain from mip `s`.
///
/// `count[s]` is `ceil(backing_bytes(size) / 4 KiB)` of
/// `Layout(desc.chain(s))`, and the engine's view of state `v` is the cube of
/// that chain at the block base (kind 2 arm: width/height `>>= mip`, mips
/// `-= mip`, `MostDetailedMip` 0). Each state's read is therefore one
/// standalone stream at offset 0 (`max >= state`).
pub fn cube_table(record: &LayoutRecord, layout: &Layout) -> Option<(&'static str, u64, u64)> {
    let n = record.streams();
    let checks = [
        ("max", u64::from(record.max()).min(u64::from(n)), u64::from(n)),
        ("bytes", u64::from(record.bytes), backing_bytes(layout.size)),
        ("stride", u64::from(record.stride), 0),
    ];
    if let Some(bad) = checks.into_iter().find(|(_, have, want)| have != want) {
        return Some(bad);
    }
    (0..n).find_map(|s| {
        let pages = layout.desc.chain(s).and_then(|d| Layout::new(&d).ok()).map(|l| backing_bytes(l.size).div_ceil(4096));
        let have = u64::from(record.count[s as usize]);
        (pages != Some(have)).then_some(("count_pages", u64::from(s), have))
    })
}

/// The first XG-table field that disagrees with `layout`: `(field, record,
/// layout)`, or `None` when the table is the layout's. Also the stop's
/// diagnostic (`refuse_slot`).
pub fn xg_table(record: &LayoutRecord, layout: &Layout) -> Option<(&'static str, u64, u64)> {
    let slice_pages = layout.slice_size >> 12;
    let checks = [
        ("planes", u64::from(record.planes), u64::from(layout.desc.depth)),
        ("stride_pages", u64::from(record.stride), slice_pages),
        ("bytes", u64::from(record.bytes), layout.size),
        ("max", u64::from(record.max()), 0),
    ];
    if let Some(&bad) = checks.iter().find(|(_, have, want)| have != want) {
        return Some(bad);
    }
    (0..record.streams() as usize)
        .find(|&s| record.start[s] % TILE_PAGES != 0 || record.count[s] % TILE_PAGES != 0)
        .map(|s| ("stream_tiles", s as u64, u64::from(record.count[s])))
}

/// One engine read, natively: file pages relative to the page record's base
/// page, the console image range it fills in slice 0 and the mips
/// (`first..=last`) that range holds (in every slice of an array). `streams`
/// is the inclusive stream range the engine reads; `planes`/`stride` its
/// per-slice repetition.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamRead {
    pub stream: u32,
    pub file_pages: u32,
    pub image_offset: u64,
    pub size: u64,
    pub first_mip: u32,
    pub last_mip: u32,
    /// `(low, high)` stream indices read, inclusive.
    pub streams: (u32, u32),
    /// Array slices (`+0x28`, 1 for a single plane).
    pub planes: u32,
    /// Slice pitch in 4 KiB units (`+0x2A`).
    pub stride: u32,
    /// The staged image's top mip: it is the console image of the chain
    /// from this mip on ([`chain_layout`]); 0 for the whole chain.
    pub top: u32,
}

/// One engine submit of a read: the stream, bytes past that offset, the
/// console image offset and size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Submit {
    pub stream: u32,
    pub file_extra: u64,
    pub dest: u64,
    pub size: u64,
}

impl StreamRead {
    /// The engine's submits, in its order: one for a single plane; per stream
    /// (small mips first) and per plane for an array.
    pub fn submits<'a>(&'a self, record: &'a LayoutRecord) -> impl Iterator<Item = Submit> + 'a {
        let single = (self.planes == 1).then_some(Submit { stream: self.stream, file_extra: 0, dest: self.image_offset, size: self.size });
        let (lo, hi) = self.streams;
        let planes = if self.planes == 1 { 0 } else { self.planes };
        let stride = u64::from(self.stride);
        let per_plane = (lo..=hi).rev().flat_map(move |s| {
            let start = u64::from(record.start[s as usize]);
            let size = (u64::from(record.count[s as usize]) << 12) & 0xFFF_0000;
            (0..u64::from(planes)).map(move |p| Submit { stream: s, file_extra: p * size, dest: (start + p * stride) << 12, size })
        });
        single.into_iter().chain(per_plane)
    }

    /// The end of the furthest submit: the staging the reads need.
    pub fn end(&self, record: &LayoutRecord) -> u64 {
        self.submits(record).map(|s| s.dest + s.size).max().unwrap_or(0)
    }
}

/// What a residency change does natively.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StreamPlan {
    /// `state <= tag`: the full-chain texture already holds the mips; the
    /// engine's view clamp is the whole change (D1). `most_detailed` is
    /// `None` for state 0 (nothing resident).
    Clamp { most_detailed: Option<u32> },
    /// `state > tag`: one read, then the clamp to `most_detailed`.
    Read { read: StreamRead, most_detailed: u32 },
}

/// A downgrade is a clamp only.
pub fn plan(record: &LayoutRecord, texture: &StreamTexture, tag: u32, state: u32) -> Result<StreamPlan, Refusal> {
    let n = record.streams();
    if tag > n || state > n {
        return Err(STATE);
    }
    if state <= tag {
        return Ok(StreamPlan::Clamp { most_detailed: (state != 0).then(|| n - state) });
    }
    let max = record.max();
    let s_state = (n - state) as usize;
    if record.chains() {
        return chain_read(record, texture, tag, state);
    }
    if record.planes > 1 && max < state {
        return planes_read(record, texture, tag, state);
    }
    let (stream, offset, size) = if max >= state {
        // Standalone prefix: stream `s` whole at offset 0.
        if record.start[s_state] != 0 {
            return Err(STATE);
        }
        (s_state, 0u64, u64::from(record.count[s_state]) << 12)
    } else {
        let tag_eff = if tag == 0 || max >= tag { 0 } else { tag };
        let s_tmp = (n - (tag_eff + 1)) as usize;
        let trim = if tag_eff == 0 { 0 } else { record.start[s_tmp] };
        let pages = record.start[s_state].wrapping_add(record.count[s_state]).wrapping_sub(trim);
        (s_tmp, u64::from(record.start[s_tmp]) << 12, u64::from(pages) << 12)
    };
    if record.planes != 1 {
        return Err(PLANES_UNPORTED);
    }
    let (first_mip, last_mip) = if texture.desc.dimension == Dimension::Tex3d {
        // One whole-image stream (`volume_table`): every mip, every slab.
        if offset != 0 || size < texture.layout.size {
            return Err(PARTIAL_MIP);
        }
        (0, texture.desc.mips - 1)
    } else {
        mips_of(&texture.layout, offset, offset + size)?
    };
    if first_mip != s_state as u32 {
        return Err(PARTIAL_MIP);
    }
    let read = StreamRead {
        stream: stream as u32,
        file_pages: u32::from(record.start[stream]) * u32::from(record.planes),
        image_offset: offset,
        size,
        first_mip,
        last_mip,
        streams: (stream as u32, stream as u32),
        planes: 1,
        stride: u32::from(record.stride),
        top: 0,
    };
    Ok(StreamPlan::Read { read, most_detailed: s_state as u32 })
}

/// A chain-flag (cube) upgrade: the engine reads stream `s = n - state` whole
/// at offset 0 (`max >= state`), the console image of the chain from mip `s`;
/// natively only the mips the slot lacks are uploaded, `s ..= n - tag - 1`
/// (all mips from `s` for a first residency), in every face.
fn chain_read(record: &LayoutRecord, texture: &StreamTexture, tag: u32, state: u32) -> Result<StreamPlan, Refusal> {
    let n = record.streams();
    if record.max() < state {
        return Err(CUBE_TABLE);
    }
    let s = n - state;
    let size = u64::from(record.count[s as usize]) << 12;
    if size < chain_layout(texture, s)?.size {
        return Err(CUBE_TABLE);
    }
    let last_mip = if tag == 0 { texture.desc.mips - 1 } else { n - tag - 1 };
    let read = StreamRead {
        stream: s,
        file_pages: u32::from(record.start[s as usize]) * u32::from(record.planes),
        image_offset: 0,
        size,
        first_mip: s,
        last_mip,
        streams: (s, s),
        planes: 1,
        stride: 0,
        top: s,
    };
    Ok(StreamPlan::Read { read, most_detailed: s })
}

/// The deep upgrade of an array (`planes > 1`): every state step
/// `tag + 1 ..= state` reads its own stream `n - step` once per slice. The
/// streams must be adjacent in slice 0 and their union whole mips.
fn planes_read(record: &LayoutRecord, texture: &StreamTexture, tag: u32, state: u32) -> Result<StreamPlan, Refusal> {
    let n = record.streams();
    let (lo, hi) = (n - state, n - tag - 1);
    let end_of = |s: u32| u32::from(record.start[s as usize]) + u32::from(record.count[s as usize]);
    if (lo..hi).any(|s| u32::from(record.start[s as usize]) != end_of(s + 1)) {
        return Err(PARTIAL_MIP);
    }
    let from = u64::from(record.start[hi as usize]) << 12;
    let to = u64::from(end_of(lo)) << 12;
    let (first_mip, last_mip) = mips_of(&texture.layout, from, to)?;
    if first_mip != lo {
        return Err(PARTIAL_MIP);
    }
    let read = StreamRead {
        stream: hi,
        file_pages: u32::from(record.start[hi as usize]) * u32::from(record.planes),
        image_offset: from,
        size: to - from,
        first_mip,
        last_mip,
        streams: (lo, hi),
        planes: u32::from(record.planes),
        stride: u32::from(record.stride),
        top: 0,
    };
    Ok(StreamPlan::Read { read, most_detailed: lo })
}

/// The mips whose bytes lie entirely in `[from, to)` of slice 0, if both ends
/// are mip boundaries of `layout` (the tail pack is the range below the
/// smallest full mip). The image end may be the slice size rounded to 4 KiB.
pub fn mips_of(layout: &Layout, from: u64, to: u64) -> Result<(u32, u32), Refusal> {
    let mips = layout.desc.mips;
    let ftm = layout.first_tail_mip.min(mips);
    let end = |m: u32| if m == 0 { layout.slice_size } else { layout.mips[m as usize - 1].offset };
    let tail_end = if ftm < mips { layout.alignment } else { 0 };
    let to = if to > layout.slice_size && to == layout.slice_size.next_multiple_of(4096) {
        layout.slice_size
    } else {
        to
    };
    if from >= to || to > layout.slice_size {
        return Err(PARTIAL_MIP);
    }
    let boundary = |at: u64| at == 0 || at == tail_end || (0..ftm).any(|m| at == layout.mips[m as usize].offset || at == end(m));
    if !boundary(from) || !boundary(to) {
        return Err(PARTIAL_MIP);
    }
    let mut first = u32::MAX;
    let mut last = 0;
    for m in 0..mips {
        let (lo, hi) = if m < ftm { (layout.mips[m as usize].offset, end(m)) } else { (0, tail_end) };
        if from <= lo && hi <= to {
            first = first.min(m);
            last = last.max(m);
        } else if lo < to && from < hi {
            return Err(PARTIAL_MIP);
        }
    }
    if first == u32::MAX {
        return Err(PARTIAL_MIP);
    }
    Ok((first, last))
}

#[cfg(test)]
#[path = "tests_stream.rs"]
pub(crate) mod tests;
