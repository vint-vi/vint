//! The one console-sampler -> D3D12 sampler table.
//!
//! The engine names a sampler by the console's `D3D12XBOX_SAMPLER_DESC` (device slot `0x1E8`, `CreateSamplerX`). The device slot (`enginehook-d3d12` `descriptor/sampler.rs`) decodes its fields into these enums once,
//! and [`host_filter`] and the tables below are the only place a console value becomes a D3D12 value.
//!
//! Every console value is either mapped exactly or refused by name; nothing is
//! clamped or rounded to a nearby desktop value. The rows (D3D12 values from
//! `d3d12.h`: `D3D12_FILTER`, `D3D12_TEXTURE_ADDRESS_MODE`,
//! `D3D12_COMPARISON_FUNC`):
//!
//! | Console | D3D12 |
//! |---|---|
//! | XY point / bilinear | `MIN_*_POINT` / `*_LINEAR` bits |
//! | XY aniso point, ratio <= 1 | point (one tap) |
//! | XY aniso point, ratio > 1 | refused `sampler-aniso-point` (no aniso point taps) |
//! | XY aniso bilinear on mag and min | `ANISOTROPIC` (mip linear) / `MIN_MAG_ANISOTROPIC_MIP_POINT` (mip point or none; needs `OPTIONS19.AnisoFilterWithPointMipSupported`, else `sampler-aniso-mip-point-unsupported`) |
//! | aniso on one of mag/min only | refused `sampler-xy-filter` (desktop anisotropy covers both) |
//! | mip none | mip point with `MinLOD = MaxLOD = 0` (the base level of the view) |
//! | mip point / linear | `MIP_POINT` / `MIP_LINEAR` |
//! | Z none | the desktop third axis (mag/min) |
//! | Z point / linear | accepted when the desktop mag/min do the same on the third axis, else `sampler-z-filter` |
//! | reduction lerp / min / max | standard (or comparison) / `MINIMUM` / `MAXIMUM` |
//! | address wrap, reflect, clamp, border, reflect once | `WRAP`, `REFLECT`, `CLAMP`, `BORDER`, `REFLECT_ONCE` |
//! | comparison never .. always | the same function |
//! | LOD bias outside `[-16, 15.99]` | refused `sampler-lod-bias` |

/// An XY filter outside the four console values, or anisotropy on one of
/// mag/min only (desktop anisotropy covers both).
pub const XY_FILTER: &str = "sampler-xy-filter";
/// Anisotropic point taps (`ANISO_POINT` with a ratio above one).
pub const ANISO_POINT: &str = "sampler-aniso-point";
/// An anisotropic filter whose ratio is outside D3D12's `1..=16`.
pub const ANISOTROPY: &str = "sampler-anisotropy";
/// Anisotropic mag/min with a point (or no) mip filter on a device without
/// `D3D12_OPTIONS19.AnisoFilterWithPointMipSupported`.
pub const ANISO_MIP_POINT_UNSUPPORTED: &str = "sampler-aniso-mip-point-unsupported";
/// A mip filter outside none/point/linear.
pub const MIP_FILTER: &str = "sampler-mip-filter";
/// A Z filter that differs from what the desktop mag and min filters do
/// along the third axis, or outside none/point/linear.
pub const Z_FILTER: &str = "sampler-z-filter";
/// A reduction outside lerp/min/max, or a comparison with a min/max reduction.
pub const FILTER_MODE: &str = "sampler-filter-mode";
/// An address mode of the sampler desc outside `1..=5`.
pub const ADDRESS_MODE: &str = "sampler-address-mode";
/// A comparison function outside D3D12's `1..=8`.
pub const COMPARISON_FUNC: &str = "sampler-comparison-func";
/// A LOD bias outside D3D12's `[-16, 15.99]` (or NaN).
pub const LOD_BIAS: &str = "sampler-lod-bias";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Xy {
    Point,
    Linear,
    AnisoPoint,
    AnisoLinear,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mip {
    None,
    Point,
    Linear,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Z {
    None,
    Point,
    Linear,
}

/// The console reduction (`FilterMode`), `0..=2`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reduction {
    Lerp,
    Min,
    Max,
}

const XY: [Xy; 4] = [Xy::Point, Xy::Linear, Xy::AnisoPoint, Xy::AnisoLinear];
const MIP: [Mip; 3] = [Mip::None, Mip::Point, Mip::Linear];
const ZS: [Z; 3] = [Z::None, Z::Point, Z::Linear];
const REDUCTION: [Reduction; 3] = [Reduction::Lerp, Reduction::Min, Reduction::Max];

pub fn xy(value: u32) -> Result<Xy, &'static str> {
    XY.get(value as usize).copied().ok_or(XY_FILTER)
}

pub fn mip(value: u32) -> Result<Mip, &'static str> {
    MIP.get(value as usize).copied().ok_or(MIP_FILTER)
}

pub fn z(value: u32) -> Result<Z, &'static str> {
    ZS.get(value as usize).copied().ok_or(Z_FILTER)
}

pub fn reduction(value: u32) -> Result<Reduction, &'static str> {
    REDUCTION.get(value as usize).copied().ok_or(FILTER_MODE)
}

