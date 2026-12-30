//! The XG texture-library ABI and the one decode of an
//! `XG_RESOURCE_DESC` into a portable [`Layout`] plus the filled
//! `XG_RESOURCE_LAYOUT` the computer hands back.
//!
//! Pure: no Win32, no title memory. Everything the computer answers is built
//! here once, at create. A description outside the measured families is a
//! named [`XgRefusal`]; nothing is clamped or guessed.

use enginehook_contract::refusal::Refusal;
use enginehook_contract::texture::{
    Desc, Dimension, Layout, Suggest, Swizzle, format, suggest_swizzle,
};

/// `XG_RESOURCE_DESC` (= `D3D12_RESOURCE_DESC`), 0x38 bytes. The engine's
/// builders fill exactly this record.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct XgResourceDesc {
    pub dimension: u32,
    pub alignment: u64,
    pub width: u64,
    pub height: u32,
    pub depth_or_array_size: u16,
    pub mip_levels: u16,
    pub format: u32,
    pub sample_count: u32,
    pub sample_quality: u32,
    pub layout: u32,
    pub misc_flags: u32,
}

/// One mip of the layout record, 112 bytes. The title reads the four named
/// fields; the rest stays zero.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct XgMipLayout {
    pub size_bytes: u64,
    pub offset_bytes: u64,
    pub slice_2d_size_bytes: u64,
    pub unread_18: u32,
    pub pitch_bytes: u32,
    pub unread_20: [u32; 20],
}

/// One plane of the layout record, 1736 bytes (the engine copies one whole).
/// Of its header the title reads the slice size only.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct XgPlaneLayout {
    pub unread_00: [u64; 2],
    pub slice_size_bytes: u64,
    pub unread_18: [u32; 8],
    pub mip_layout: [XgMipLayout; MAX_MIPS],
}

/// `XG_RESOURCE_LAYOUT`: the title reads plane 0 only.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct XgResourceLayout {
    pub unread_00: [u64; 3],
    pub plane: [XgPlaneLayout; 4],
    pub unread_1b38: [u32; 2],
}

/// `XG_PACKED_MIP_DESC`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct XgPackedMipDesc {
    pub standard_mips: u8,
    pub packed_mips: u8,
    pub _pad: u16,
    pub tiles_for_packed_mips: u32,
    pub start_tile_index: u32,
}

/// `XG_SUBRESOURCE_TILING`.
#[repr(C)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct XgSubresourceTiling {
    pub width_in_tiles: u32,
    pub height_in_tiles: u16,
    pub depth_in_tiles: u16,
    pub start_tile_index: u32,
}

const _: () = {
    assert!(size_of::<XgResourceDesc>() == 0x38);
    assert!(size_of::<XgMipLayout>() == 112);
    assert!(size_of::<XgPlaneLayout>() == 1736);
    assert!(size_of::<XgResourceLayout>() == 6976);
    assert!(std::mem::offset_of!(XgResourceLayout, plane) == 0x18);
    assert!(std::mem::offset_of!(XgPlaneLayout, slice_size_bytes) == 0x10);
    assert!(std::mem::offset_of!(XgPlaneLayout, mip_layout) == 0x38);
    assert!(std::mem::offset_of!(XgMipLayout, pitch_bytes) == 0x1C);
    assert!(size_of::<XgPackedMipDesc>() == 12);
    assert!(size_of::<XgSubresourceTiling>() == 12);
};

/// `XG_RESOURCE_DIMENSION`.
const DIM_1D: u32 = 2;
const DIM_2D: u32 = 3;
const DIM_3D: u32 = 4;

/// `XG12_RESOURCE_MISC_FLAG` bits the decision reads.
const RENDER_TARGET: u32 = 0x1;
const DEPTH_STENCIL: u32 = 0x2;
const ALLOW_DCC: u32 = 0x40_0000;
/// Flag bits measured not to change a single-plane layout or the suggestion
/// (`UAV`, deny-SRV, simultaneous access, deny depth/stencil compression,
/// force texture compatibility, the console bits the engine's builders set
/// `0x1000000`/`0x4000000`, deny HTILE) plus the three decision bits above.
const KNOWN_FLAGS: u32 =
    0x1 | 0x2 | 0x4 | 0x8 | 0x20 | 0x30_0000 | ALLOW_DCC | 0x80_0000 | 0x100_0000 | 0x400_0000 | 0x8000_0000;

/// Mip entries a plane layout holds (`XG_PLANE_LAYOUT::MipLayout`).
pub const MAX_MIPS: usize = 15;

