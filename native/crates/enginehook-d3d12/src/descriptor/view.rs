//! The view-create decisions device slots `0x90` (SRV), `0x98` (UAV), `0xa0`
//! (RTV) and `0xa8` (DSV) answer.
//!
//! The resource argument is the engine's record `+0x20`: the native `ID3D12Resource` the texture or
//! buffer seam published, passed straight through (no lookup). The desc is the standard desktop
//! desc (the engine builds it field by field); it is decoded by the one view decode table
//! ([`super::shape`]: dimension, array, mips, plane, format family) and the format goes through the
//! portable `host_format` row (console depth formats 118..120 -> 20..22, the host D32S8 family).
//! Destinations: SRV/UAV in the placed range -> staging `[i]` then visible `[i]` (as `write.rs`
//! does for `0x88`), in a plain CBV/SRV/UAV heap -> the native handle; RTV/DSV -> the engine handle
//! translated by [`super::targets`].
//!
//! Views are created when the engine creates or updates a resource, never per
//! draw: one validation, one native create, at most one copy.

use enginehook_contract::refusal::{Field, Value};
use enginehook_telemetry::{count, counters};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUFFER_SRV, D3D12_BUFFER_SRV_FLAGS, D3D12_BUFFER_UAV, D3D12_BUFFER_UAV_FLAGS, D3D12_CPU_DESCRIPTOR_HANDLE,
    D3D12_DEPTH_STENCIL_VIEW_DESC, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, D3D12_RENDER_TARGET_VIEW_DESC,
    D3D12_SHADER_RESOURCE_VIEW_DESC, D3D12_SHADER_RESOURCE_VIEW_DESC_0, D3D12_SRV_DIMENSION_BUFFER,
    D3D12_UAV_DIMENSION_BUFFER, D3D12_UNORDERED_ACCESS_VIEW_DESC, D3D12_UNORDERED_ACCESS_VIEW_DESC_0,
    ID3D12Device, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;
use windows::core::Interface;

use super::resolve::{self, TYPE_VIEWS, Target};
use super::targets::{self, TargetKind};
use super::node_view::NativeArm;
use super::view_word;
use super::{compat, identity, shape, write};
use crate::removal::ViewKind;
use crate::machine::memory::target_use::{self, View};

counters! {
    pub SRV_APPLIED = "descriptor/srv-applied";
    pub SRV_REFUSED = "descriptor/srv-refused";
    pub UAV_APPLIED = "descriptor/uav-applied";
    pub UAV_REFUSED = "descriptor/uav-refused";
    // Plane UAVs moved to a depth target's UAV companions.
    pub UAV_COMPANION = "descriptor/uav-companion";
    pub RTV_APPLIED = "descriptor/rtv-applied";
    pub RTV_REFUSED = "descriptor/rtv-refused";
    pub DSV_APPLIED = "descriptor/dsv-applied";
    pub DSV_REFUSED = "descriptor/dsv-refused";
    // Empty buffer views placed as null descriptors.
    pub BUFFER_NULL = "descriptor/buffer-view-null";
}

/// A null resource: the record's `+0x20` was never created.
pub const VIEW_RESOURCE: &str = "descriptor-view-resource-null";
/// A null desc: every engine site passes one.
pub const VIEW_DESC: &str = "descriptor-view-desc-null";
pub use super::shape::{
    dsv_desc, mapping_ok, rtv_desc, srv_desc, uav_desc, BUFFER_FORMAT, UAV_COUNTER, VIEW_DIMENSION, VIEW_FLAGS,
    VIEW_FORMAT, VIEW_MAPPING, VIEW_RAW, VIEW_STRUCTURED_FORMAT,
};
/// A UAV of a depth target with UAV companions that is not one of its 2D
/// plane views the plan names (`companion_uav_desc`).
pub const UAV_COMPANION_SHAPE: &str = "descriptor-uav-companion-shape";
/// An acceleration-structure SRV with a resource or a format: D3D12 takes
/// neither (the structure is named by its GPU VA alone).
pub const RTAS_SHAPE: &str = "descriptor-rtas-shape";
/// An acceleration-structure SRV whose location is null or not on the
/// 256-byte structure alignment.
pub const RTAS_LOCATION: &str = "descriptor-rtas-location";
/// An SRV/UAV destination that is not a CBV/SRV/UAV descriptor.
pub const VIEW_DESTINATION: &str = "descriptor-view-destination";
/// An RTV destination outside the live RTV heap.
pub const RTV_DESTINATION: &str = "descriptor-rtv-destination";
/// A DSV destination outside the live DSV heap.
pub const DSV_DESTINATION: &str = "descriptor-dsv-destination";

