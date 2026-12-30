use super::*;

/// The engine description's texture dimension. The adapter maps the engine's
/// kind/dimension word here once; nothing downstream re-reads it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Dimension {
    Tex1d,
    /// The only two-dimensional flat family; the default because it is the
    /// shape a zeroed description means.
    #[default]
    Tex2d,
    Tex3d,
}

/// Why a [`Layout`] was refused. [`Layout::new`] answers `Invalid` (a
/// description outside the console's own limits), an unaddressable walk
/// answers `Unsupported`, and a source/destination shorter than the walk
/// needs answers `TooSmall`. Every arm is named; nothing is clamped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Invalid,
    Unsupported,
    TooSmall,
}

/// The portable engine description: exactly the fields the console layout is
/// built from. The adapter fills it from the engine description (dimension,
/// extents, mips, samples, the console swizzle tag) and the host format table
/// (`element_bytes`, `block`); the core and the backend only read it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Desc {
    pub dimension: Dimension,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub mips: u32,
    pub element_bytes: u32,
    pub block: u32,
    pub samples: u32,
    pub swizzle: Swizzle,
}

impl Desc {
    /// The 2D (array) chain from mip `top` on: the extent shifted by `top`,
    /// `mips - top` mips (mips `-= mip`). `None` for a 1D/3D chain, `top` past the
    /// last mip or an extent the shift would truncate.
    pub fn chain(&self, top: u32) -> Option<Desc> {
        let whole = |extent: u32| top < 32 && extent.trailing_zeros() >= top;
        if self.dimension != Dimension::Tex2d || top >= self.mips || !whole(self.width) || !whole(self.height) {
            return None;
        }
        Some(Desc { width: self.width >> top, height: self.height >> top, mips: self.mips - top, ..*self })
    }
}

/// The texel format's own shape, as the engine number names it: bytes per
/// element (a block for a block-compressed family), the block edge, and
/// whether the family carries a stencil plane or colour channels.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Format {
    pub bytes: u32,
    pub block: u32,
    pub stencil: bool,
    /// Whether the console format carries colour channels (not a depth,
    /// stencil or typeless-depth family).
    pub colour: bool,
}

impl Format {
    /// True for an uncompressed colour format: not a block-compressed family
    /// (`block == 1`) and not depth/stencil.
    pub fn uncompressed_colour(self) -> bool {
        self.block == 1 && self.colour
    }
}

/// The texel format's byte size and block edge a [`Desc`] carries. This table
/// is keyed by the engine's format number and is the one place the contract
/// learns a format's shape; an unknown number is `None`, never a default, and
/// the caller names its refusal.
///
/// The console **UI ramp** word `1` has no row. It is not a texel format here:
/// the title's view record carries `1` as the console-only UI ramp
/// (`enginehook::view_write` names it `view-format-unported`), and no host twin
/// for that word is proven. The engine's builder table sizes the *word*
/// (128 bits), which is not a format identity: mapping `1` as
/// `R32G32B32A32_TYPELESS` produced a 16-byte create and a 16-byte RT/DSV row
/// for an image that does not exist. So `1` is `None` in both this table and
/// [`host_format`], and every seam names the refusal it already owns:
/// `view-format-unported` at the view write, `unknown-format` at the create
/// plan and `format-unknown` at the pipeline RT/DSV row.
pub fn format(dxgi: u32) -> Option<Format> {
    let (bytes, block, stencil) = match dxgi {
        // `2..=4` are DXGI's own 128-bit `R32G32B32A32` family and each has a
        // row in the engine's format table (FLOAT/UINT/
        // SINT, 128 bits); `3` is also a measured page-in format. `1` is the
        // console UI ramp above, not this family's typeless member.
        2..=4 => (16, 1, false),
        9..=18 => (8, 1, false),
        19..=22 | 44..=47 => (4, 1, true),
        23..=43 | 67 | 87..=93 | 116 | 117 | 189 | 191 => (4, 1, false),
        48..=59 | 85 | 86 | 115 => (2, 1, false),
        118..=120 => (2, 1, true),
        60..=65 | 190 => (1, 1, false),
        70..=72 | 79..=81 => (8, 4, false),
        73..=78 | 82..=84 | 94..=99 => (16, 4, false),
        _ => return None,
    };
    // Depth and typeless depth families carry no colour channels. The
    // depth-only members without the stencil bit are the R32/R16 depth
    // families (39/40 and 53/55); the combined depth+stencil ranges are
    // already marked by `stencil`.
    let colour = !stencil && !matches!(dxgi, 39 | 40 | 53 | 55);
    Some(Format {
        bytes,
        block,
        stencil,
        colour,
    })
}

/// The one console-format -> host-format row of the portable table: the
/// console's D16+S8 depth/stencil numbers (118 depth-stencil, 119 depth
/// plane, 120 stencil plane) name the host D32S8 family (118 -> 20
/// D32_FLOAT_S8X24_UINT, 119 -> 21 R32_FLOAT_X8X24_TYPELESS, 120 -> 22
/// X32_TYPELESS_G8X24_UINT). D3D12 has no D16S8; D32S8 is the host shape
/// whose depth plane takes a copy from an R32_FLOAT UAV companion and whose
/// stencil plane takes one from an R8_UINT companion (device-verified); D24S8 has no colour
/// format for its depth plane. On RDNA both store a 32-bit depth plane and an
/// 8-bit stencil plane, so the row costs no memory there. Every other known console format is already a
/// host number; the console UI ramp (`1`) has no row in [`format`], so it has
/// none here either and the create and RT seams refuse it by name. The adapter
/// maps a description through this row, and the completion/backend proof reads
/// the same row back, so a host format cannot come from a second table.
/// Every other row is the DXGI value itself only where the generated family
/// table ([`super::family`]) has it.
pub fn host_format(dxgi: u32) -> Option<u32> {
    format(dxgi)?;
    match dxgi {
        118 => Some(20),
        119 => Some(21),
        120 => Some(22),
        // A console number that is no DXGI family member (116, 117, 189..191:
        // console-private formats the engine's table sizes) has no exact host
        // format: `None`, and each seam names its refusal.
        other => super::family(other).map(|_| other),
    }
}

/// The host format of a **typed buffer view** (SRV) of console format `dxgi`:
/// every [`host_format`] row, plus the 96-bit `R32G32B32` FLOAT/UINT/SINT
/// (6, 7, 8). D3D12 requires typed buffer loads of these three on every
/// feature level (`D3D12_FORMAT_SUPPORT1_BUFFER | SHADER_LOAD`), but not their
/// render-target, UAV or (for UINT/SINT) sampling use, so they have no row in
/// [`format`]: a texture, RT/DSV or typed UAV of them keeps its own refusal.
/// `5` (`R32G32B32_TYPELESS`) is no view format and stays `None`.
pub fn buffer_view_format(dxgi: u32) -> Option<u32> {
    match dxgi {
        6..=8 => Some(dxgi),
        other => host_format(other),
    }
}

/// Whether host `DXGI_FORMAT` `dxgi` is a typeless (or partly typeless)
/// member of its family: a resource of it takes no clear value of its own
/// format, and the target census (`texture/target-census`) names it. The
/// rows are the generated family table's ([`super::family`]): each family's
/// `*_TYPELESS` parent and the `X*_TYPELESS_*` plane views.
pub fn is_typeless(dxgi: u32) -> bool {
    super::family(dxgi).is_some_and(|f| f.typeless)
}
