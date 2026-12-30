//! The list slots whose native counterpart lives on a newer host list
//! interface: `OMSetDepthBoundsX` (`ID3D12GraphicsCommandList1`),
//! `RSSetShadingRate` (`ID3D12GraphicsCommandList5`, the slot itself in
//! [`super::shading_rate`]) and `DispatchMesh`
//! (`ID3D12GraphicsCommandList6`), plus the `DriverHintX` diagnostics toggle.
//!
//! The shapes are the console's: the console
//! methods take the desktop arguments and the desktop enums (`D3D12_SHADING_RATE`
//! `0,1,4,5,6,9,10`, combiners `0..=4`). The v6 interface and the device's
//! optional-feature answers are read **once per list creation**
//! ([`newer_of`]); a slot costs one byte test and the host call. A feature the
//! host device does not have is a named refusal, never a silent drop.

use super::*;
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D12::{
    ID3D12GraphicsCommandList6, D3D12_FEATURE_D3D12_OPTIONS2, D3D12_FEATURE_D3D12_OPTIONS6,
    D3D12_FEATURE_D3D12_OPTIONS7, D3D12_FEATURE_DATA_D3D12_OPTIONS2,
    D3D12_FEATURE_DATA_D3D12_OPTIONS6, D3D12_FEATURE_DATA_D3D12_OPTIONS7,
    D3D12_MESH_SHADER_TIER_NOT_SUPPORTED,
    D3D12_VARIABLE_SHADING_RATE_TIER_1, D3D12_VARIABLE_SHADING_RATE_TIER_2,
};

/// The host device supports `OMSetDepthBounds`.
pub(super) const CAP_DEPTH_BOUNDS: u8 = 1 << 0;
/// Variable-rate shading tier 1 (a per-draw base rate).
pub(super) const CAP_VRS_TIER1: u8 = 1 << 1;
/// Variable-rate shading tier 2 (combiners other than pass-through).
pub(super) const CAP_VRS_TIER2: u8 = 1 << 2;
/// The 2x4, 4x2 and 4x4 rates.
pub(super) const CAP_VRS_ADDITIONAL: u8 = 1 << 3;
/// Mesh shaders (`DispatchMesh`).
pub(super) const CAP_MESH: u8 = 1 << 4;

/// `D3D12XBOX_DRIVER_HINT_MEMORY_STATISTICS_ENABLE` (SDK enum value 2): the
/// only feature the title passes (`edx=2`).
pub(super) const DRIVER_HINT_MEMORY_STATISTICS: u64 = 2;

/// The v6 host interface of `native` and the device's optional features, read
/// once when the list is created. A host list without the v6 interface has no
/// newer slot ([`CAP_*`](CAP_DEPTH_BOUNDS) all clear), so each such slot
/// refuses by name.
pub(super) fn newer_of(native: &ListHandle) -> (Option<ID3D12GraphicsCommandList6>, u8) {
    let Ok(newer) = native.raw().cast::<ID3D12GraphicsCommandList6>() else {
        return (None, 0);
    };
    // SAFETY: a live host list answers the device it was created on.
    let mut device: Option<ID3D12Device> = None;
    if unsafe { native.raw().GetDevice(&mut device) }.is_err() {
        return (Some(newer), 0);
    }
    let Some(device) = device else {
        return (Some(newer), 0);
    };
    let mut caps = 0;
    let mut options2 = D3D12_FEATURE_DATA_D3D12_OPTIONS2::default();
    // SAFETY: the out struct is the feature's own, sized by `size_of`.
    if unsafe {
        device.CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS2,
            std::ptr::from_mut(&mut options2).cast(),
            std::mem::size_of_val(&options2) as u32,
        )
    }
    .is_ok()
        && options2.DepthBoundsTestSupported.as_bool()
    {
        caps |= CAP_DEPTH_BOUNDS;
    }
    let mut options6 = D3D12_FEATURE_DATA_D3D12_OPTIONS6::default();
    // SAFETY: as above.
    if unsafe {
        device.CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS6,
            std::ptr::from_mut(&mut options6).cast(),
            std::mem::size_of_val(&options6) as u32,
        )
    }
    .is_ok()
    {
        if options6.VariableShadingRateTier.0 >= D3D12_VARIABLE_SHADING_RATE_TIER_1.0 {
            caps |= CAP_VRS_TIER1;
        }
        if options6.VariableShadingRateTier.0 >= D3D12_VARIABLE_SHADING_RATE_TIER_2.0 {
            caps |= CAP_VRS_TIER2;
        }
        if options6.AdditionalShadingRatesSupported.as_bool() {
            caps |= CAP_VRS_ADDITIONAL;
        }
    }
    let mut options7 = D3D12_FEATURE_DATA_D3D12_OPTIONS7::default();
    // SAFETY: as above.
    if unsafe {
        device.CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS7,
            std::ptr::from_mut(&mut options7).cast(),
            std::mem::size_of_val(&options7) as u32,
        )
    }
    .is_ok()
        && options7.MeshShaderTier.0 > D3D12_MESH_SHADER_TIER_NOT_SUPPORTED.0
    {
        caps |= CAP_MESH;
    }
    (Some(newer), caps)
}

