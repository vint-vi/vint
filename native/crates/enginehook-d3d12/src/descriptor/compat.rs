//! A view desc checked against its resource before the runtime sees it.
//!
//! `Create*View` returns nothing: a desc the runtime rejects (a mip or array
//! range past the resource, a dimension of another resource kind, a format
//! outside the resource's family) removes the device with
//! `DXGI_ERROR_INVALID_CALL` in a release run, and the first call to see it
//! is a later, unrelated one (`texture/tests_placed.rs`). Each view create
//! decodes its desc once into a [`Span`] (the one view decode table,
//! [`super::shape`]) and compares it with the resource's
//! own desc (`GetDesc`): a few integer compares per view create, never per
//! bind. A mismatch is a named refusal with both descs in the stop.
//!
//! The format rule is the castable superset: the view format is in the
//! resource format's family, or has the same element (block) size (a resource
//! may carry one castable format, `create_placed_texture`, that `GetDesc` does
//! not return). Formats with no row here (video, packed 4:2:2) are not
//! compared. A same-family view of a fully typed resource (the title's UNORM
//! views of sRGB textures) is valid on a device with typed format casting,
//! which the open requires (`DeviceRequirements::typed_format_casting`).

use enginehook_contract::refusal::{Field, Value};
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_DESC, D3D12_SHADER_RESOURCE_VIEW_DESC, D3D12_UNORDERED_ACCESS_VIEW_DESC, ID3D12Resource,
};

/// The view's dimension names another resource kind (buffer, 1D, 2D, 3D).
pub const DIMENSION: &str = "view-desc-incompatible-dimension";
/// The view's mips are past the resource's mip chain (or a count of 0).
pub const MIPS: &str = "view-desc-incompatible-mips";
/// The view's array slices (or 3D depth slices) are past the resource's.
pub const ARRAY: &str = "view-desc-incompatible-array";
/// A plane the resource format does not have, or a depth-stencil plane
/// format (`R32_FLOAT_X8X24`, `X32_G8X24`, `R24_X8`, `X24_G8`) on the other
/// plane.
pub const PLANE: &str = "view-desc-incompatible-plane";
/// A single-sample view of a multisampled resource, or a multisampled view
/// of a single-sample one.
pub const SAMPLES: &str = "view-desc-incompatible-samples";
/// A view format outside the resource format's family and element size.
pub const FORMAT: &str = "view-desc-incompatible-format";

use crate::{gpu_build, target_format};

pub use super::shape::{ALL_SLICES, Span};
use super::shape::{self, ViewDesc, REST, RES_3D, RES_BUFFER};

/// The span of a texture or buffer SRV (`None`: an acceleration structure
/// or an unknown dimension, refused before): [`shape::span`].
pub fn srv_span(d: &D3D12_SHADER_RESOURCE_VIEW_DESC) -> Option<Span> {
    shape::span(d)
}

/// The span of a UAV: [`shape::span`].
pub fn uav_span(d: &D3D12_UNORDERED_ACCESS_VIEW_DESC) -> Option<Span> {
    shape::span(d)
}

/// A format's family and element (block) bytes. `None`: not compared.
pub fn class(format: i32) -> Option<(u8, u8)> {
    Some(match format {
        1..=4 => (1, 16),
        5..=8 => (2, 12),
        9..=14 => (3, 8),
        15..=18 => (4, 8),
        19..=22 => (5, 8),
        23..=25 => (6, 4),
        26 => (7, 4),
        27..=32 => (8, 4),
        33..=38 => (9, 4),
        39..=43 => (10, 4),
        44..=47 => (11, 4),
        48..=52 => (12, 2),
        53..=59 => (13, 2),
        60..=64 => (14, 1),
        65 => (15, 1),
        67 => (16, 4),
        70..=72 => (17, 8),
        73..=75 => (18, 16),
        76..=78 => (19, 16),
        79..=81 => (20, 8),
        82..=84 => (21, 16),
        85 => (22, 2),
        86 => (23, 2),
        87 | 90 | 91 => (24, 4),
        88 | 92 | 93 => (25, 4),
        89 => (26, 4),
        94..=96 => (27, 16),
        97..=99 => (28, 16),
        115 => (29, 2),
        _ => return None,
    })
}

/// The depth-stencil families (D32S8, D24S8): planes 0 and 1.
fn two_planes(format: i32) -> bool {
    matches!(class(format), Some((5 | 11, _)))
}

/// `first .. first + count` inside `0 .. total` (`count == u32::MAX`: the rest).
fn within(first: u32, count: u32, total: u32) -> bool {
    first < total && (count == REST || (count != 0 && u64::from(first) + u64::from(count) <= u64::from(total)))
}