/// `D3D12_SRV_DIMENSION_RAYTRACING_ACCELERATION_STRUCTURE`.
pub const DIMENSION_RTAS: i32 = 11;
/// `D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BYTE_ALIGNMENT`.
const RTAS_ALIGN: u64 = 256;
/// The stop fields of an SRV desc: format, dimension, the buffer arm, the
/// texture span and the resource's own desc ([`compat::fields`]).
pub fn srv_fields(resource: *mut core::ffi::c_void, desc: *const D3D12_SHADER_RESOURCE_VIEW_DESC) -> Vec<Field<'static>> {
    let Ok(raw) = read(desc) else { return Vec::new() };
    let mut f = vec![("format", Value::U(raw.Format.0 as u64)), ("dimension", Value::U(raw.ViewDimension.0 as u64))];
    if raw.ViewDimension.0 == DIMENSION_RTAS {
        // SAFETY: the dimension names the acceleration-structure arm.
        f.push(("location", Value::Hex(unsafe { raw.Anonymous.RaytracingAccelerationStructure.Location })));
    }
    if raw.ViewDimension.0 == 1 {
        // SAFETY: the dimension names the buffer arm.
        let b = unsafe { raw.Anonymous.Buffer };
        f.extend([
            ("first", Value::U(b.FirstElement)),
            ("count", Value::U(u64::from(b.NumElements))),
            ("stride", Value::U(u64::from(b.StructureByteStride))),
            ("flags", Value::Hex(b.Flags.0 as u64)),
        ]);
    }
    f.push(("mapping", Value::Hex(u64::from(raw.Shader4ComponentMapping))));
    f.extend(compat::fields(resource, shape::span(&raw)));
    f
}

/// The stop fields of an RTV/DSV create: the engine handle, the live range
/// of that kind (engine start, span, increment; 0 when none is published),
/// the view's format and dimension and the resource's format, extent and
/// flags. Cold: read only on the failure path.
pub fn target_fields(kind: TargetKind, dst: usize, raw: *mut core::ffi::c_void, view: (u32, u32)) -> Vec<Field<'static>> {
    let range = targets::range(kind);
    let mut f = vec![
        ("dst", Value::Hex(dst as u64)),
        ("engine_start", Value::Hex(range.map_or(0, |r| r.engine_start) as u64)),
        ("span", Value::Hex(range.map_or(0, |r| r.span) as u64)),
        ("increment", Value::U(range.map_or(0, |r| r.increment) as u64)),
        ("view_format", Value::U(u64::from(view.0))),
        ("view_dimension", Value::U(u64::from(view.1))),
    ];
    if let Some(resource) = null_or_resource(&raw) {
        // SAFETY: the engine's live resource argument.
        let d = unsafe { resource.GetDesc() };
        f.extend([
            ("res_format", Value::U(d.Format.0 as u64)),
            ("res_width", Value::U(d.Width)),
            ("res_height", Value::U(u64::from(d.Height))),
            ("res_array", Value::U(u64::from(d.DepthOrArraySize))),
            ("res_flags", Value::Hex(d.Flags.0 as u64)),
        ]);
    }
    f
}

/// The stop fields of a DSV create ([`target_fields`] and the view span).
pub fn dsv_fields(dst: usize, raw: *mut core::ffi::c_void, desc: *const D3D12_DEPTH_STENCIL_VIEW_DESC) -> Vec<Field<'static>> {
    let view = read(desc).map_or((0, 0), |d| (d.Format.0 as u32, d.ViewDimension.0 as u32));
    let mut f = target_fields(TargetKind::Dsv, dst, raw, view);
    f.extend(compat::fields(core::ptr::null_mut(), read(desc).ok().as_ref().and_then(shape::span)));
    f
}

