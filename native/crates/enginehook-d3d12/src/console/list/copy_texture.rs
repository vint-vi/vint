//! `CopyTextureRegionX` (`0x2a8`) and `CopyResourceX` (`0x2b0`): the console
//! copies with a trailing `D3D12XBOX_COPY_FLAGS` word.
//!
//! The one title caller is the engine's copy recorder: three `0x2a8` calls and
//! one `0x2b0` call, every one with `Flags = 0`. The copy locations are the
//! desktop `D3D12_TEXTURE_COPY_LOCATION` layout naming the native resources the
//! create seams published, so the slot decodes them once into a [`TextureCopy`]
//! and records the host `CopyTextureRegion`. A nonzero flags word, or a location
//! the host cannot take, stops by name with every argument and the title frames.

use super::*;
use crate::resource::buffer_view::lead_of;
use crate::target_format;
use enginehook_contract::texture::host_format;
use std::ffi::c_void;
use std::mem::ManuallyDrop;
use windows::Win32::Graphics::Direct3D12::{
    ID3D12Resource, D3D12_BOX, D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_SUBRESOURCE_FOOTPRINT,
    D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
    D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

/// `D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT`.
const PLACEMENT_ALIGNMENT: u64 = 512;
/// `D3D12_TEXTURE_DATA_PITCH_ALIGNMENT`.
const PITCH_ALIGNMENT: u32 = 256;

/// The head of a console copy location (`+0` resource, `+8` type); the union
/// at `+0x10` is read by type only ([`ConsoleFootprint`] or a `u32` index).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct ConsoleLocationHead {
    pub resource: *mut c_void,
    pub kind: u32,
    pub pad: u32,
}

/// The placed-footprint arm at `+0x10`.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ConsoleFootprint {
    pub offset: u64,
    pub format: u32,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub row_pitch: u32,
}

const _: () = assert!(std::mem::size_of::<ConsoleLocationHead>() == 0x10);
const _: () = assert!(std::mem::size_of::<D3D12_TEXTURE_COPY_LOCATION>() == 0x30);

/// One decoded end of a copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CopyEnd {
    Subresource { resource: usize, index: u32 },
    /// The footprint with its format already the host number.
    Footprint { resource: usize, footprint: ConsoleFootprint },
}

impl CopyEnd {
    /// The host resource this end names.
    fn resource(&self) -> usize {
        let (CopyEnd::Subresource { resource, .. } | CopyEnd::Footprint { resource, .. }) = *self;
        resource
    }

    fn host(&self) -> D3D12_TEXTURE_COPY_LOCATION {
        match *self {
            CopyEnd::Subresource { resource, index } => D3D12_TEXTURE_COPY_LOCATION {
                pResource: borrowed(resource),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: index },
            },
            CopyEnd::Footprint { resource, footprint: f } => D3D12_TEXTURE_COPY_LOCATION {
                pResource: borrowed(resource),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: f.offset,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: DXGI_FORMAT(f.format as i32),
                            Width: f.width,
                            Height: f.height,
                            Depth: f.depth,
                            RowPitch: f.row_pitch,
                        },
                    },
                },
            },
        }
    }
}

/// The whole decoded `CopyTextureRegionX` call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct TextureCopy {
    pub dst: CopyEnd,
    pub at: [u32; 3],
    pub src: CopyEnd,
    pub src_box: Option<[u32; 6]>,
}

/// Decodes one console location. `None` pointer is a named refusal.
///
/// # Safety
/// `location` is null or names a location the title built: the head, then the
/// union arm its type names.
pub(super) unsafe fn decode_end(location: *const ConsoleLocationHead) -> std::result::Result<CopyEnd, &'static str> {
    // SAFETY: the caller's contract.
    let Some(head) = (unsafe { location.as_ref() }) else {
        return Err("copy-texture-x-location-null");
    };
    if head.resource.is_null() {
        return Err("copy-texture-x-resource-null");
    }
    let resource = head.resource as usize;
    // SAFETY: the union starts right after the 16-byte head.
    let arm = unsafe { location.add(1) }.cast::<u8>();
    match head.kind {
        0 => {
            // SAFETY: a SUBRESOURCE_INDEX location holds a u32 at `+0x10`.
            let index = unsafe { arm.cast::<u32>().read_unaligned() };
            Ok(CopyEnd::Subresource { resource, index })
        }
        1 => {
            // SAFETY: a PLACED_FOOTPRINT location holds the footprint at `+0x10`.
            let f = unsafe { arm.cast::<ConsoleFootprint>().read_unaligned() };
            Ok(CopyEnd::Footprint { resource, footprint: host_footprint(f)? })
        }
        _ => Err("copy-texture-x-location-type"),
    }
}

