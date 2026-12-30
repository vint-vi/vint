// VINT, 2026-12-30. Apply VINT filtering to dynamic title samplers only.
//! Device slot `0x1E8` (`CreateSamplerX`): the title's one sampler create,
//! decoded once into a desktop `D3D12_SAMPLER_DESC` and written at the
//! engine's destination.
//!
//! The CPU start and increment of the non-visible 128-sampler heap object (type 1, flags 0).
//! The engine then copies `dst` into the visible sampler heap at the same index through slot
//! `0xC0`, which [`super::write::copy_simple`] answers.
//!
//! The desc is the console's `D3D12XBOX_SAMPLER_DESC` (0x6C bytes): slot `0x1E8` is
//! `ID3D12Device` method 61, `CreateSamplerX`.
//!
//! The filter, address, comparison and bias rows are the one console-sampler table
//! (`enginehook_contract::sampler`), shared with the immediate samplers of translated
//! programs. Each value the desktop desc cannot say is a named refusal; nothing is rounded to
//! a nearby PC value. Samplers are created at bring-up and when the global LOD bias changes
//! (all 128 again), never per draw.

use enginehook_telemetry::{count, counters};
use enginehook_contract::sampler as table;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMPARISON_FUNC, D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_FEATURE_D3D12_OPTIONS19,
    D3D12_FEATURE_DATA_D3D12_OPTIONS19, D3D12_FILTER, D3D12_SAMPLER_DESC, D3D12_TEXTURE_ADDRESS_MODE,
    ID3D12Device,
};

use super::targets::{self, TargetKind, TargetRange};

counters! {
    pub SAMPLER_APPLIED = "descriptor/sampler-applied";
    pub SAMPLER_REFUSED = "descriptor/sampler-refused";
}

/// A null desc: the one site passes its stack desc.
pub const SAMPLER_DESC_NULL: &str = "sampler-desc-null";
/// A field the builder always leaves zero is set; each is named by its offset.
pub const SAMPLER_UNUSED_00: &str = "sampler-unused-00";
/// A NaN `MipLODBiasSecondary` (the s1.4 conversion has no NaN row we can
/// prove; no title writer stores one, see [`secondary_bias`]).
pub const SAMPLER_LOD_BIAS_SECONDARY: &str = "sampler-lod-bias-secondary";
/// A NaN `MinLOD` or `MaxLOD`.
pub const SAMPLER_LOD: &str = "sampler-lod";
/// As [`SAMPLER_UNUSED_00`].
pub const SAMPLER_UNUSED_38: &str = "sampler-unused-38";
/// As [`SAMPLER_UNUSED_00`].
pub const SAMPLER_UNUSED_3C: &str = "sampler-unused-3c";
/// As [`SAMPLER_UNUSED_00`].
pub const SAMPLER_UNUSED_54: &str = "sampler-unused-54";
/// As [`SAMPLER_UNUSED_00`].
pub const SAMPLER_UNUSED_5C: &str = "sampler-unused-5c";
/// A destination that is not a sampler descriptor of a heap slot `0x70` made.
pub const SAMPLER_DESTINATION: &str = "sampler-destination";

/// `D3D12XBOX_SAMPLER_DESC`, as the engine fills it (stack `rsp+0x20`, all
/// 0x6C bytes zeroed first).
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ConsoleSamplerDesc {
    /// `+0x00`: 0.
    pub unused_00: u32,
    /// `+0x04` `D3D12XBOX_TEXTURE_XY_FILTER` (0 point, 1 bilinear,
    /// 2 aniso point, 3 aniso bilinear).
    pub filter_mag: u32,
    /// `+0x08`, as `filter_mag`.
    pub filter_min: u32,
    /// `+0x0C` `D3D12XBOX_TEXTURE_MIP_FILTER` (0 none, 1 point, 2 linear).
    pub filter_mip: u32,
    /// `+0x10` `D3D12XBOX_TEXTURE_Z_FILTER` (0 none, 1 point, 2 linear).
    pub filter_z: u32,
    /// `+0x14` `D3D12XBOX_TEXTURE_FILTER_MODE` (0 lerp, 1 min, 2 max).
    pub filter_mode: u32,
    /// `+0x18` state byte `+1`.
    pub address_u: u32,
    /// `+0x1C` state byte `+2`.
    pub address_v: u32,
    /// `+0x20` state byte `+3`.
    pub address_w: u32,
    /// `+0x24` state float `+0x1C`.
    pub min_lod: f32,
    /// `+0x28` state float `+0x20`.
    pub max_lod: f32,
    /// `+0x2C`: 0 (not written).
    pub mip_lod_bias: f32,
    /// `+0x30` state float `+4` (the bias).
    pub mip_lod_bias_secondary: f32,
    /// `+0x34` state byte `+8 & 0x1F`.
    pub max_anisotropy: u32,
    /// `+0x38`: 0.
    pub unused_38: f32,
    /// `+0x3C`: 0.
    pub unused_3c: u32,
    /// `+0x40` state byte `+9` when the filter has `0x80`, else 1 (NEVER).
    pub comparison_func: u32,
    /// `+0x44` state float4 `+0xC`.
    pub border_color: [f32; 4],
    /// `+0x54..+0x5C`: 0.
    pub unused_54: [u32; 2],
    /// `+0x5C..+0x6C`: 0.
    pub unused_5c: [u32; 4],
}