/// The stop fields of an RTV create ([`target_fields`] and the view span).
pub fn rtv_fields(dst: usize, raw: *mut core::ffi::c_void, desc: *const D3D12_RENDER_TARGET_VIEW_DESC) -> Vec<Field<'static>> {
    let view = read(desc).map_or((0, 0), |d| (d.Format.0 as u32, d.ViewDimension.0 as u32));
    let mut f = target_fields(TargetKind::Rtv, dst, raw, view);
    f.extend(compat::fields(core::ptr::null_mut(), read(desc).ok().as_ref().and_then(shape::span)));
    f
}

/// The stop fields of a UAV desc: format, dimension, the buffer and 2D
/// arms, the texture span and the resource's own desc ([`compat::fields`]).
pub fn uav_fields(resource: *mut core::ffi::c_void, desc: *const D3D12_UNORDERED_ACCESS_VIEW_DESC) -> Vec<Field<'static>> {
    let Ok(raw) = read(desc) else { return Vec::new() };
    let mut f = vec![("format", Value::U(raw.Format.0 as u64)), ("dimension", Value::U(raw.ViewDimension.0 as u64))];
    if raw.ViewDimension.0 == 1 {
        // SAFETY: the dimension names the buffer arm.
        let b = unsafe { raw.Anonymous.Buffer };
        f.extend([
            ("first", Value::U(b.FirstElement)),
            ("count", Value::U(u64::from(b.NumElements))),
            ("stride", Value::U(u64::from(b.StructureByteStride))),
            ("counter_offset", Value::U(b.CounterOffsetInBytes)),
            ("flags", Value::Hex(b.Flags.0 as u64)),
        ]);
    } else if raw.ViewDimension.0 == 4 {
        // SAFETY: the dimension names the 2D arm.
        let t = unsafe { raw.Anonymous.Texture2D };
        f.extend([("mip", Value::U(u64::from(t.MipSlice))), ("plane", Value::U(u64::from(t.PlaneSlice)))]);
    }
    f.extend(compat::fields(resource, shape::span(&raw)));
    f
}

/// The checked native acceleration-structure SRV of the engine's desc.
///
/// The engine's one RTAS view decision is view kind `0xC4`. The node is the
/// GPU VA the `create/bvh-memory` seam answered at a booked
/// acceleration-structure buffer, so the location passes through. Device-free.
pub fn rtas_srv_desc(raw: &D3D12_SHADER_RESOURCE_VIEW_DESC, null_resource: bool) -> Result<D3D12_SHADER_RESOURCE_VIEW_DESC, &'static str> {
    if !null_resource || raw.Format.0 != 0 {
        return Err(RTAS_SHAPE);
    }
    if !mapping_ok(raw.Shader4ComponentMapping) {
        return Err(VIEW_MAPPING);
    }
    // SAFETY: the dimension names the acceleration-structure arm.
    let location = unsafe { raw.Anonymous.RaytracingAccelerationStructure.Location };
    if location == 0 || location % RTAS_ALIGN != 0 {
        return Err(RTAS_LOCATION);
    }
    Ok(*raw)
}