/// Checks `view` against `res` (the resource's own desc). Device-free.
pub fn check(res: &D3D12_RESOURCE_DESC, view: &Span) -> Result<(), &'static str> {
    if res.Dimension.0 != view.resource {
        return Err(DIMENSION);
    }
    if view.resource == RES_BUFFER {
        return Ok(());
    }
    if view.multisampled != (res.SampleDesc.Count > 1) {
        return Err(SAMPLES);
    }
    let mips = u32::from(res.MipLevels.max(1));
    if !view.multisampled && !within(view.mip_first, view.mip_count, mips) {
        return Err(MIPS);
    }
    let slices = if view.resource == RES_3D {
        (u32::from(res.DepthOrArraySize) >> view.mip_first.min(31)).max(1)
    } else {
        u32::from(res.DepthOrArraySize).max(1)
    };
    if !within(view.slice_first, view.slice_count, slices) {
        return Err(ARRAY);
    }
    let planes = if two_planes(res.Format.0) { 2 } else { 1 };
    if view.plane >= planes && class(res.Format.0).is_some() {
        return Err(PLANE);
    }
    if planes == 2 && shape::format_plane(view.format).is_some_and(|p| p != view.plane) {
        return Err(PLANE);
    }
    if view.format != res.Format.0 {
        if let (Some((fv, bv)), Some((fr, br))) = (class(view.format), class(res.Format.0)) {
            // A depth-stencil resource is read through its own family only.
            if fv != fr && (bv != br || two_planes(res.Format.0)) {
                return Err(FORMAT);
            }
        }
    }
    Ok(())
}

/// The byte width of a buffer resource (`None` for a texture): what a buffer
/// view's range is compared with, from the `GetDesc` the check already made.
fn buffer_width(res: &D3D12_RESOURCE_DESC) -> Option<u64> {
    (res.Dimension.0 == RES_BUFFER).then_some(res.Width)
}

/// Gives a view of a texture made in a stand-in format the texture's own
/// ([`target_format`]). Nothing at all in a build without them.
#[inline]
fn host_target<D: ViewDesc>(resource: Option<i32>, d: &mut D) -> Result<(), &'static str> {
    if gpu_build::STAND_IN_TARGETS {
        let format = target_format::view(D::KIND, resource, d.format())?;
        d.set_format(format);
    }
    Ok(())
}

/// A view desc of a live resource: [`ALL_SLICES`] resolved
/// ([`shape::all_slices`]), then [`check`] (one `GetDesc`); answers the
/// resource's [`buffer_width`]. A null resource is a null descriptor:
/// nothing to compare, no width. Shared by SRV, UAV, RTV and DSV.
pub fn resolve<D: ViewDesc>(resource: Option<&ID3D12Resource>, d: &mut D) -> Result<Option<u64>, &'static str> {
    let Some(r) = resource else {
        host_target(None, d)?;
        return Ok(None);
    };
    // SAFETY: the engine's live resource argument.
    let res = unsafe { r.GetDesc() };
    host_target(Some(res.Format.0), d)?;
    shape::all_slices(d, &res);
    shape::span(d).map_or(Ok(()), |v| check(&res, &v))?;
    Ok(buffer_width(&res))
}

/// The stop fields of a view span and its resource. Cold: read only on the
/// failure path.
pub fn fields(resource: *mut core::ffi::c_void, view: Option<Span>) -> Vec<Field<'static>> {
    let mut f = Vec::new();
    if let Some(v) = view {
        f.extend([
            ("view_mip_first", Value::U(u64::from(v.mip_first))),
            ("view_mip_count", Value::Hex(u64::from(v.mip_count))),
            ("view_slice_first", Value::U(u64::from(v.slice_first))),
            ("view_slice_count", Value::Hex(u64::from(v.slice_count))),
            ("view_plane", Value::U(u64::from(v.plane))),
            ("view_ms", Value::Bool(v.multisampled)),
        ]);
    }
    // SAFETY: a non-null argument is the engine's live `ID3D12Resource`.
    if let Some(r) = unsafe { ID3D12Resource::from_raw_borrowed(&resource) } {
        // SAFETY: as above.
        let d = unsafe { r.GetDesc() };
        f.extend([
            ("res_dimension", Value::U(d.Dimension.0 as u64)),
            ("res_format", Value::U(d.Format.0 as u64)),
            ("res_width", Value::U(d.Width)),
            ("res_height", Value::U(u64::from(d.Height))),
            ("res_depth_or_array", Value::U(u64::from(d.DepthOrArraySize))),
            ("res_mips", Value::U(u64::from(d.MipLevels))),
            ("res_samples", Value::U(u64::from(d.SampleDesc.Count))),
            ("res_flags", Value::Hex(d.Flags.0 as u64)),
        ]);
    }
    f
}