const _: () = assert!(std::mem::size_of::<ConsoleSamplerDesc>() == 0x6C);
const _: () = assert!(std::mem::offset_of!(ConsoleSamplerDesc, address_u) == 0x18);
const _: () = assert!(std::mem::offset_of!(ConsoleSamplerDesc, mip_lod_bias_secondary) == 0x30);
const _: () = assert!(std::mem::offset_of!(ConsoleSamplerDesc, comparison_func) == 0x40);
const _: () = assert!(std::mem::offset_of!(ConsoleSamplerDesc, border_color) == 0x44);
const _: () = assert!(std::mem::offset_of!(ConsoleSamplerDesc, unused_5c) == 0x5C);

/// `D3D12_COMPARISON_FUNC_NEVER`.
const NEVER: u32 = 1;
/// The hardware's secondary bias field (`SQ_IMG_SAMP_WORD2.LOD_BIAS_SEC`,
/// s1.4: `D3D11X_SIGNED_1_4`): four fraction bits, magnitude at most 31.
const SECONDARY_FRACTION: f32 = 16.0;
const SECONDARY_LIMIT: f32 = 32.0;

/// The bias the console samples with for a `MipLODBiasSecondary` float: the
/// console's own float -> s1.4 conversion (`D3DFloatToSigned_1_4`): the
/// magnitude in sixteenths, truncated toward zero and saturated at 31, then
/// the sign. The title reaches the saturation: its global bias is
/// `log2(render / display) - 1` under the upscaler, below `-2` for any scale
/// under one half. NaN is [`SAMPLER_LOD_BIAS_SECONDARY`]: no title writer
/// stores one.
pub fn secondary_bias(value: f32) -> Result<f32, &'static str> {
    if value.is_nan() {
        return Err(SAMPLER_LOD_BIAS_SECONDARY);
    }
    if value == 0.0 {
        return Ok(0.0);
    }
    let scaled = value.abs() * SECONDARY_FRACTION;
    let fixed = if scaled < SECONDARY_LIMIT { scaled.trunc() } else { SECONDARY_LIMIT - 1.0 };
    Ok(fixed.copysign(value) / SECONDARY_FRACTION)
}

/// The console filter fields of the console desc, decoded once into the shared
/// table's enums (`enginehook_contract::sampler`).
fn filter(desc: &ConsoleSamplerDesc) -> Result<table::HostFilter, &'static str> {
    let reduction = table::reduction(desc.filter_mode)?;
    table::host_filter(&table::Filter {
        mag: table::xy(desc.filter_mag)?,
        min: table::xy(desc.filter_min)?,
        mip: table::mip(desc.filter_mip)?,
        z: table::z(desc.filter_z)?,
        reduction,
        // LERP is the standard or the comparison filter: the builder writes
        // a function other than NEVER only for a comparison (0x80) filter.
        comparison: reduction == table::Reduction::Lerp && desc.comparison_func != NEVER,
        max_anisotropy: desc.max_anisotropy,
    })
}

/// The desktop sampler of the shared table's answer. `base_level_only`
/// (mip none) reads the view's base level: `MinLOD = MaxLOD = 0`.
pub fn native(filter: table::HostFilter, address: [u32; 3], bias: f32, max_anisotropy: u32, comparison: u32, border: [f32; 4], lod: (f32, f32)) -> D3D12_SAMPLER_DESC {
    let (min_lod, max_lod) = if filter.base_level_only { (0.0, 0.0) } else { lod };
    let [u, v, w] = address.map(|a| D3D12_TEXTURE_ADDRESS_MODE(a as i32));
    D3D12_SAMPLER_DESC {
        Filter: D3D12_FILTER(filter.word as i32),
        AddressU: u,
        AddressV: v,
        AddressW: w,
        MipLODBias: bias,
        MaxAnisotropy: max_anisotropy,
        ComparisonFunc: D3D12_COMPARISON_FUNC(comparison as i32),
        BorderColor: border,
        MinLOD: min_lod,
        MaxLOD: max_lod,
    }
}

/// Whether `device` takes `MIN_MAG_ANISOTROPIC_MIP_POINT`
/// (`D3D12_OPTIONS19.AnisoFilterWithPointMipSupported`). Asked at a sampler
/// create, never per draw.
pub fn aniso_point_mip(device: &ID3D12Device) -> bool {
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS19::default();
    // SAFETY: a live device and a correctly sized feature struct.
    unsafe {
        device.CheckFeatureSupport(D3D12_FEATURE_D3D12_OPTIONS19, (&raw mut options).cast(), size_of_val(&options) as u32)
    }
    .is_ok()
        && options.AnisoFilterWithPointMipSupported.as_bool()
}