/// A copied kind (`UavCompanion::copied`) has no companion: its depth view is
/// a null descriptor.
///
/// Mip 0 only; a 2D view of a one-slice target, or (D16 arrays) a 2D-array
/// view over the whole array. Any other view of such a target is refused
/// (`descriptor-uav-companion-shape`). Device-free.
pub fn companion_uav_desc(
    raw: &D3D12_UNORDERED_ACCESS_VIEW_DESC,
    companions: &crate::texture::companion::Companions,
) -> Result<(*mut core::ffi::c_void, D3D12_UNORDERED_ACCESS_VIEW_DESC), &'static str> {
    use crate::texture::companion::STENCIL_FORMAT;
    use windows::Win32::Graphics::Direct3D12::{D3D12_TEX2D_ARRAY_UAV, D3D12_TEX2D_UAV};
    let kind = companions.kind;
    // (mip, plane) of a view over every slice of the target.
    let (mip, plane) = match raw.ViewDimension.0 {
        // SAFETY: the dimension names the 2D arm.
        4 if companions.slices == 1 => {
            let t = unsafe { raw.Anonymous.Texture2D };
            (t.MipSlice, t.PlaneSlice)
        }
        5 if kind.arrays() => {
            // SAFETY: the dimension names the 2D-array arm.
            let t = unsafe { raw.Anonymous.Texture2DArray };
            if t.FirstArraySlice != 0 || (t.ArraySize != companions.slices && t.ArraySize != compat::ALL_SLICES) {
                return Err(UAV_COMPANION_SHAPE);
            }
            (t.MipSlice, t.PlaneSlice)
        }
        _ => return Err(UAV_COMPANION_SHAPE),
    };
    if mip != 0 {
        return Err(UAV_COMPANION_SHAPE);
    }
    let format = raw.Format.0 as u32;
    if kind.copied() {
        // Written by a recorded copy, never through this view.
        return match plane {
            0 if Some(format) == kind.depth_view() => Ok((std::ptr::null_mut(), *raw)),
            _ => Err(UAV_COMPANION_SHAPE),
        };
    }
    let (resource, host) = match plane {
        0 if Some(format) == kind.depth_view() => (companions.depth, kind.companion_format().ok_or(UAV_COMPANION_SHAPE)?),
        1 if kind.stencil() && format == STENCIL_FORMAT => (companions.stencil, STENCIL_FORMAT),
        _ => return Err(UAV_COMPANION_SHAPE),
    };
    if resource.is_null() {
        return Err(UAV_COMPANION_SHAPE);
    }
    count!(UAV_COMPANION);
    let mut desc = *raw;
    desc.Format = DXGI_FORMAT(host as i32);
    if raw.ViewDimension.0 == 4 {
        desc.Anonymous.Texture2D = D3D12_TEX2D_UAV { MipSlice: 0, PlaneSlice: 0 };
    } else {
        desc.Anonymous.Texture2DArray =
            D3D12_TEX2D_ARRAY_UAV { MipSlice: 0, FirstArraySlice: 0, ArraySize: companions.slices, PlaneSlice: 0 };
    }
    Ok((resource, desc))
}

/// Borrows the engine's `+0x20` as the native resource it is.
fn resource<'a>(raw: &'a *mut core::ffi::c_void) -> Result<&'a ID3D12Resource, &'static str> {
    // SAFETY: a non-null `+0x20` is the `ID3D12Resource` the texture or
    // buffer seam published (`into_raw`); the engine holds its reference for
    // the call.
    unsafe { ID3D12Resource::from_raw_borrowed(raw) }.ok_or(VIEW_RESOURCE)
}

/// The last view handed to the runtime, for the removal report.
#[inline]
fn note(kind: ViewKind, target: usize, format: i32, dimension: i32) {
    crate::removal::view(kind, target, format, dimension);
}

/// The engine's resource argument for SRV/UAV/RTV: null is a D3D12 null
/// descriptor (the desc is still required). The device create builds its null
/// view table this way. Non-null is borrowed as above.
fn null_or_resource<'a>(raw: &'a *mut core::ffi::c_void) -> Option<&'a ID3D12Resource> {
    // SAFETY: as for [`resource`]; null maps to `None`.
    unsafe { ID3D12Resource::from_raw_borrowed(raw) }
}

fn read<T: Copy>(desc: *const T) -> Result<T, &'static str> {
    if desc.is_null() {
        return Err(VIEW_DESC);
    }
    // SAFETY: the engine's desc on its stack, valid for the call.
    Ok(unsafe { desc.read_unaligned() })
}