/// The footprint the host takes: aligned as D3D12 requires, its format the
/// host number of the same format.
pub(super) fn host_footprint(f: ConsoleFootprint) -> std::result::Result<ConsoleFootprint, &'static str> {
    if f.offset % PLACEMENT_ALIGNMENT != 0 {
        return Err("copy-texture-x-footprint-offset");
    }
    if f.row_pitch == 0 || f.row_pitch % PITCH_ALIGNMENT != 0 {
        return Err("copy-texture-x-footprint-pitch");
    }
    match host_format(f.format) {
        None => Err("copy-texture-x-footprint-format"),
        // The console D16S8 numbers name the two-plane host D32S8: a footprint
        // in the console's plane layout is not the host's.
        Some(host) if host != f.format => Err("copy-texture-x-footprint-depth-stencil"),
        Some(_) => Ok(f),
    }
}

/// Decodes the whole call; any shape the host copy cannot take is named.
///
/// # Safety
/// As [`decode_end`] for both locations; `src_box` null or a `D3D12_BOX`.
pub(super) unsafe fn decode_copy(
    dst: *const ConsoleLocationHead,
    at: [u32; 3],
    src: *const ConsoleLocationHead,
    src_box: *const [u32; 6],
    flags: u32,
) -> std::result::Result<TextureCopy, &'static str> {
    if flags != 0 {
        return Err("copy-texture-x-flags");
    }
    // SAFETY: the caller's contract.
    let (dst, src) = unsafe { (decode_end(dst)?, decode_end(src)?) };
    if matches!(dst, CopyEnd::Footprint { .. }) && matches!(src, CopyEnd::Footprint { .. }) {
        return Err("copy-texture-x-footprint-pair");
    }
    // SAFETY: the caller's contract.
    let src_box = unsafe { src_box.as_ref() }.copied();
    Ok(TextureCopy { dst, at, src, src_box })
}

/// A placed-footprint end must name a buffer (D3D12 refuses a texture there
/// only at `Close`, error #861). The engine's footprint sources are its arena
/// buffer and its arm-B upload creates, both host buffers; a texture there is
/// a create decode that missed `copy_source`, named here at the call.
pub(super) fn footprints_on_buffers(copy: &TextureCopy, is_texture: impl Fn(usize) -> bool) -> std::result::Result<(), &'static str> {
    for end in [copy.dst, copy.src] {
        if let CopyEnd::Footprint { resource, .. } = end {
            if is_texture(resource) {
                return Err("copy-texture-x-footprint-on-texture");
            }
        }
    }
    Ok(())
}

/// A placed-footprint end on a chunk view whose resource starts before the
/// buffer ([`lead_of`]) is refused: a footprint's offset is a multiple of 512
/// from the resource's start, which the lead is not. The engine's footprint
/// buffers are its staging ones.
fn footprints_on_whole_buffers(copy: &TextureCopy) -> std::result::Result<(), &'static str> {
    for end in [&copy.dst, &copy.src] {
        if let CopyEnd::Footprint { resource, .. } = end
            && let Some(buffer) = borrowed(*resource).as_ref()
            && lead_of(buffer)? != 0
        {
            return Err("copy-texture-x-footprint-chunk-view");
        }
    }
    Ok(())
}

/// The format of a live native resource (0: a buffer).
fn resource_format(resource: usize) -> i32 {
    let resource = borrowed(resource);
    // SAFETY: a live resource; `GetDesc` reads its description.
    resource.as_ref().map_or(0, |r| unsafe { r.GetDesc() }.Format.0)
}

/// The format of the texels at one end of a copy.
fn end_format(end: &CopyEnd) -> i32 {
    match *end {
        CopyEnd::Subresource { resource, .. } => resource_format(resource),
        CopyEnd::Footprint { footprint, .. } => footprint.format as i32,
    }
}

