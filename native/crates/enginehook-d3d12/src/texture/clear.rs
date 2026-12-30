//! Optimized clear values and the render/depth target census.
//!
//! - [`clear_value`]: the plan's [`ClearValue`] (read by the create seam at
//!   the engine's decision) as the `D3D12_CLEAR_VALUE` of the placed create,
//!   so the title's clears of that value take the fast-clear path. Given
//!   only to a resource that allows the matching target kind.
//! - Measuring build only (`telemetry`): every RT/DS create notes its
//!   resource's optimized value; RTV/DSV creates map their handle to it; a
//!   title clear whose value differs is counted
//!   (`texture/target-clear-mismatch`) and logged once per (format, value)
//!   shape. The census logs each target shape (format, typeless, castable
//!   format, UAV) at its 1st, 2nd, 4th, 8th ... create, for an RGP capture's
//!   decompressed-target list.

use enginehook_contract::plan::{ClearValue, TexturePlan};
use enginehook_telemetry::counters;
#[cfg(feature = "telemetry")]
use enginehook_telemetry::zero_site;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_CLEAR_VALUE, D3D12_CLEAR_VALUE_0, D3D12_DEPTH_STENCIL_VALUE, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

counters! {
    // Placed RT/DS created with an optimized clear value, and without one.
    pub TARGET_CLEAR_GIVEN = "texture/target-clear-given";
    pub TARGET_CLEAR_NONE = "texture/target-clear-none";
    // Title clears of a target whose value differs from its optimized one
    // (D3D12 warns; the clear leaves the fast path).
    pub TARGET_CLEAR_MISMATCH = "texture/target-clear-mismatch";
    // RT/DS creates that also allow UAV access, or have a typeless format.
    pub TARGET_CENSUS_UAV = "texture/target-census-uav";
    pub TARGET_CENSUS_TYPELESS = "texture/target-census-typeless";
}

/// The `D3D12_CLEAR_VALUE` for `plan` created as `desc`, or `None` (no value,
/// or the value's kind is not a target kind the resource allows).
pub fn clear_value(plan: &TexturePlan, desc: &D3D12_RESOURCE_DESC) -> Option<D3D12_CLEAR_VALUE> {
    match plan.clear? {
        ClearValue::Color { format, rgba } if desc.Flags.contains(D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET) => {
            Some(D3D12_CLEAR_VALUE {
                Format: DXGI_FORMAT(format as i32),
                Anonymous: D3D12_CLEAR_VALUE_0 { Color: rgba.map(f32::from_bits) },
            })
        }
        ClearValue::DepthStencil { format, depth, stencil } if desc.Flags.contains(D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL) => {
            Some(D3D12_CLEAR_VALUE {
                Format: DXGI_FORMAT(format as i32),
                Anonymous: D3D12_CLEAR_VALUE_0 {
                    DepthStencil: D3D12_DEPTH_STENCIL_VALUE { Depth: f32::from_bits(depth), Stencil: stencil },
                },
            })
        }
        _ => None,
    }
}

/// Whether a title colour clear `color` matches the optimized `value`
/// (bit-exact, as D3D12 compares).
pub fn color_matches(value: &ClearValue, color: &[f32; 4]) -> bool {
    matches!(value, ClearValue::Color { rgba, .. } if *rgba == color.map(f32::to_bits))
}

/// Whether a title depth/stencil clear matches the optimized `value` on the
/// planes it clears (`flags`: 1 depth, 2 stencil).
pub fn depth_matches(value: &ClearValue, flags: u32, depth: f32, stencil: u8) -> bool {
    match value {
        ClearValue::DepthStencil { depth: d, stencil: s, .. } => {
            (flags & 1 == 0 || *d == depth.to_bits()) && (flags & 2 == 0 || *s == stencil)
        }
        ClearValue::Color { .. } => false,
    }
}

/// One census row: what a render/depth target was created with.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Census {
    pub format: u32,
    pub typeless: bool,
    /// The one castable view format, 0 for none.
    pub cast: u32,
    pub uav: bool,
    pub render_target: bool,
    pub depth_stencil: bool,
    pub width: u32,
    pub height: u32,
    pub clear: bool,
}

/// The census row of a target plan, `None` for a texture that is no target.
pub fn census(plan: &TexturePlan, clear: bool) -> Option<Census> {
    let f = plan.flags;
    (f.render_target || f.depth_stencil).then(|| Census {
        format: plan.format,
        typeless: enginehook_contract::texture::is_typeless(plan.format),
        cast: plan.cast,
        uav: f.unordered_access || f.uav_companion.any(),
        render_target: f.render_target,
        depth_stencil: f.depth_stencil,
        width: plan.shape.width,
        height: plan.shape.height,
        clear,
    })
}