/// Writes one CBV/SRV/UAV view at an engine destination through `create`,
/// and its view word beside it ([`view_word`]).
pub(super) fn place(
    device: &ID3D12Device,
    dst: usize,
    word: u32,
    create: impl FnOnce(D3D12_CPU_DESCRIPTOR_HANDLE),
) -> Result<(), &'static str> {
    let target = write::target(dst, 1)?;
    if matches!(target, Target::Native(range) if range.heap_type != TYPE_VIEWS) {
        return Err(VIEW_DESTINATION);
    }
    view_word::check_start(word, target)?;
    view_word::write_word(target, dst, 0, word);
    #[cfg(feature = "telemetry")]
    super::seen_buffers::written(dst);
    enginehook_telemetry::count_hot!(view_word::WORD_PLACED);
    match target {
        Target::Placed(index) => {
            let heap = identity::get().ok_or(resolve::ADDRESS_UNKNOWN)?;
            let staging = heap.staging_cpu(index);
            create(staging);
            // SAFETY: `index` is inside both identity heaps (classify).
            unsafe {
                device.CopyDescriptorsSimple(1, heap.visible_cpu(index), staging, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
            };
            // VINT, 2026-12-30. Propagate the title resource identity with its view.
            crate::ray_regeneration::views::copy(heap.visible_cpu(index).ptr, staging.ptr, 1);
            #[cfg(feature = "shader-capture")]
            crate::measure::capture::note_copy(device, 1, heap.visible_cpu(index).ptr, staging.ptr, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
        }
        Target::Native(range) if range.heap_type == TYPE_VIEWS => create(D3D12_CPU_DESCRIPTOR_HANDLE { ptr: dst }),
        Target::Native(_) => return Err(VIEW_DESTINATION),
    }
    Ok(())
}

/// The resource and word a converted view is created with: an empty buffer
/// view ([`view_word::BufferView::Null`]) is a null descriptor with word 0;
/// a live one keeps both. `plan` is the view's plan against the resource's
/// byte width (the [`compat`] check's own `GetDesc`: no second one).
fn settle<'a>(
    resource: Option<&'a ID3D12Resource>,
    word: u32,
    plan: Result<view_word::BufferView, &'static str>,
) -> Result<(Option<&'a ID3D12Resource>, u32), &'static str> {
    match plan? {
        view_word::BufferView::Live => Ok((resource, word)),
        view_word::BufferView::Null => {
            count!(BUFFER_NULL);
            Ok((None, 0))
        }
    }
}

/// The native desc, word and plan of a node SRV (an arena node view decoded
/// to its native arm, [`super::node_view::native_arm`]) on a buffer of byte
/// `width`; a structured view starts `offset` bytes past its
/// `FirstElement`. The rules of `srv_word_at` and `srv_plan`, run on the
/// arm's scalars ([`view_word::buffer_view_word`],
/// [`view_word::buffer_plan`]), and the desc built once, whole, from them:
/// no desc is copied and patched on the way to the driver. Device-free.
#[inline]
pub(super) fn node_srv_desc(
    mapping: u32,
    arm: NativeArm,
    offset: u64,
    width: u64,
) -> Result<(D3D12_SHADER_RESOURCE_VIEW_DESC, u32, view_word::BufferView), &'static str> {
    let NativeArm { mut format, mut first, mut count, mut stride, mut flags } = arm;
    let word = view_word::buffer_view_word(&mut format, &mut flags, &mut stride, (&mut first, &mut count), offset)?;
    let plan = view_word::buffer_plan(format, flags, (&mut first, &mut count), Some(width))?;
    let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT(format),
        ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
        Shader4ComponentMapping: mapping,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_SRV {
                FirstElement: first,
                NumElements: count,
                StructureByteStride: stride,
                Flags: D3D12_BUFFER_SRV_FLAGS(flags),
            },
        },
    };
    Ok((desc, word, plan))
}

/// [`node_srv_desc`] for a node UAV (no counter:
/// [`super::node_view::native_arm`] refused one). Device-free.
#[inline]
pub(super) fn node_uav_desc(
    arm: NativeArm,
    offset: u64,
    width: u64,
) -> Result<(D3D12_UNORDERED_ACCESS_VIEW_DESC, u32, view_word::BufferView), &'static str> {
    let NativeArm { mut format, mut first, mut count, mut stride, mut flags } = arm;
    let word = view_word::buffer_view_word(&mut format, &mut flags, &mut stride, (&mut first, &mut count), offset)?;
    let plan = view_word::buffer_plan(format, flags, (&mut first, &mut count), Some(width))?;
    let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT(format),
        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_UAV {
                FirstElement: first,
                NumElements: count,
                StructureByteStride: stride,
                CounterOffsetInBytes: 0,
                Flags: D3D12_BUFFER_UAV_FLAGS(flags),
            },
        },
    };
    Ok((desc, word, plan))
}

