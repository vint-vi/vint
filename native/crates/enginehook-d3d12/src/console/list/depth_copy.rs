//! The title's depth copy recorded as a depth copy.
//!
//! `CS_DepthCopy` / `CS_DepthCopyMasked` copy a cached D16 light map into the
//! frame's map 1:1, texel by texel and slice by slice, through a UAV of the
//! depth target. D3D12 has no such UAV, but copies between two depth targets
//! directly. The adapter hooks the calls of the two title functions that
//! dispatch it and names the copy ([`with`]); the function's one `Dispatch` on
//! the list is then recorded as one `CopyTextureRegion` per slice it writes.
//! The target is in `COPY_DEST` there: the barrier into its UAV layout was
//! recorded so (`super::barrier_companion::copied`).
//!
//! The target may be larger than the source: with more small lights than the
//! small frame maps, the title gives the next light a map of the tier above.
//! Its shader then writes the source's texels at the same coordinates and
//! leaves the rest. D3D12 copies depth by whole subresources only, so such a
//! copy goes through a buffer ([`DepthCopy::through`]): the target's slices,
//! the source's over their top-left corner, and the result back.
//!
//! A target with a companion (`UavCompanion::Depth16`, the ray-traced slots)
//! keeps the title's dispatch. Any shape that is not the proven copy stops by
//! name, with both textures' shapes.

use crate::measure::gpu_events::own;
use std::cell::Cell;
use std::ffi::c_void;
use std::fmt;

use enginehook_contract::plan::UavCompanion;
use enginehook_telemetry::counters;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_ACCESS_COPY_DEST, D3D12_BARRIER_ACCESS_COPY_SOURCE, D3D12_BARRIER_ACCESS_SHADER_RESOURCE,
    D3D12_BARRIER_LAYOUT_COPY_DEST, D3D12_BARRIER_LAYOUT_COPY_SOURCE, D3D12_BARRIER_LAYOUT_SHADER_RESOURCE,
    D3D12_BARRIER_SYNC_ALL_SHADING, D3D12_BARRIER_SYNC_COPY, D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RESOURCE_DESC,
    D3D12_SUBRESOURCE_FOOTPRINT, D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_DATA_PITCH_ALIGNMENT, D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT,
    ID3D12GraphicsCommandList7, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R16_TYPELESS;
use windows::core::Interface;

use super::barrier_companion::location;
use super::barrier_groups::{ConsoleBuffer, ConsoleGroup, ConsoleTexture, GROUP_BUFFER, emit as emit_groups, emit_textures};
use super::*;

counters! {
    pub DEPTH_COPIES = "console/list-depth-copies";
    pub DEPTH_COPY_SLICES = "console/list-depth-copy-slices";
    // Copies into a map larger than the source, through the buffer.
    pub DEPTH_COPIES_LARGER = "console/list-depth-copies-larger-target";
}

/// Texels per side one thread group writes: 16 threads of 2x2 texels.
const GROUP_TEXELS: u32 = 32;
/// The masked shader tests bit `slice & 31`; the title's mask is one byte.
const MASK_BITS: u32 = 8;
/// Bytes of the buffer a copy into a larger map goes through. The largest such
/// map is the middle tier's at the highest shadow quality: one slice of 2048 x
/// 2048 (three of 1024 or six of 768 take less).
pub const THROUGH_BYTES: u64 = 2048 * 2048 * TEXEL as u64;
/// Bytes of a D16 texel.
const TEXEL: u32 = 2;

/// One title depth copy: the native depth targets and the arguments the title
/// gave its shader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DepthCopy {
    pub source: *mut c_void,
    pub target: *mut c_void,
    pub width: u32,
    pub height: u32,
    pub slices: u32,
    /// The slices to write, bit per slice; `None` writes all of them.
    pub mask: Option<u8>,
    /// The buffer of [`THROUGH_BYTES`] a copy into a larger target goes
    /// through, null when the sizes are equal.
    pub through: *mut c_void,
}