#[cfg(feature = "telemetry")]
mod on {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock, PoisonError};

    use enginehook_contract::plan::ClearValue;
    use enginehook_telemetry::count;

    use super::{Census, TARGET_CENSUS_TYPELESS, TARGET_CENSUS_UAV, TARGET_CLEAR_MISMATCH};

    #[derive(Default)]
    struct Book {
        /// Resource pointer -> its optimized value (every RT/DS create, so a
        /// reused address never keeps a stale value).
        resources: HashMap<usize, Option<ClearValue>>,
        /// Native RTV/DSV handle -> the value of the resource it names.
        views: HashMap<usize, Option<ClearValue>>,
        /// Census row -> creates.
        census: HashMap<Census, u64>,
        /// Mismatch shapes already logged.
        logged: std::collections::HashSet<(u32, [u32; 4])>,
    }

    fn book() -> std::sync::MutexGuard<'static, Book> {
        static BOOK: OnceLock<Mutex<Book>> = OnceLock::new();
        BOOK.get_or_init(Mutex::default).lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub fn note_target(resource: usize, value: Option<ClearValue>, row: Census) {
        if row.uav {
            count!(TARGET_CENSUS_UAV);
        }
        if row.typeless {
            count!(TARGET_CENSUS_TYPELESS);
        }
        let mut book = book();
        book.resources.insert(resource, value);
        let n = book.census.entry(row).or_insert(0);
        *n += 1;
        if n.is_power_of_two() {
            tracing::info!(
                creates = *n,
                format = row.format,
                typeless = row.typeless,
                cast = row.cast,
                uav = row.uav,
                rt = row.render_target,
                ds = row.depth_stencil,
                width = row.width,
                height = row.height,
                clear = row.clear,
                "texture census: target"
            );
        }
    }

    pub fn note_view(handle: usize, resource: usize) {
        let mut book = book();
        let value = book.resources.get(&resource).copied().flatten();
        book.views.insert(handle, value);
    }

    /// Counts a clear under the first site with the view's bytes (one slice,
    /// one sample), or under the second when it names rectangles.
    pub fn book_clear([whole, part]: [enginehook_telemetry::zeroed::Site; 2], handle: usize, all: bool) {
        if !all {
            return part.add(0);
        }
        let view = crate::measure::gpu_time::pass_on::view(handle);
        let texel = view.and_then(|v| crate::descriptor::compat::class(v.format)).map_or(0, |(_, bytes)| u64::from(bytes));
        whole.add(view.map_or(0, |v| u64::from(v.width) * u64::from(v.height)) * texel);
    }

    /// A title clear on `handle`: `matches` decides against the optimized
    /// value; `shape` names the clear for the once-per-shape log.
    pub fn check(handle: usize, matches: impl FnOnce(&ClearValue) -> bool, shape: [u32; 4]) {
        let mut book = book();
        let Some(Some(value)) = book.views.get(&handle).copied() else {
            return;
        };
        if matches(&value) {
            return;
        }
        count!(TARGET_CLEAR_MISMATCH);
        if book.logged.insert((value.format(), shape)) {
            tracing::warn!(?value, clear = ?shape, "texture: title clear differs from the optimized clear value");
        }
    }
}

/// Notes a created target (measuring build): its optimized value for the
/// clear check and its census row.
#[inline]
pub fn note_target(resource: usize, value: Option<ClearValue>, row: Census) {
    #[cfg(feature = "telemetry")]
    on::note_target(resource, value, row);
    #[cfg(not(feature = "telemetry"))]
    let _ = (resource, value, row);
}

/// Maps a native RTV/DSV `handle` to the value of `resource` (measuring build).
#[inline]
pub fn note_view(handle: usize, resource: usize) {
    #[cfg(feature = "telemetry")]
    on::note_view(handle, resource);
    #[cfg(not(feature = "telemetry"))]
    let _ = (handle, resource);
}

/// A title `ClearRenderTargetView` (measuring build): counts and logs once
/// per shape a value that differs from the target's optimized one, and books
/// the clear (`whole`: no rectangles).
#[inline]
pub fn check_color(handle: usize, color: &[f32; 4], whole: bool) {
    #[cfg(feature = "telemetry")]
    on::book_clear([zero_site!(CLEAR_COLOR), zero_site!(CLEAR_COLOR_PART)], handle, whole);
    #[cfg(feature = "telemetry")]
    on::check(handle, |v| color_matches(v, color), color.map(f32::to_bits));
    #[cfg(not(feature = "telemetry"))]
    let _ = (handle, color, whole);
}

/// A title `ClearDepthStencilView` (measuring build), as [`check_color`].
#[inline]
pub fn check_depth(handle: usize, flags: u32, depth: f32, stencil: u8, whole: bool) {
    #[cfg(feature = "telemetry")]
    on::book_clear([zero_site!(CLEAR_DEPTH), zero_site!(CLEAR_DEPTH_PART)], handle, whole);
    #[cfg(feature = "telemetry")]
    on::check(handle, |v| depth_matches(v, flags, depth, stencil), [flags, depth.to_bits(), u32::from(stencil), 0]);
    #[cfg(not(feature = "telemetry"))]
    let _ = (handle, flags, depth, stencil, whole);
}
