use super::*;

/// A console swizzle tag. The number is the console's own mode value (the low
/// byte of a descriptor's layout word); the constants are the modes this walk
/// names.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct Swizzle(pub u32);

/// No decoded description: the shape carries no console mode at all. A
/// [`Layout`] can never be built from it ([`Swizzle::block_log2`] answers
/// `None`), so it is not a tiled family; it is the absence of a tag, which is
/// exactly why no plan that carries it can prove a raw linear image. It is
/// never a console mode value.
pub const UNTAGGED: u32 = u32::MAX;

impl Swizzle {
    /// The console's linear mode: the image is the card's own rows.
    pub const LINEAR: Swizzle = Swizzle(0);
    pub const SW_256B_S: Swizzle = Swizzle(1);
    pub const SW_256B_D: Swizzle = Swizzle(2);
    pub const SW_4KB_S: Swizzle = Swizzle(5);
    pub const SW_4KB_D: Swizzle = Swizzle(6);
    pub const SW_64KB_S: Swizzle = Swizzle(9);
    pub const SW_64KB_D: Swizzle = Swizzle(10);
    pub const SW_64KB_S_T: Swizzle = Swizzle(17);
    pub const SW_64KB_D_T: Swizzle = Swizzle(18);
    pub const SW_4KB_S_X: Swizzle = Swizzle(21);
    pub const SW_4KB_D_X: Swizzle = Swizzle(22);
    pub const SW_4KB_R_X: Swizzle = Swizzle(23);
    pub const SW_64KB_Z_X: Swizzle = Swizzle(24);
    pub const SW_64KB_S_X: Swizzle = Swizzle(25);
    pub const SW_64KB_D_X: Swizzle = Swizzle(26);
    pub const SW_64KB_R_X: Swizzle = Swizzle(27);

    pub fn block_log2(self) -> Option<u32> {
        Some(match self.0 {
            0 => 0,
            1 | 2 => 8,
            5 | 6 | 21..=23 => 12,
            9 | 10 | 17 | 18 | 24..=27 => 16,
            _ => return None,
        })
    }

    pub(super) fn standard(self) -> bool {
        matches!(self.0, 1 | 5 | 9 | 17 | 21 | 25)
    }

    pub(super) fn display(self) -> bool {
        matches!(self.0, 2 | 6 | 10 | 18 | 22 | 26)
    }

    pub(super) fn z_order(self) -> bool {
        self.0 == 24
    }

    pub fn xor(self) -> bool {
        self.0 >= 16
    }

    pub fn name(self) -> &'static str {
        match self.0 {
            0 => "LINEAR",
            1 => "256B_S",
            2 => "256B_D",
            5 => "4KB_S",
            6 => "4KB_D",
            9 => "64KB_S",
            10 => "64KB_D",
            17 => "64KB_S_T",
            18 => "64KB_D_T",
            21 => "4KB_S_X",
            22 => "4KB_D_X",
            23 => "4KB_R_X",
            24 => "64KB_Z_X",
            25 => "64KB_S_X",
            26 => "64KB_D_X",
            27 => "64KB_R_X",
            _ => "?",
        }
    }
}

/// `D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET`, as the engine description's
/// flag word carries it.
pub const ALLOW_RENDER_TARGET: u32 = 1;

/// `D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL`, as the engine description's flag
/// word carries it.
pub const ALLOW_DEPTH_STENCIL: u32 = 2;

/// `D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS`, as the engine description's
/// flag word carries it.
pub const ALLOW_UNORDERED_ACCESS: u32 = 4;

/// The largest mip-0 image (elements x element bytes) a 2D UAV-only
/// description keeps in `SW_4KB_S_X`; one byte more selects `SW_64KB_R_X`.
pub const UAV_4KB_LIMIT: u64 = 65536;

/// The facts the console's swizzle choice reads from a resource description:
/// dimension, mip-0 extent in texels, the format's block edge and element
/// bytes, the sample count and the D3D12 resource flags (`ALLOW_*`). Console
/// flag bits above `0xF` do not change the choice and are not carried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Suggest {
    pub dimension: Dimension,
    pub width: u32,
    pub height: u32,
    pub block: u32,
    pub element_bytes: u32,
    pub samples: u32,
    pub flags: u32,
}