/// How a checked copy is recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Way {
    /// Slice to slice: the sizes are equal.
    Whole,
    /// Through the buffer: the target is larger.
    Through(Rows),
}

/// The target's slices in the buffer, one after the other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Rows {
    pub width: u32,
    pub height: u32,
    pub pitch: u32,
    /// Bytes from one slice to the next.
    pub slice: u64,
}

impl Rows {
    fn of(width: u32, height: u32) -> Self {
        let pitch = (width * TEXEL).next_multiple_of(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT);
        let slice = u64::from(pitch) * u64::from(height);
        Self { width, height, pitch, slice: slice.next_multiple_of(u64::from(D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT)) }
    }
}

/// A texture's shape as a stop prints it.
struct Shape<'a>(&'a D3D12_RESOURCE_DESC);

impl fmt::Display for Shape<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let d = self.0;
        let (dimension, format, samples) = (d.Dimension.0, d.Format.0, d.SampleDesc.Count);
        write!(f, "{}x{}x{} mips={} format={format} samples={samples} dimension={dimension}", d.Width, d.Height, d.DepthOrArraySize, d.MipLevels)
    }
}

/// What a refused pair says in the log: the name and both shapes.
pub(super) fn told(name: &str, source: &D3D12_RESOURCE_DESC, target: &D3D12_RESOURCE_DESC) -> String {
    format!("{name} source=[{}] target=[{}]", Shape(source), Shape(target))
}

thread_local! {
    static NAMED: Cell<Option<DepthCopy>> = const { Cell::new(None) };
}

/// Runs `title`, whose one `Dispatch` is `copy`. A title function that
/// returned without dispatching stops by name.
pub fn with<R>(copy: DepthCopy, title: impl FnOnce() -> R) -> R {
    NAMED.set(Some(copy));
    let answer = title();
    if NAMED.take().is_some() {
        DRAW_REFUSALS.refuse(|| "shape=depth-copy-not-dispatched".to_string());
    }
    answer
}

/// The copy the running title function named, once.
#[inline]
pub(super) fn take() -> Option<DepthCopy> {
    NAMED.take()
}

/// Whether slice `slice` is written.
fn writes(copy: &DepthCopy, slice: u32) -> bool {
    copy.mask.is_none_or(|mask| mask >> slice & 1 != 0)
}

/// Checks that `groups` over the two targets is the proven copy: every texel
/// of the source's first slices to the same coordinates of the target, which
/// is as large or larger.
pub(super) fn check(
    copy: &DepthCopy,
    groups: [u32; 3],
    source: &D3D12_RESOURCE_DESC,
    target: &D3D12_RESOURCE_DESC,
) -> std::result::Result<Way, &'static str> {
    let kind = |d: &D3D12_RESOURCE_DESC| (d.Dimension, d.MipLevels, d.Format, d.SampleDesc.Count);
    if copy.source == copy.target || kind(source) != kind(target) || target.MipLevels != 1 || target.SampleDesc.Count != 1 {
        return Err("depth-copy-pair");
    }
    let (width, height) = (copy.width, copy.height);
    if (u64::from(width), height) != (source.Width, source.Height) || source.Width > target.Width || height > target.Height {
        return Err("depth-copy-size");
    }
    let layers = u32::from(source.DepthOrArraySize.min(target.DepthOrArraySize));
    if copy.slices == 0 || copy.slices > layers || (copy.mask.is_some() && copy.slices > MASK_BITS) {
        return Err("depth-copy-slices");
    }
    if groups != [width.div_ceil(GROUP_TEXELS), height.div_ceil(GROUP_TEXELS), copy.slices] {
        return Err("depth-copy-groups");
    }
    if (source.Width, height) == (target.Width, target.Height) {
        return Ok(Way::Whole);
    }
    // A partial group would write past the source's edge in a larger target.
    if width % GROUP_TEXELS != 0 || height % GROUP_TEXELS != 0 {
        return Err("depth-copy-edge");
    }
    if target.Format != DXGI_FORMAT_R16_TYPELESS {
        return Err("depth-copy-format");
    }
    let rows = Rows::of(target.Width as u32, target.Height);
    if copy.through.is_null() || rows.slice * u64::from(copy.slices) > THROUGH_BYTES {
        return Err("depth-copy-buffer");
    }
    Ok(Way::Through(rows))
}