/// The 64 KB tile of the tiled-resource API (`XG_TILED_RESOURCE_TILE_SIZE_IN_BYTES`).
pub const TILE_BYTES: u64 = 65536;

/// Why the computer or the suggestion cannot answer a description exactly.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum XgRefusal {
    Dimension,
    Alignment,
    Format,
    PlaneSplitFormat,
    Samples,
    LayoutWord,
    MiscFlags,
    MetadataPlane,
    DccVolume,
    XorConsole,
    Shape,
    MipCount,
    SuggestFlags,
    SuggestLayout,
}

impl XgRefusal {
    pub const fn refusal(self) -> Refusal {
        Refusal::new(match self {
            XgRefusal::Dimension => "xg-desc-dimension",
            XgRefusal::Alignment => "xg-desc-alignment",
            XgRefusal::Format => "xg-desc-format",
            XgRefusal::PlaneSplitFormat => "xg-desc-plane-split-format",
            XgRefusal::Samples => "xg-desc-samples",
            XgRefusal::LayoutWord => "xg-desc-layout-word",
            XgRefusal::MiscFlags => "xg-desc-misc-flags",
            XgRefusal::MetadataPlane => "xg-desc-metadata-plane",
            XgRefusal::DccVolume => "xg-desc-dcc-volume",
            XgRefusal::XorConsole => "xg-desc-xor-console",
            XgRefusal::Shape => "xg-desc-shape",
            XgRefusal::MipCount => "xg-desc-mip-count",
            XgRefusal::SuggestFlags => "xg-suggest-flags",
            XgRefusal::SuggestLayout => "xg-suggest-layout-word",
        })
    }
}

/// The facts of a description both entry points share: dimension, extent,
/// the format's element size and block edge, and the flags.
struct Facts {
    dimension: Dimension,
    width: u32,
    height: u32,
    block: u32,
    element_bytes: u32,
    flags: u32,
}

fn facts(d: &XgResourceDesc) -> Result<Facts, XgRefusal> {
    let dimension = match d.dimension {
        DIM_1D => Dimension::Tex1d,
        DIM_2D => Dimension::Tex2d,
        DIM_3D => Dimension::Tex3d,
        _ => return Err(XgRefusal::Dimension),
    };
    let f = format(d.format).ok_or(XgRefusal::Format)?;
    let width = u32::try_from(d.width).map_err(|_| XgRefusal::Shape)?;
    Ok(Facts {
        dimension,
        width,
        height: d.height,
        block: f.block,
        element_bytes: f.bytes,
        flags: d.misc_flags,
    })
}

/// `D32_S8X24` / `R32G8X24` family: the shared format table sizes the depth
/// plane (4 bytes), the library sizes the element (8 bytes).
fn plane_split(format: u32) -> bool {
    (19..=22).contains(&format)
}

/// `XGSuggestSwizzleMode(desc, flags, &layout)`: the `XG_TEXTURE_LAYOUT`
/// word (`0x100 | mode`). Measured for both consoles alike.
pub fn suggest(d: &XgResourceDesc, flags: u32) -> Result<u32, XgRefusal> {
    if flags > 1 {
        return Err(XgRefusal::SuggestFlags);
    }
    if d.layout != 0 {
        return Err(XgRefusal::SuggestLayout);
    }
    if d.misc_flags & !KNOWN_FLAGS != 0 {
        return Err(XgRefusal::SuggestFlags);
    }
    if d.sample_count == 0 || d.sample_quality != 0 {
        return Err(XgRefusal::Samples);
    }
    let f = facts(d)?;
    Ok(0x100 | suggested(&f, d)?.0)
}

fn suggested(f: &Facts, d: &XgResourceDesc) -> Result<Swizzle, XgRefusal> {
    let depth = f.flags & DEPTH_STENCIL != 0;
    let rt = f.flags & RENDER_TARGET != 0;
    // 1D render target with DCC: the library answers `SW_64KB_R_X`, not linear.
    if f.dimension == Dimension::Tex1d && rt && !depth && f.flags & ALLOW_DCC != 0 {
        return Ok(Swizzle::SW_64KB_R_X);
    }
    let s = Suggest {
        dimension: f.dimension,
        width: f.width,
        height: f.height,
        block: f.block,
        element_bytes: f.element_bytes,
        samples: d.sample_count,
        flags: f.flags & 0xF,
    };
    let uav_size_rule = f.dimension == Dimension::Tex2d && !depth && !rt && f.flags & 4 != 0;
    if uav_size_rule && plane_split(d.format) {
        return Err(XgRefusal::PlaneSplitFormat);
    }
    Ok(suggest_swizzle(&s))
}