static POLICY: std::sync::OnceLock<(u8, table::TextureBias)> = std::sync::OnceLock::new();

/// Boot preference, before the first title descriptor. Immediate shader
/// samplers are part of their pipeline's identity and remain untouched.
pub fn set_policy(floor: u8, bias: table::TextureBias) -> Result<(), &'static str> {
    POLICY.set((floor, bias)).map_err(|_| "sampler-policy-installed-twice")
}

/// The desktop sampler desc of the console desc on a device that does
/// (`aniso_point_mip`) or does not take the anisotropic point-mip filter.
/// Device-free.
pub fn sampler_desc(desc: &ConsoleSamplerDesc, aniso_point_mip: bool) -> Result<D3D12_SAMPLER_DESC, &'static str> {
    let (floor, bias) = POLICY.get().copied().unwrap_or_default();
    configured(desc, aniso_point_mip, floor, bias)
}

pub(super) fn configured(desc: &ConsoleSamplerDesc, aniso_point_mip: bool, floor: u8, policy: table::TextureBias) -> Result<D3D12_SAMPLER_DESC, &'static str> {
    use table::TextureBias;
    if desc.unused_00 != 0 {
        return Err(SAMPLER_UNUSED_00);
    }
    if desc.unused_38 != 0.0 {
        return Err(SAMPLER_UNUSED_38);
    }
    if desc.unused_3c != 0 {
        return Err(SAMPLER_UNUSED_3C);
    }
    if desc.unused_54 != [0; 2] {
        return Err(SAMPLER_UNUSED_54);
    }
    if desc.unused_5c != [0; 4] {
        return Err(SAMPLER_UNUSED_5C);
    }
    let mut filter = filter(desc)?;
    filter.word = table::device_filter(filter.word, aniso_point_mip)?;
    let comparison = table::comparison(desc.comparison_func)?;
    let value = desc.mip_lod_bias_secondary;
    // Console keeps the upstream s1.4 quantization. Match and Full use
    // VINT's floating-point bias before the title's secondary field clamps.
    let console = secondary_bias(value)?;
    let bias = if policy == TextureBias::Console {
        table::host_bias(desc.mip_lod_bias + console)?
    } else {
        let secondary = match policy {
            _ if !value.is_finite() => 0.0,
            TextureBias::Off => 0.0,
            TextureBias::Match if value < 0.0 => (value + 1.0).min(0.0),
            _ => value,
        };
        let primary = table::host_bias(desc.mip_lod_bias)?;
        (primary + secondary.clamp(-2.0, 31.0 / 16.0)).clamp(table::BIAS_MIN, table::BIAS_MAX)
    };
    let level = if matches!(filter.word, table::ANISOTROPIC | table::ANISOTROPIC_MIP_POINT) && desc.max_anisotropy > 1 {
        desc.max_anisotropy.max(u32::from(floor)).min(16)
    } else {
        desc.max_anisotropy
    };
    if desc.min_lod.is_nan() || desc.max_lod.is_nan() {
        return Err(SAMPLER_LOD);
    }
    let address = [
        table::console_address(desc.address_u)?,
        table::console_address(desc.address_v)?,
        table::console_address(desc.address_w)?,
    ];
    Ok(native(filter, address, bias, level, comparison, desc.border_color, (desc.min_lod, desc.max_lod)))
}

/// Device-free.
pub fn destination(samplers: Option<TargetRange>, dst: usize) -> Result<D3D12_CPU_DESCRIPTOR_HANDLE, &'static str> {
    samplers.and_then(|range| range.native(dst)).map(|ptr| D3D12_CPU_DESCRIPTOR_HANDLE { ptr }).ok_or(SAMPLER_DESTINATION)
}

/// `CreateSamplerX(desc, dst)` at an engine destination.
pub fn create_sampler(
    device: &ID3D12Device,
    desc: *const ConsoleSamplerDesc,
    dst: usize,
) -> Result<(), &'static str> {
    let result = (|| {
        if desc.is_null() {
            return Err(SAMPLER_DESC_NULL);
        }
        // SAFETY: the engine's desc on its stack (0x6C bytes), valid for the
        // call.
        let native = sampler_desc(&unsafe { desc.read_unaligned() }, aniso_point_mip(device))?;
        let at = destination(targets::range(TargetKind::Sampler), dst)?;
        // SAFETY: a checked desc and a descriptor handle of a live sampler
        // heap slot `0x70` created.
        unsafe { device.CreateSampler(&native, at) };
        #[cfg(feature = "shader-capture")]
        crate::measure::capture::note_sampler(at.ptr, &native);
        Ok(())
    })();
    match result {
        Ok(()) => count!(SAMPLER_APPLIED),
        Err(_) => count!(SAMPLER_REFUSED),
    }
    result
}