/// The source's move to `COPY_SOURCE` and back to the title's read state.
fn source_barriers(source: *mut c_void) -> [ConsoleTexture; 2] {
    let read = (
        D3D12_BARRIER_SYNC_ALL_SHADING.0 as u32,
        D3D12_BARRIER_ACCESS_SHADER_RESOURCE.0 as u32,
        D3D12_BARRIER_LAYOUT_SHADER_RESOURCE.0 as u32,
    );
    let copy = (
        D3D12_BARRIER_SYNC_COPY.0 as u32,
        D3D12_BARRIER_ACCESS_COPY_SOURCE.0 as u32,
        D3D12_BARRIER_LAYOUT_COPY_SOURCE.0 as u32,
    );
    let from = |a: (u32, u32, u32), b: (u32, u32, u32)| ConsoleTexture {
        sync: [a.0, b.0],
        access: [a.1, b.1],
        layout: [a.2, b.2],
        resource: source,
        // Every subresource.
        range: [u32::MAX, 0, 0, 0, 0, 0],
        flags: 0,
    };
    [from(read, copy), from(copy, read)]
}

/// A slice of the copy's buffer as rows of `width` x `height` texels.
fn rows_at(buffer: *mut c_void, rows: &Rows, slice: u32, width: u32, height: u32) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: a borrowed interface pointer without a reference count
        // change; the location never drops it (`ManuallyDrop`).
        pResource: unsafe { std::mem::transmute_copy(&buffer) },
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
            PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: rows.slice * u64::from(slice),
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: DXGI_FORMAT_R16_TYPELESS,
                    Width: width,
                    Height: height,
                    Depth: 1,
                    RowPitch: rows.pitch,
                },
            },
        },
    }
}

/// The native calls of a checked copy into a larger target, which is in
/// `COPY_DEST` before and after. Returns the slices written.
///
/// The buffer is one for the process: only direct lists use it and they run
/// one after the other, so its first barrier orders this copy after the last.
pub(super) fn emit_through(list: &ID3D12GraphicsCommandList7, copy: &DepthCopy, rows: &Rows) -> u64 {
    let sync = D3D12_BARRIER_SYNC_COPY.0 as u32;
    let (reading, writing) = (
        (D3D12_BARRIER_ACCESS_COPY_SOURCE.0 as u32, D3D12_BARRIER_LAYOUT_COPY_SOURCE.0 as u32),
        (D3D12_BARRIER_ACCESS_COPY_DEST.0 as u32, D3D12_BARRIER_LAYOUT_COPY_DEST.0 as u32),
    );
    let target = |from: (u32, u32), to: (u32, u32)| {
        emit_textures(
            list,
            &[ConsoleTexture {
                sync: [sync; 2],
                access: [from.0, to.0],
                layout: [from.1, to.1],
                resource: copy.target,
                // Every subresource.
                range: [u32::MAX, 0, 0, 0, 0, 0],
                flags: 0,
            }],
        )
    };
    let buffer = |from: (u32, u32), to: (u32, u32)| {
        let barrier = ConsoleBuffer { sync: [sync; 2], access: [from.0, to.0], resource: copy.through, offset: 0, size: u64::MAX };
        emit_groups(list, &[ConsoleGroup { kind: GROUP_BUFFER, count: 1, barriers: std::ptr::from_ref(&barrier).cast() }]);
    };
    // SAFETY: live booked resources: whole subresources of depth targets
    // ([`check`]), and rows inside the buffer, each in the state the barriers
    // around the call name.
    let region = |to: &D3D12_TEXTURE_COPY_LOCATION, from: &D3D12_TEXTURE_COPY_LOCATION| unsafe {
        list.CopyTextureRegion(to, 0, 0, 0, from, None)
    };
    let slices = || (0..copy.slices).filter(|slice| writes(copy, *slice));
    let whole = |slice| rows_at(copy.through, rows, slice, rows.width, rows.height);
    let [to_copy, back] = source_barriers(copy.source);
    emit_textures(list, std::slice::from_ref(&to_copy));
    target(writing, reading);
    buffer(reading, writing);
    slices().for_each(|slice| region(&whole(slice), &location(copy.target, slice)));
    buffer(writing, writing);
    slices().for_each(|slice| region(&rows_at(copy.through, rows, slice, copy.width, copy.height), &location(copy.source, slice)));
    buffer(writing, reading);
    target(reading, writing);
    slices().for_each(|slice| region(&location(copy.target, slice), &whole(slice)));
    emit_textures(list, std::slice::from_ref(&back));
    enginehook_telemetry::count!(DEPTH_COPIES_LARGER);
    let copied = slices().count() as u64;
    enginehook_telemetry::count!(DEPTH_COPY_SLICES, copied);
    copied
}