fn borrowed(resource: usize) -> ManuallyDrop<Option<ID3D12Resource>> {
    // SAFETY: a live native resource the title passed, borrowed for the call
    // without a reference count change (`ManuallyDrop` field of the location).
    unsafe { std::mem::transmute::<usize, ManuallyDrop<Option<ID3D12Resource>>>(resource) }
}

/// `CopyTextureRegionX(pDst, DstX, DstY, DstZ, pSrc, pSrcBox, Flags)`.
#[allow(clippy::too_many_arguments)]
pub(super) extern "system" fn copy_texture_region_x(
    this: This,
    dst: *const ConsoleLocationHead,
    dst_x: u32,
    dst_y: u32,
    dst_z: u32,
    src: *const ConsoleLocationHead,
    src_box: *const [u32; 6],
    flags: u32,
) -> HRESULT {
    let Ok(native) = recording_any(this) else {
        return E_INVALIDARG;
    };
    // SAFETY: the title's locations and box for this call (SDK prototype).
    let decoded = unsafe { decode_copy(dst, [dst_x, dst_y, dst_z], src, src_box, flags) };
    // A copy into a latest-completed readback lands in its next target
    // (`super::copy_readback`).
    let mut latest = None;
    let checked = decoded
        .and_then(|copy| footprints_on_buffers(&copy, super::barrier_states::is_texture).map(|()| copy))
        .and_then(|copy| footprints_on_whole_buffers(&copy).map(|()| copy))
        .and_then(|mut copy| {
            target_format::copies(|| end_format(&copy.dst), || end_format(&copy.src))?;
            latest = super::copy_readback::retarget(&mut copy, super::copy_readback::direct(this))?;
            Ok(copy)
        });
    let copy = match checked {
        Ok(copy) => copy,
        Err(shape) => {
            // SAFETY: as above; only printed.
            let detail = unsafe { describe_call(dst, [dst_x, dst_y, dst_z], src, src_box, flags) };
            return refuse_copy(this, console_slot::COPY_TEXTURE_REGION_X, shape, &detail);
        }
    };
    count_copy(this, CopyKind::Region);
    super::pass_time::other(this, native.raw(), super::pass_time::Other::Copy);
    crate::machine::memory::target_use::copy(copy.dst.resource(), copy.src.resource());
    let (to, from) = (copy.dst.host(), copy.src.host());
    let host_box = copy.src_box.map(|b| D3D12_BOX {
        left: b[0],
        top: b[1],
        front: b[2],
        right: b[3],
        bottom: b[4],
        back: b[5],
    });
    // SAFETY: a live, open host list; both locations borrow live native
    // resources; the list copies the locations and the box before returning.
    unsafe {
        native.raw().CopyTextureRegion(&to, copy.at[0], copy.at[1], copy.at[2], &from, host_box.as_ref().map(|b| b as *const _))
    };
    if let Some(at) = latest {
        super::copy_readback::recorded(this, at);
    }
    S_OK
}

/// `CopyResourceX(dst, src, Flags)`: the desktop `CopyResource` for flags 0.
/// The engine passes one resource as both ends with the literal flag `0x10`
/// (its one list call, here a 2560x1440 D32S8 target): a copy of a resource
/// onto itself leaves its content as it is, so the only effect is on the
/// console's compression metadata, which a PC driver keeps itself across state
/// changes. That shape records nothing.
pub(super) extern "system" fn copy_resource_x(this: This, dst: This, src: This, flags: u32) -> HRESULT {
    let Ok(native) = recording_any(this) else {
        return E_INVALIDARG;
    };
    let shape = resource_x_shape(dst as usize, src as usize, flags).and_then(|shape| {
        target_format::copies(|| resource_format(dst as usize), || resource_format(src as usize))?;
        match (borrowed(dst as usize).as_ref(), borrowed(src as usize).as_ref()) {
            (Some(dst), Some(src)) => super::work::whole_resources(dst, src).map(|()| shape),
            _ => Ok(shape),
        }
    });
    let shape = match shape {
        Ok(ResourceX::InPlace) => {
            count_copy(this, CopyKind::Resource);
            return S_OK;
        }
        Ok(ResourceX::Copy) => {
            count_copy(this, CopyKind::Resource);
            super::pass_time::other(this, native.raw(), super::pass_time::Other::Copy);
            crate::machine::memory::target_use::copy(dst as usize, src as usize);
            let (to, from) = (borrowed(dst as usize), borrowed(src as usize));
            if let (Some(to), Some(from)) = (to.as_ref(), from.as_ref()) {
                // SAFETY: a live, open host list and two live native
                // resources, borrowed for the call.
                unsafe { native.raw().CopyResource(to, from) };
            }
            return S_OK;
        }
        Err(shape) => shape,
    };
    let detail = format!(
        "flags={flags:#x} dst={dst:p} [{}] src={src:p} [{}]",
        describe_resource(dst as usize),
        describe_resource(src as usize)
    );
    refuse_copy(this, console_slot::COPY_RESOURCE_X, shape, &detail)
}