/// Writes one node SRV ([`node_srv_desc`]) on `resource` (an arena buffer of
/// byte `width`, [`super::arena::view_buffer`]) at an engine destination.
#[inline]
pub(super) fn place_srv(
    device: &ID3D12Device,
    (resource, width): (&ID3D12Resource, u64),
    mapping: u32,
    arm: NativeArm,
    offset: u64,
    dst: usize,
) -> Result<(), &'static str> {
    let (desc, word, plan) = node_srv_desc(mapping, arm, offset, width)?;
    let (resource, word) = settle(Some(resource), word, Ok(plan))?;
    note(ViewKind::Srv, resource.map_or(0, |r| r.as_raw() as usize), desc.Format.0, desc.ViewDimension.0);
    // SAFETY: a live resource (or a null descriptor), a checked desc and a
    // descriptor handle of a live CBV/SRV/UAV heap.
    place(device, dst, word, |at| {
        crate::ray_regeneration::views::srv(at.ptr, resource, &desc);
        #[cfg(feature = "shader-capture")]
        crate::measure::capture::note_srv(at.ptr, resource, &desc);
        unsafe { device.CreateShaderResourceView(resource, Some(&desc), at) }
    })?;
    #[cfg(feature = "telemetry")]
    super::seen_buffers::srv(dst, resource, &desc);
    #[cfg(feature = "telemetry")]
    crate::measure::relayout::viewed(resource);
    Ok(())
}

/// Writes one node UAV ([`node_uav_desc`]) on `resource` (an arena buffer of
/// byte `width`) at an engine destination.
#[inline]
pub(super) fn place_uav(
    device: &ID3D12Device,
    (resource, width): (&ID3D12Resource, u64),
    arm: NativeArm,
    offset: u64,
    dst: usize,
) -> Result<(), &'static str> {
    let (desc, word, plan) = node_uav_desc(arm, offset, width)?;
    let (resource, word) = settle(Some(resource), word, Ok(plan))?;
    note(ViewKind::Uav, resource.map_or(0, |r| r.as_raw() as usize), desc.Format.0, desc.ViewDimension.0);
    // SAFETY: a live resource, a checked desc, no counter resource and a
    // descriptor handle of a live CBV/SRV/UAV heap.
    place(device, dst, word, |at| {
        crate::ray_regeneration::views::uav(at.ptr, resource, &desc);
        #[cfg(feature = "shader-capture")]
        crate::measure::capture::note_uav(at.ptr, resource, &desc);
        unsafe { device.CreateUnorderedAccessView(resource, None, Some(&desc), at) }
    })
}