/// The D3D12 address mode of a `D3D12XBOX_TEXTURE_ADDRESS_MODE`: the same
/// number, `1..=5`; any other value has no row.
pub fn console_address(value: u32) -> Result<u32, &'static str> {
    if (1..=5).contains(&value) { Ok(value) } else { Err(ADDRESS_MODE) }
}

/// A D3D12 comparison function (`1..=8`, the console's numbering).
pub fn comparison(value: u32) -> Result<u32, &'static str> {
    if (1..=8).contains(&value) { Ok(value) } else { Err(COMPARISON_FUNC) }
}

/// `D3D12_MIP_LOD_BIAS_MIN` / `_MAX`.
pub const BIAS_MIN: f32 = -16.0;
pub const BIAS_MAX: f32 = 15.99;

/// A LOD bias D3D12 takes as is, or [`LOD_BIAS`].
pub fn host_bias(bias: f32) -> Result<f32, &'static str> {
    if (BIAS_MIN..=BIAS_MAX).contains(&bias) { Ok(bias) } else { Err(LOD_BIAS) }
}

/// The console filter fields of one sampler.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Filter {
    pub mag: Xy,
    pub min: Xy,
    pub mip: Mip,
    pub z: Z,
    pub reduction: Reduction,
    /// A comparison sampler (the console's LERP with a function other than NEVER).
    pub comparison: bool,
    pub max_anisotropy: u32,
}

/// The D3D12 filter of a [`Filter`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostFilter {
    /// The `D3D12_FILTER` word.
    pub word: u32,
    /// Mip none: the sampler reads the view's base level only, so the desc
    /// takes `MinLOD = MaxLOD = 0`.
    pub base_level_only: bool,
}

/// `D3D12_FILTER_MIN_MAG_ANISOTROPIC_MIP_POINT` (standard reduction).
pub const ANISOTROPIC_MIP_POINT: u32 = 0x54;
/// `D3D12_FILTER_ANISOTROPIC` (standard reduction).
pub const ANISOTROPIC: u32 = 0x55;
/// `D3D12_FILTER_REDUCTION_TYPE_SHIFT` and mask.
pub const REDUCTION_SHIFT: u32 = 7;
pub const REDUCTION_MASK: u32 = 3 << REDUCTION_SHIFT;

/// The one console filter -> `D3D12_FILTER` row.
pub fn host_filter(f: &Filter) -> Result<HostFilter, &'static str> {
    // Anisotropic point sampling with a ratio of at most one is one point tap.
    let one_tap = |x: Xy| match x {
        Xy::AnisoPoint if f.max_anisotropy <= 1 => Ok(Xy::Point),
        Xy::AnisoPoint => Err(ANISO_POINT),
        other => Ok(other),
    };
    let (mag, min) = (one_tap(f.mag)?, one_tap(f.min)?);
    let point = |x: Xy| x == Xy::Point;
    let same = match f.z {
        Z::None => true,
        Z::Point => point(mag) && point(min),
        Z::Linear => !point(mag) && !point(min),
    };
    if !same {
        return Err(Z_FILTER);
    }
    let reduction = match (f.reduction, f.comparison) {
        (Reduction::Lerp, false) => 0,
        (Reduction::Lerp, true) => 1,
        (Reduction::Min, false) => 2,
        (Reduction::Max, false) => 3,
        _ => return Err(FILTER_MODE),
    };
    let basic = match (mag, min) {
        (Xy::AnisoLinear, Xy::AnisoLinear) => {
            if !(1..=16).contains(&f.max_anisotropy) {
                return Err(ANISOTROPY);
            }
            if f.mip == Mip::Linear { ANISOTROPIC } else { ANISOTROPIC_MIP_POINT }
        }
        (Xy::AnisoLinear, _) | (_, Xy::AnisoLinear) => return Err(XY_FILTER),
        (mag, min) => (u32::from(min == Xy::Linear) << 4) | (u32::from(mag == Xy::Linear) << 2) | u32::from(f.mip == Mip::Linear),
    };
    Ok(HostFilter { word: basic | reduction << REDUCTION_SHIFT, base_level_only: f.mip == Mip::None })
}

/// `word` on a device that does (`aniso_point_mip`) or does not take
/// `MIN_MAG_ANISOTROPIC_MIP_POINT`: the same word, or the named refusal.
pub fn device_filter(word: u32, aniso_point_mip: bool) -> Result<u32, &'static str> {
    if word & !REDUCTION_MASK == ANISOTROPIC_MIP_POINT && !aniso_point_mip {
        return Err(ANISO_MIP_POINT_UNSUPPORTED);
    }
    Ok(word)
}

#[cfg(test)]
#[path = "sampler_tests.rs"]
mod tests;

// VINT, 2026-12-30. Texture sharpness chosen at startup.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TextureBias {
    #[default]
    Console,
    Off,
    Match,
    Full,
}

impl TextureBias {
    pub const ALL: [Self; 4] = [Self::Console, Self::Off, Self::Match, Self::Full];

    pub const fn key(self) -> &'static str {
        match self {
            Self::Console => "console",
            Self::Off => "off",
            Self::Match => "match",
            Self::Full => "full",
        }
    }
}