/// The v6 host list of a recording **direct** list that has `cap`, or the
/// named refusal the slot answers with.
#[inline]
fn newer_with(this: This, cap: u8, shape: &'static str, offset: usize) -> std::result::Result<&'static ID3D12GraphicsCommandList6, HRESULT> {
    recording(this)?;
    // `recording` proved a live list.
    let list = this_ref(this).ok_or(E_INVALIDARG)?;
    match list.newer.as_ref() {
        Some(newer) if list.caps & cap == cap => Ok(newer),
        _ => Err(refuse_shape(this, offset, shape)),
    }
}

/// The base rates of `D3D12_SHADING_RATE` (SDK enum, same values on both
/// sides): 1x1, 1x2, 2x1, 2x2.
const BASE_RATES: [u32; 4] = [0x0, 0x1, 0x4, 0x5];
/// The additional rates: 2x4, 4x2, 4x4.
const ADDITIONAL_RATES: [u32; 3] = [0x6, 0x9, 0xA];
/// The highest `D3D12_SHADING_RATE_COMBINER` (`SUM`).
const LAST_COMBINER: u32 = 4;

/// The decision of one `RSSetShadingRate`: the capability it needs and the
/// combiners the host call takes (`None` when they are all pass-through, which
/// is the base rate unchanged on every tier), or the named refusal. Pure, so a
/// test asserts each refusal by name without a device.
pub(super) fn shading_rate_plan(
    rate: u32,
    combiners: Option<[u32; 2]>,
) -> std::result::Result<(u8, Option<[u32; 2]>), &'static str> {
    let mut needs = CAP_VRS_TIER1;
    if ADDITIONAL_RATES.contains(&rate) {
        needs |= CAP_VRS_ADDITIONAL;
    } else if !BASE_RATES.contains(&rate) {
        return Err("shading-rate-value");
    }
    let combiners = match combiners {
        Some(pair) if pair.iter().any(|c| *c > LAST_COMBINER) => {
            return Err("shading-rate-combiner-value")
        }
        Some(pair) if pair != [0, 0] => {
            needs |= CAP_VRS_TIER2;
            Some(pair)
        }
        _ => None,
    };
    Ok((needs, combiners))
}

/// `OMSetDepthBoundsX(min, max)` (min/max in `xmm1`/`xmm2`): the host
/// `OMSetDepthBounds` 1:1. The bounds test itself is the pipeline's state, as
/// on the console. A device without depth-bounds support is the named
/// `depth-bounds-unsupported`.
pub(super) extern "system" fn om_set_depth_bounds_x(this: This, min: f32, max: f32) {
    let Ok(newer) = newer_with(
        this,
        CAP_DEPTH_BOUNDS,
        "depth-bounds-unsupported",
        console_slot::OM_SET_DEPTH_BOUNDS_X,
    ) else {
        return;
    };
    // SAFETY: a live, open host list; two plain floats.
    unsafe { newer.OMSetDepthBounds(min, max) };
    if let Some(bound) = bound(this) {
        bound.depth_bounds(min, max);
    }
}

/// `DispatchMesh(x, y, z)` (`ID3D12GraphicsCommandList6`): the host `DispatchMesh`
/// 1:1 on a direct list of a mesh-capable device. A count past the D3D12 limits
/// (65535 per dimension, 2^22 in all) is the named `dispatch-groups-over-limit`
/// stop.
pub(super) extern "system" fn dispatch_mesh(this: This, x: u32, y: u32, z: u32) {
    #[cfg(feature = "shader-capture")]
    if super::captured::begin(this) {
        dispatch_mesh(this, x, y, z);
        super::captured::end(this, false, Some(crate::measure::capture::bound::Call::DispatchMesh([x, y, z])));
        return;
    }
    let Ok(newer) = newer_with(this, CAP_MESH, "dispatch-mesh-unsupported", console_slot::DISPATCH_MESH) else {
        return;
    };
    if mesh_groups_over_limit(x, y, z) {
        refuse_groups(this, console_slot::DISPATCH_MESH, [x, y, z]);
        return;
    }
    if !count_draw(this) {
        return;
    }
    #[cfg(feature = "telemetry")]
    super::unset_args::check(this, false);
    #[cfg(feature = "diagnostics")]
    super::traced_work::check(this, false, "mesh dispatch");
    super::pass_time::mesh_direct(this);
    // VINT, 2026-12-30. Only recognized glass and water pixel stages.
    let _reflection = super::reflections::bind(this, newer);
    // SAFETY: a live, open host list; plain group counts.
    unsafe { newer.DispatchMesh(x, y, z) };
}

/// `DriverHintX(feature, value)` (`r8d=1` then `0`). Feature 2 is the console's
/// `D3D12XBOX_DRIVER_HINT_MEMORY_STATISTICS_ENABLE`: a console driver
/// statistics toggle with no rendering effect and no host counterpart, so it is
/// a counted named no-op answering 0. Any other feature is the named
/// `driver-hint-unported` refusal.
pub(super) extern "system" fn driver_hint_x(this: This, feature: u64, _value: u64) -> u64 {
    if this_ref(this).is_none() {
        return 0;
    }
    if feature == DRIVER_HINT_MEMORY_STATISTICS {
        enginehook_telemetry::count!(DRIVER_HINT_NOOPS);
        return 0;
    }
    refuse(this, console_slot::DRIVER_HINT_X);
    0
}