/// `CreateShaderResourceView(resource, desc, dst)` at an engine destination.
pub fn create_srv(
    device: &ID3D12Device,
    raw: *mut core::ffi::c_void,
    desc: *const D3D12_SHADER_RESOURCE_VIEW_DESC,
    dst: usize,
) -> Result<(), &'static str> {
    let result = (|| {
        let resource = null_or_resource(&raw);
        let raw_desc = read(desc)?;
        if raw_desc.ViewDimension.0 == DIMENSION_RTAS {
            let desc = rtas_srv_desc(&raw_desc, resource.is_none())?;
            // SAFETY: the checked desc names the acceleration-structure arm.
            let va = unsafe { desc.Anonymous.RaytracingAccelerationStructure.Location };
            // The structure's VA is the view base the lifted walks read: the
            // address words beside the `VIEW_RTAS` word ([`view_word`]).
            view_word::write_address(write::target(dst, 1)?, dst, 0, va);
            count!(view_word::RTAS_PLACED);
            target_use::viewed(dst, 0, View::Read);
            note(ViewKind::Srv, va as usize, desc.Format.0, desc.ViewDimension.0);
            // SAFETY: a null resource, a checked RTAS desc and a descriptor
            // handle of a live CBV/SRV/UAV heap.
            return place(device, dst, view_word::VIEW_RTAS, |at| {
                crate::ray_regeneration::views::srv(at.ptr, None, &desc);
                #[cfg(feature = "shader-capture")]
                crate::measure::capture::note_srv(at.ptr, None, &desc);
                unsafe { device.CreateShaderResourceView(None, Some(&desc), at) }
            });
        }
        let mut desc = srv_desc(&raw_desc)?;
        let width = compat::resolve(resource, &mut desc)?;
        let lead = view_word::srv_led(&mut desc, resource)?;
        let word = view_word::srv_word_at(&mut desc, resource.is_none(), lead)?;
        let (resource, word) = settle(resource, word, view_word::srv_plan(&mut desc, width))?;
        note(ViewKind::Srv, raw as usize, desc.Format.0, desc.ViewDimension.0);
        target_use::viewed(dst, raw as usize, View::Read);
        // SAFETY: a live resource, a checked desc and a descriptor handle of
        // a live CBV/SRV/UAV heap.
        place(device, dst, word, |at| {
            crate::ray_regeneration::views::srv(at.ptr, resource, &desc);
            #[cfg(feature = "shader-capture")]
            crate::measure::capture::note_srv(at.ptr, resource, &desc);
            unsafe { device.CreateShaderResourceView(resource, Some(&desc), at) }
        })?;
        #[cfg(feature = "telemetry")]
        super::seen_buffers::srv(dst, resource, &desc);
        #[cfg(feature = "telemetry")]
        crate::measure::relayout::viewed(resource);
        Ok(())
    })();
    match result {
        Ok(()) => enginehook_telemetry::count_hot!(SRV_APPLIED),
        Err(_) => count!(SRV_REFUSED),
    }
    result
}

/// [`create_srv`] on a slot already in use, which recording threads may be
/// copying from ([`super::live`]).
pub fn rewrite_srv(
    device: &ID3D12Device,
    raw: *mut core::ffi::c_void,
    desc: *const D3D12_SHADER_RESOURCE_VIEW_DESC,
    dst: usize,
) -> Result<(), &'static str> {
    let _no_copy = super::live::rewriting();
    create_srv(device, raw, desc, dst)
}

/// `CreateUnorderedAccessView(resource, counter, desc, dst)`.
pub fn create_uav(
    device: &ID3D12Device,
    raw: *mut core::ffi::c_void,
    counter: *mut core::ffi::c_void,
    desc: *const D3D12_UNORDERED_ACCESS_VIEW_DESC,
    dst: usize,
) -> Result<(), &'static str> {
    let result = (|| {
        if !counter.is_null() {
            return Err(UAV_COUNTER);
        }
        let raw_desc = read(desc)?;
        target_use::viewed(dst, raw as usize, View::Unordered);
        // The engine's plane UAVs of a depth target with UAV companions land
        // on the companions (`crate::texture::companion`).
        let (raw, mut desc) = match crate::texture::companion::of(raw) {
            Some(companions) => companion_uav_desc(&raw_desc, &companions)?,
            None => (raw, uav_desc(&raw_desc)?),
        };
        let resource = null_or_resource(&raw);
        let width = compat::resolve(resource, &mut desc)?;
        let lead = view_word::uav_led(&mut desc, resource)?;
        let word = view_word::uav_word_at(&mut desc, resource.is_none(), lead)?;
        let (resource, word) = settle(resource, word, view_word::uav_plan(&mut desc, width))?;
        note(ViewKind::Uav, raw as usize, desc.Format.0, desc.ViewDimension.0);
        // SAFETY: as for the SRV; no counter resource.
        place(device, dst, word, |at| {
            crate::ray_regeneration::views::uav(at.ptr, resource, &desc);
            #[cfg(feature = "shader-capture")]
            crate::measure::capture::note_uav(at.ptr, resource, &desc);
            unsafe { device.CreateUnorderedAccessView(resource, None, Some(&desc), at) }
        })
    })();
    match result {
        Ok(()) => enginehook_telemetry::count_hot!(UAV_APPLIED),
        Err(_) => count!(UAV_REFUSED),
    }
    result
}