/// The native calls of a checked copy between maps of one size; the target is
/// in `COPY_DEST`. Returns the slices written.
pub(super) fn emit(list: &ID3D12GraphicsCommandList7, copy: &DepthCopy) -> u64 {
    let [to_copy, back] = source_barriers(copy.source);
    emit_textures(list, std::slice::from_ref(&to_copy));
    let mut copied = 0;
    for slice in (0..copy.slices).filter(|slice| writes(copy, *slice)) {
        let (dst, src) = (location(copy.target, slice), location(copy.source, slice));
        // SAFETY: live booked depth targets of one shape ([`check`]), whole
        // subresources, in COPY_DEST / COPY_SOURCE.
        unsafe { list.CopyTextureRegion(&dst, 0, 0, 0, &src, None) };
        enginehook_telemetry::count!(DEPTH_COPY_SLICES);
        copied += 1;
    }
    emit_textures(list, std::slice::from_ref(&back));
    copied
}

/// Records `copy` in place of the title's `Dispatch(groups)`. `Ok(false)`: the
/// target has a companion, so the dispatch itself is to be recorded.
pub(super) fn record(this: This, copy: &DepthCopy, groups: [u32; 3]) -> std::result::Result<bool, String> {
    match crate::texture::companion::of(copy.target).map(|c| c.kind) {
        Some(UavCompanion::Depth16Copied) => {}
        Some(UavCompanion::Depth16) => return Ok(false),
        _ => return Err("depth-copy-target".into()),
    }
    let list = this_ref(this).ok_or("depth-copy-list")?;
    let host = list.barriers.as_ref().filter(|_| list.kind() == Some(ListKind::Direct)).ok_or("depth-copy-list")?;
    // SAFETY: the title's live native textures (the target is registered; the
    // source is the one its view names), borrowed for the call.
    let (source, target) =
        unsafe { (ID3D12Resource::from_raw_borrowed(&copy.source), ID3D12Resource::from_raw_borrowed(&copy.target)) };
    let (Some(source), Some(target)) = (source, target) else { return Err("depth-copy-pair".into()) };
    // SAFETY: plain reads of live resources.
    let (source, target) = unsafe { (source.GetDesc(), target.GetDesc()) };
    let way = check(copy, groups, &source, &target).map_err(|name| told(name, &source, &target))?;
    let _event = own::scope(host, &own::DEPTH_COPY);
    let span = crate::measure::gpu_time::span_begin(host, crate::measure::gpu_time::SpanKind::CompanionCopy);
    match way {
        Way::Whole => emit(host, copy),
        Way::Through(rows) => emit_through(host, copy, &rows),
    };
    span.end(host);
    enginehook_telemetry::count!(DEPTH_COPIES);
    super::pass_time::cmd(this, super::pass_time::Cmd::Copy);
    Ok(true)
}