/// The swizzle mode the console picks for a description when the engine
/// leaves the choice to it: `XGSuggestSwizzleMode(desc, 0, ..)` (builder
/// selector `0xFF`) and the driver's choice for layout word `0`
/// (`D3D12_TEXTURE_LAYOUT_UNKNOWN`). The same on Series X and Series S,
/// for every format, size, mip count, array size and console flag:
///
/// - depth/stencil -> `SW_64KB_Z_X` (any dimension, checked first);
/// - 1D -> linear;
/// - render target -> `SW_64KB_R_X`;
/// - 2D unordered-access only, one sample -> `SW_4KB_S_X` while the mip-0
///   image is at most [`UAV_4KB_LIMIT`] bytes, else `SW_64KB_R_X`; with
///   more than one sample -> `SW_64KB_R_X`;
/// - everything else (sampled 2D, cube, 3D, 3D UAV) -> `SW_4KB_S`.
pub fn suggest_swizzle(s: &Suggest) -> Swizzle {
    let rt = s.flags & ALLOW_RENDER_TARGET != 0;
    let uav = s.flags & ALLOW_UNORDERED_ACCESS != 0;
    if s.flags & ALLOW_DEPTH_STENCIL != 0 {
        return Swizzle::SW_64KB_Z_X;
    }
    if s.dimension == Dimension::Tex1d {
        return Swizzle::LINEAR;
    }
    if rt {
        return Swizzle::SW_64KB_R_X;
    }
    if uav && s.dimension == Dimension::Tex2d {
        let block = s.block.max(1);
        let bytes = u64::from(s.width.div_ceil(block))
            * u64::from(s.height.div_ceil(block))
            * u64::from(s.element_bytes);
        return if s.samples == 1 && bytes <= UAV_4KB_LIMIT {
            Swizzle::SW_4KB_S_X
        } else {
            Swizzle::SW_64KB_R_X
        };
    }
    Swizzle::SW_4KB_S
}

/// The console swizzle mode a D3D12 layout word names. `0` is the driver's
/// choice ([`suggest_swizzle`]), `0x100 | n` names mode `n` (`n` up to
/// `0x1F`, the `XG_TEXTURE_LAYOUT_SWIZZLE_MODE_*` range). Every other word,
/// including `1` (row major, never written by the engine's builders) and the
/// 64 KB undefined/standard words `2`/`3`, is `None`: the engine's builders
/// never produce them, so the caller refuses them by name.
pub fn layout_swizzle(layout: u32, desc: &Suggest) -> Option<Swizzle> {
    match layout {
        0 => Some(suggest_swizzle(desc)),
        l if l & !0x1f == 0x100 => Some(Swizzle(l & 0x1f)),
        _ => None,
    }
}

/// The inputs of the engine's descriptor builders that decide the layout word:
/// compact `+0x40` selector, the builder's gate argument, compact `+0x3E`
/// kind, record `+0x0E` bind and compact `+0x44` flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Builder {
    pub selector: u8,
    pub gate: bool,
    pub kind: u8,
    pub bind: u16,
    pub compact_flags: u8,
}

/// The layout word the engine's builder writes at descriptor `+0x2C`:
///
/// - selector 0 -> `0x100` (linear);
/// - bind `& 0xE0 == 0x80` (UAV only), selector `0xFF`, kind 1 -> `0x102`;
/// - gate set and compact `+0x44` bit 3 clear: bit 4 (placed at window) ->
///   `0x10A`; otherwise, when nothing above applied, selector `0xFF` ->
///   `XGSuggestSwizzleMode` (returned here as `0`, the same rule as the
///   driver's choice) and selector `n` -> `0x100 | n`;
/// - gate clear: nothing more, so an explicit selector leaves `0` (driver
///   choice). Arms D and F call with the gate clear, arm C with it set.
pub fn builder_layout(b: &Builder) -> u32 {
    let mut word = 0;
    if b.selector == 0 {
        word = 0x100;
    }
    if b.bind & 0xE0 == 0x80 && b.selector == 0xFF && b.kind == 1 {
        word = 0x102;
    }
    if b.gate && b.compact_flags & 8 == 0 {
        if b.compact_flags & 0x10 != 0 {
            word = 0x10A;
        } else if word == 0 && b.selector != 0xFF {
            word = 0x100 | u32::from(b.selector);
        }
    }
    word
}

impl Swizzle {
    /// Whether this is the display (depth/stencil) micro-tile order: the
    /// `*_D*` modes and the 64 KB Z-family mode a depth description selects.
    /// A stencil format is only carried by these.
    pub fn is_display(self) -> bool {
        matches!(self.0, 2 | 6 | 10 | 18 | 22 | 24 | 26)
    }
}