/// What a `CopyResourceX` call asks of the host.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ResourceX {
    /// The desktop `CopyResource`.
    Copy,
    /// One resource onto itself with flag `0x10`: content unchanged, nothing
    /// to record.
    InPlace,
}

/// The console flag of the in-place form.
const RESOURCE_X_IN_PLACE: u32 = 0x10;

/// The `CopyResourceX` arguments the host takes.
pub(super) fn resource_x_shape(dst: usize, src: usize, flags: u32) -> std::result::Result<ResourceX, &'static str> {
    if dst == 0 || src == 0 {
        return Err("copy-resource-x-null");
    }
    match flags {
        0 => Ok(ResourceX::Copy),
        RESOURCE_X_IN_PLACE if dst == src => Ok(ResourceX::InPlace),
        _ => Err("copy-resource-x-flags"),
    }
}

/// A copy the host cannot take: faulted and stopped as a draw-path refusal
/// with every argument and the title frames.
#[cold]
#[inline(never)]
fn refuse_copy(this: This, offset: usize, shape: &str, detail: &str) -> HRESULT {
    let frames = enginehook_seam::stack::title_chain_here(10);
    refuse_shape(this, offset, &format!("{shape} {detail} title_frames={frames}"))
}

/// Every argument of a `CopyTextureRegionX` call, raw, for the stop line.
///
/// # Safety
/// As [`decode_copy`].
#[cold]
unsafe fn describe_call(
    dst: *const ConsoleLocationHead,
    at: [u32; 3],
    src: *const ConsoleLocationHead,
    src_box: *const [u32; 6],
    flags: u32,
) -> String {
    // SAFETY: the caller's contract.
    let (d, s, b) = unsafe { (describe_location(dst), describe_location(src), src_box.as_ref()) };
    format!("flags={flags:#x} dst={{{d}}} at={at:?} src={{{s}}} box={b:?}")
}

/// One location's fields and its resource's host description.
///
/// # Safety
/// As [`decode_end`].
unsafe fn describe_location(location: *const ConsoleLocationHead) -> String {
    // SAFETY: the caller's contract.
    let Some(head) = (unsafe { location.as_ref() }) else {
        return "null".to_string();
    };
    // SAFETY: the union follows the head; both arms are plain words.
    let arm = unsafe { location.add(1) }.cast::<u8>();
    let union = match head.kind {
        // SAFETY: as above.
        0 => format!("subresource={}", unsafe { arm.cast::<u32>().read_unaligned() }),
        // SAFETY: as above.
        1 => format!("footprint={:?}", unsafe { arm.cast::<ConsoleFootprint>().read_unaligned() }),
        _ => String::new(),
    };
    format!(
        "resource={:p} type={} {union} [{}]",
        head.resource,
        head.kind,
        describe_resource(head.resource as usize)
    )
}

/// The host description of a native resource the title passed (cold path).
fn describe_resource(resource: usize) -> String {
    if resource == 0 {
        return "null".to_string();
    }
    let r = borrowed(resource);
    let Some(r) = r.as_ref() else { return "null".to_string() };
    // SAFETY: a live native resource; `GetDesc` reads its description.
    let d = unsafe { r.GetDesc() };
    format!(
        "dim={} format={} {}x{}x{} mips={} flags={:#x}",
        d.Dimension.0, d.Format.0, d.Width, d.Height, d.DepthOrArraySize, d.MipLevels, d.Flags.0
    )
}
