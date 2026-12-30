//! The DXGI format families, generated once (at compile time) from the
//! family rules of `dxgiformat.h`, and the one cast rule built on them.
//!
//! A family is the set of formats that share one `*_TYPELESS` parent (the
//! enumeration groups each family as a run of values, except the
//! `B8G8R8A8`/`B8G8R8X8` families whose typeless and sRGB members were added
//! later at 90..93). Each row carries the family's unit size (bytes per
//! element, or per 4x4 block for the block-compressed families) and whether
//! the family is block-compressed or a depth-stencil (planar) family, and per
//! member whether it is the typeless parent or a depth member.
//!
//! Every seam that asks a family question reads this table: the texture
//! create's declared view cast ([`cast`]), the typeless test of the clear
//! value ([`super::is_typeless`]) and the host-format rule
//! ([`super::host_format`]: a console format whose number is no DXGI member
//! has no exact host format). Video, packed 4:2:2, `R1_UNORM` and
//! console-private numbers have no row.

/// One DXGI format's family facts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Family {
    /// The family's typeless parent (its own number for a typeless member).
    pub parent: u8,
    /// Bytes per element, or per block for a block-compressed family.
    pub unit: u8,
    /// A block-compressed (BCn) family.
    pub block: bool,
    /// A depth-stencil family (D32S8, D24S8): planar in D3D12.
    pub planar: bool,
    /// This member is the family's `*_TYPELESS` value (or a typeless plane
    /// view of a depth-stencil family).
    pub typeless: bool,
    /// This member is a depth (or depth-stencil) format: `D32_FLOAT`,
    /// `D16_UNORM`, `D32_FLOAT_S8X24_UINT`, `D24_UNORM_S8_UINT`.
    pub depth: bool,
}

const BLOCK: u8 = 1;
const PLANAR: u8 = 2;

/// The family rules: (members, unit bytes, kind), the typeless parent first.
const RULES: &[(&[u8], u8, u8)] = &[
    (&[1, 2, 3, 4], 16, 0),
    (&[5, 6, 7, 8], 12, 0),
    (&[9, 10, 11, 12, 13, 14], 8, 0),
    (&[15, 16, 17, 18], 8, 0),
    (&[19, 20, 21, 22], 8, PLANAR),
    (&[23, 24, 25], 4, 0),
    (&[26], 4, 0),
    (&[27, 28, 29, 30, 31, 32], 4, 0),
    (&[33, 34, 35, 36, 37, 38], 4, 0),
    (&[39, 40, 41, 42, 43], 4, 0),
    (&[44, 45, 46, 47], 4, PLANAR),
    (&[48, 49, 50, 51, 52], 2, 0),
    (&[53, 54, 55, 56, 57, 58, 59], 2, 0),
    (&[60, 61, 62, 63, 64], 1, 0),
    (&[65], 1, 0),
    (&[67], 4, 0),
    (&[70, 71, 72], 8, BLOCK),
    (&[73, 74, 75], 16, BLOCK),
    (&[76, 77, 78], 16, BLOCK),
    (&[79, 80, 81], 8, BLOCK),
    (&[82, 83, 84], 16, BLOCK),
    (&[85], 2, 0),
    (&[86], 2, 0),
    (&[90, 87, 91], 4, 0),
    (&[92, 88, 93], 4, 0),
    (&[89], 4, 0),
    (&[94, 95, 96], 16, BLOCK),
    (&[97, 98, 99], 16, BLOCK),
    (&[115], 2, 0),
];

/// Typeless members beyond each family's parent: the typeless plane views
/// of the depth-stencil families (`R32_FLOAT_X8X24_TYPELESS`,
/// `X32_TYPELESS_G8X24_UINT`, `R24_UNORM_X8_TYPELESS`, `X24_TYPELESS_G8_UINT`).
const PLANE_TYPELESS: [u8; 4] = [21, 22, 46, 47];
/// The depth members.
const DEPTH: [u8; 4] = [20, 40, 45, 55];

/// Rows `0..=LAST`.
const LAST: usize = 115;

const fn contains(list: &[u8], v: u8) -> bool {
    let mut i = 0;
    while i < list.len() {
        if list[i] == v {
            return true;
        }
        i += 1;
    }
    false
}

const fn build() -> [Option<Family>; LAST + 1] {
    let mut table = [None; LAST + 1];
    let mut r = 0;
    while r < RULES.len() {
        let (members, unit, kind) = RULES[r];
        let parent = members[0];
        let mut m = 0;
        while m < members.len() {
            let v = members[m];
            assert!(table[v as usize].is_none(), "a DXGI value in two families");
            // The 96-bit family's parent `R32G32B32_TYPELESS` and the 128-bit
            // one's are typeless like every family's first member; a single
            // member family has no typeless parent.
            let typeless = (members.len() > 1 && m == 0) || contains(&PLANE_TYPELESS, v);
            table[v as usize] = Some(Family {
                parent,
                unit,
                block: kind & BLOCK != 0,
                planar: kind & PLANAR != 0,
                typeless,
                depth: contains(&DEPTH, v),
            });
            m += 1;
        }
        r += 1;
    }
    table
}

/// The generated family table, indexed by DXGI value.
static FAMILIES: [Option<Family>; LAST + 1] = build();

/// The family facts of DXGI format `dxgi`; `None` for a value with no row.
pub fn family(dxgi: u32) -> Option<Family> {
    FAMILIES.get(dxgi as usize).copied().flatten()
}

/// How a typed view format may read a resource of another format, or why it
/// may not.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cast {
    /// The same format: no cast.
    Same,
    /// Another member of the resource format's family.
    Family,
    /// Another uncompressed colour format of the same element size
    /// (D3D12 relaxed format casting: `OPTIONS12.RelaxedFormatCasting`, the
    /// resource created with the view format in its castable list).
    Relaxed,
}

/// Why a cast is refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoCast {
    /// A format with no family row (video, packed, console-private).
    Unknown,
    /// A pair the D3D12 cast rules do not admit: another element size, a
    /// block-compressed or planar (depth-stencil) format on either side, or a
    /// depth member outside its own family.
    Incompatible,
}

/// The one cast rule. D3D12 (format-list casting with relaxed format
/// casting): a castable format may be any member of the resource format's
/// family, or an uncompressed format of the same unit size; planar formats
/// may not be listed, and a non-compressed resource lists only non-compressed
/// formats. A compressed resource may list an uncompressed format of its
/// block size only for single-mip, single-slice views, a view shape the
/// create does not know: refused. Depth members are cast only within their
/// own family's colour members: a depth view of a colour format is no D3D12
/// shape.
pub fn cast(resource: u32, view: u32) -> Result<Cast, NoCast> {
    if resource == view {
        return Ok(Cast::Same);
    }
    let (Some(r), Some(v)) = (family(resource), family(view)) else {
        return Err(NoCast::Unknown);
    };
    if r.planar || v.planar {
        return Err(NoCast::Incompatible);
    }
    if r.parent == v.parent {
        return Ok(Cast::Family);
    }
    if r.block || v.block || r.depth || v.depth || r.unit != v.unit {
        return Err(NoCast::Incompatible);
    }
    Ok(Cast::Relaxed)
}