/// `CreateRenderTargetView(resource, desc, dst)`: `dst` is an engine RTV
/// handle (engine RAM), translated to the native RTV heap.
pub fn create_rtv(
    device: &ID3D12Device,
    raw: *mut core::ffi::c_void,
    desc: *const D3D12_RENDER_TARGET_VIEW_DESC,
    dst: usize,
) -> Result<(), &'static str> {
    let result = (|| {
        let resource = null_or_resource(&raw);
        let mut desc = rtv_desc(&read(desc)?)?;
        compat::resolve(resource, &mut desc)?;
        let at = targets::native(TargetKind::Rtv, D3D12_CPU_DESCRIPTOR_HANDLE { ptr: dst }).ok_or(RTV_DESTINATION)?;
        note(ViewKind::Rtv, raw as usize, desc.Format.0, desc.ViewDimension.0);
        target_use::viewed(at.ptr, raw as usize, View::Read);
        // SAFETY: a live resource, a checked desc and a native RTV handle.
        unsafe { device.CreateRenderTargetView(resource, Some(&desc), at) };
        #[cfg(feature = "shader-capture")]
        crate::measure::capture::note_rtv(at.ptr, resource, &desc);
        #[cfg(feature = "diagnostics")]
        crate::present::probe::note_rtv(at.ptr, resource);
        #[cfg(feature = "telemetry")]
        {
            note_target(at.ptr, resource, desc.Format.0);
            crate::texture::clear::note_view(at.ptr, resource.map_or(0, |r| r.as_raw() as usize));
        }
        Ok(())
    })();
    match result {
        Ok(()) => count!(RTV_APPLIED),
        Err(_) => count!(RTV_REFUSED),
    }
    result
}

/// `CreateDepthStencilView(resource, desc, dst)`: `dst` is an engine DSV
/// handle, translated to the native DSV heap.
pub fn create_dsv(
    device: &ID3D12Device,
    raw: *mut core::ffi::c_void,
    desc: *const D3D12_DEPTH_STENCIL_VIEW_DESC,
    dst: usize,
) -> Result<(), &'static str> {
    let result = (|| {
        let resource = resource(&raw)?;
        let mut desc = dsv_desc(&read(desc)?)?;
        compat::resolve(Some(resource), &mut desc)?;
        let at = targets::native(TargetKind::Dsv, D3D12_CPU_DESCRIPTOR_HANDLE { ptr: dst }).ok_or(DSV_DESTINATION)?;
        note(ViewKind::Dsv, raw as usize, desc.Format.0, desc.ViewDimension.0);
        target_use::viewed(at.ptr, raw as usize, View::Read);
        // SAFETY: a live resource, a checked desc and a native DSV handle.
        unsafe { device.CreateDepthStencilView(resource, Some(&desc), at) };
        #[cfg(feature = "shader-capture")]
        crate::measure::capture::note_dsv(at.ptr, Some(resource), &desc);
        #[cfg(feature = "telemetry")]
        {
            note_target(at.ptr, Some(resource), desc.Format.0);
            crate::texture::clear::note_view(at.ptr, resource.as_raw() as usize);
        }
        Ok(())
    })();
    match result {
        Ok(()) => count!(DSV_APPLIED),
        Err(_) => count!(DSV_REFUSED),
    }
    result
}

/// The measuring build's pass report names a bound view by its resource's
/// size and the view format (`gpu_time::pass`).
#[cfg(feature = "telemetry")]
fn note_target(handle: usize, resource: Option<&ID3D12Resource>, format: i32) {
    let (width, height) = match resource {
        // SAFETY: a live resource.
        Some(r) => {
            let d = unsafe { r.GetDesc() };
            (d.Width as u32, d.Height)
        }
        None => (0, 0),
    };
    crate::measure::gpu_time::pass_on::note_view(handle, crate::measure::gpu_time::pass::Target { width, height, format });
}