/// What one `XGCreateTextureComputer` answers, computed once.
pub struct Computed {
    /// The description this answer was computed from (carried into every
    /// refusal the computer raises after create).
    pub desc: XgResourceDesc,
    pub layout: Layout,
    pub xg: XgResourceLayout,
}

impl Computed {
    pub fn new(d: &XgResourceDesc) -> Result<Computed, XgRefusal> {
        if d.alignment != 0 {
            return Err(XgRefusal::Alignment);
        }
        if d.sample_count != 1 || d.sample_quality != 0 {
            return Err(XgRefusal::Samples);
        }
        if d.misc_flags & !KNOWN_FLAGS != 0 {
            return Err(XgRefusal::MiscFlags);
        }
        let f = facts(d)?;
        if plane_split(d.format) || format(d.format).is_some_and(|f| f.stencil) {
            return Err(XgRefusal::PlaneSplitFormat);
        }
        let mips = u32::from(d.mip_levels);
        // The library's layout holds 15 mip entries; a deeper chain would
        // index past them in `fill`, so it is refused here (`mip_levels` is
        // in the stop's description fields).
        if mips as usize > MAX_MIPS {
            return Err(XgRefusal::MipCount);
        }
        if f.flags & (RENDER_TARGET | DEPTH_STENCIL) != 0 && mips == 1 {
            return Err(XgRefusal::MetadataPlane);
        }
        if f.flags & ALLOW_DCC != 0 && (f.flags & RENDER_TARGET != 0 || f.dimension == Dimension::Tex3d) {
            return Err(if f.dimension == Dimension::Tex3d {
                XgRefusal::DccVolume
            } else {
                XgRefusal::MetadataPlane
            });
        }
        let swizzle = match d.layout {
            0 => suggested(&f, d)?,
            l if l & !0x1f == 0x100 => Swizzle(l & 0x1f),
            _ => return Err(XgRefusal::LayoutWord),
        };
        if swizzle.block_log2().is_none() {
            return Err(XgRefusal::LayoutWord);
        }
        if swizzle.xor() {
            return Err(XgRefusal::XorConsole);
        }
        valid_for_library(&f, swizzle)?;
        let desc = Desc {
            dimension: f.dimension,
            width: f.width,
            height: f.height,
            depth: u32::from(d.depth_or_array_size),
            mips,
            element_bytes: f.element_bytes,
            block: f.block,
            samples: 1,
            swizzle,
        };
        let layout = Layout::new(&desc).map_err(|_| XgRefusal::Shape)?;
        let xg = fill(&layout);
        Ok(Computed { desc: *d, layout, xg })
    }
}

/// Shapes the library itself rejects (`E_INVALIDARG`) that the portable
/// layout would build: refused by name rather than answered.
fn valid_for_library(f: &Facts, s: Swizzle) -> Result<(), XgRefusal> {
    let one_d_ok = s == Swizzle::LINEAR;
    if f.dimension == Dimension::Tex1d && !one_d_ok {
        return Err(XgRefusal::Shape);
    }
    Ok(())
}

/// The record slot 2 hands back: the fields the title reads.
fn fill(l: &Layout) -> XgResourceLayout {
    let d = &l.desc;
    let bpe = u64::from(d.element_bytes);
    let mut plane = XgPlaneLayout { slice_size_bytes: l.slice_size, ..XgPlaneLayout::default() };
    let three_d = d.dimension == Dimension::Tex3d;
    for (i, m) in l.mips.iter().enumerate() {
        let tail = m.tail;
        // A thick (volume) tail: the library reports the whole tail
        // block's 2D footprint and offset 0, the place given only by the
        // tail offsets. Measured for 4 KB and 64 KB, every element
        // size and BC.
        let volume_tail = l.thick && tail.is_some();
        let slice_2d = if volume_tail {
            u64::from(l.block[0]) * u64::from(l.block[1]) * bpe
        } else {
            u64::from(m.pitch) * u64::from(m.rows) * bpe
        };
        let depth = if three_d { m.depth_pitch } else { 1 };
        let offset = if volume_tail {
            0
        } else {
            m.offset + tail.map_or(0, |t| u64::from(t.offset))
        };
        plane.mip_layout[i] = XgMipLayout {
            size_bytes: slice_2d * u64::from(depth),
            offset_bytes: offset,
            slice_2d_size_bytes: slice_2d,
            pitch_bytes: m.pitch * d.element_bytes,
            ..XgMipLayout::default()
        };
    }
    let mut xg = XgResourceLayout::default();
    xg.plane[0] = plane;
    xg
}
