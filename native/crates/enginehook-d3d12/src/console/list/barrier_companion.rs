//! Texture barriers that name a depth target with UAV companions
//! (`crate::texture::companion`).
//!
//! The engine moves the depth target into `UNORDERED_ACCESS` around the computes that write its planes (state 261
//! before, 271 after the dispatch), then back to a depth layout. The host target has no UAV: the UAV work runs on
//! the companions (one per plane the plan names: depth, and stencil for D16S8; each with the target's slices) and
//! their content is copied into the planes once, at the engine's barrier that leaves the UAV layout (the work's
//! end). Per barrier (`L0 -> L1`, the title's syncs `S`, accesses `A`, range `R`), companion `p` slice `s` =
//! target subresource `p * slices + s` (one mip):
//!
//! - enter (`L1 == UA`), overwriting plan: target `L0 -> COPY_DEST` (`S0 ->
//!   COPY`, `A0 -> COPY_DEST`, `R`, the title's flags); companions
//!   `UNDEFINED -> UA` (`COPY -> S1`, `NO_ACCESS -> A1`) with `DISCARD`: the
//!   pass writes every texel (only `UavCompanion::DepthOverwritten` and
//!   `Depth32Overwritten`, whose creates state it), or the title itself discards.
//! - enter, loading plan (`UavCompanion::loads`, no title `DISCARD`): target
//!   `L0 -> COPY_SOURCE`, companions `UNDEFINED -> COPY_DEST` with `DISCARD` (`COPY -> COPY`:
//!   the copies of an earlier leave in the same execute read them); each companion
//!   `<-` its plane; target `COPY_SOURCE -> COPY_DEST`, companions
//!   `COPY_DEST -> UA` (`COPY -> S1`, `COPY_DEST -> A1`).
//! - enter, held plan (`UavCompanion::held`: nothing writes the target but its
//!   UAVs, so the companions hold the content since the last leave): companions
//!   `COPY_SOURCE -> UA` (`COPY -> S1`, `COPY_SOURCE -> A1`), target `L0 ->
//!   COPY_DEST`; no copy.
//! - leave (`L0 == UA`): companions `UA -> COPY_SOURCE` (`S0 -> COPY`, `A0 ->
//!   COPY_SOURCE`); each plane `<-` its companion; target `COPY_DEST -> L1`
//!   (`COPY -> S1`, `COPY_DEST -> A1`, `R`, never `DISCARD`: the copy is the
//!   content).
//! - `UA -> UA`: the companions only, with the title's syncs and accesses.
//! - any other: the target as it is.
//!
//! A copied kind has no companion: [`copied`].
//!
//! Device-verified (debug layer + GPU validation, no message): the barrier
//! sequence and the copies R32_FLOAT <-> plane 0 and R8_UINT <-> plane 1 of
//! `R32G8X24_TYPELESS`, R16_UNORM <-> each slice of an `R16_TYPELESS` array
//! (`texture::tests_companion`, `texture::tests_layout`).
//! Checked once in [`check`](super::barrier_groups::check): a direct list
//! only (a copy into a depth target needs the direct queue), and a range
//! that selects at least one companion plane and slice of mip 0
//! ([`select`]): the companions, slices and copies are exactly the selected
//! ones (the title moves the depth plane out of the UAV layout alone).

use crate::measure::gpu_events::own;
use super::barrier_groups::{ConsoleTexture, emit_textures, host_texture};
use crate::texture::companion::Companions;
use enginehook_contract::plan::UavCompanion;
use std::ffi::c_void;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_ACCESS_COPY_DEST, D3D12_BARRIER_ACCESS_COPY_SOURCE, D3D12_BARRIER_ACCESS_NO_ACCESS,
    D3D12_BARRIER_LAYOUT_COPY_DEST, D3D12_BARRIER_LAYOUT_COPY_SOURCE, D3D12_BARRIER_LAYOUT_UNDEFINED,
    D3D12_BARRIER_SYNC_COPY,
    D3D12_TEXTURE_BARRIER_FLAG_DISCARD, D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, ID3D12GraphicsCommandList7, ID3D12Resource,
};

use super::barrier_table::LAYOUT_UA as UA;
const COPY: u32 = D3D12_BARRIER_SYNC_COPY.0 as u32;
const DISCARD: u32 = D3D12_TEXTURE_BARRIER_FLAG_DISCARD.0 as u32;

/// Whether a barrier enters or leaves the UAV layout (not both).
#[cfg(test)]
pub(super) fn moves_uav(layout: [u32; 2]) -> bool {
    (layout[0] == UA) != (layout[1] == UA)
}

/// Whether a barrier names the UAV layout on either side (the companions
/// take part).
#[inline]
pub(super) fn touches_uav(layout: [u32; 2]) -> bool {
    layout[0] == UA || layout[1] == UA
}

/// The companion planes and slices a barrier names: planes
/// `plane..plane + planes` (depth 0, stencil 1) and slices
/// `slice..slice + slices` of a one-mip target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Selection {
    pub plane: u32,
    pub planes: u32,
    pub slice: u32,
    pub slices: u32,
}

impl Selection {
    fn holds(self, plane: u32) -> bool {
        plane >= self.plane && plane < self.plane + self.planes
    }

    /// A companion's own range: its selected slices (one plane, one mip).
    fn companion_range(self) -> [u32; 6] {
        [0, 1, self.slice, self.slices, 0, 1]
    }
}

/// The companion planes and slices `range` names on a one-mip target of
/// `planes` companion planes and `slices` slices (`NumMipLevels == 0`: one
/// subresource index `plane * slices + slice`, or all). `None` when it names
/// no companion plane, another mip or a slice past the target: the barrier is
/// refused by name. The title may move one plane or slice at a time (the depth
/// plane leaves the UAV layout alone): the host moves and copies exactly
/// those.
#[inline]
pub(super) fn select(range: [u32; 6], planes: u32, slices: u32) -> Option<Selection> {
    let [first, mips, slice, count_slices, plane, count] = range;
    let (plane, plane_end, slice, slice_end) = if mips == 0 {
        if first == u32::MAX {
            (0, planes, 0, slices)
        } else {
            let (plane, slice) = (first / slices.max(1), first % slices.max(1));
            (plane, plane + 1, slice, slice + 1)
        }
    } else {
        if first != 0 || count == 0 || count_slices == 0 {
            return None;
        }
        (plane, plane.saturating_add(count), slice, slice.saturating_add(count_slices).min(slices))
    };
    let plane_end = plane_end.min(planes);
    if plane >= plane_end || slice >= slice_end {
        return None;
    }
    Some(Selection { plane, planes: plane_end - plane, slice, slices: slice_end - slice })
}

fn barrier(
    resource: *mut c_void,
    sync: [u32; 2],
    access: [u32; 2],
    layout: [u32; 2],
    range: [u32; 6],
    flags: u32,
) -> ConsoleTexture {
    ConsoleTexture { sync, access, layout, resource, range, flags }
}

pub(super) fn location(resource: *mut c_void, subresource: u32) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        // SAFETY: a live booked resource, borrowed for the call without a
        // reference count change (`ManuallyDrop` field of the location).
        pResource: unsafe { std::mem::transmute::<*mut c_void, std::mem::ManuallyDrop<Option<ID3D12Resource>>>(resource) },
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: subresource },
    }
}

/// The selected companions in plane order (depth, then stencil when present).
fn planes(c: &Companions, sel: Selection) -> impl Iterator<Item = (u32, *mut c_void)> {
    [c.depth, c.stencil]
        .into_iter()
        .enumerate()
        .map(|(p, r)| (p as u32, r))
        .filter(move |(p, r)| !r.is_null() && sel.holds(*p))
}

/// One barrier per selected companion, `make(resource)`; at most two.
fn each(c: &Companions, sel: Selection, make: impl Fn(*mut c_void) -> ConsoleTexture) -> ([ConsoleTexture; 2], usize) {
    let mut out = [ConsoleTexture { resource: std::ptr::null_mut(), ..make(c.depth) }; 2];
    let mut n = 0;
    for (_, resource) in planes(c, sel) {
        out[n] = make(resource);
        n += 1;
    }
    (out, n)
}

/// A checked barrier of a copied kind (`UavCompanion::copied`): the title's UAV
/// layout is the copy-destination one of the target itself, on either side,
/// since its one writer is a recorded copy ([`super::depth_copy`]).
pub(super) fn copied(title: &ConsoleTexture) -> ConsoleTexture {
    let mut b = host_texture(title);
    for side in 0..2 {
        if b.layout[side] == UA {
            b.sync[side] = COPY;
            b.access[side] = D3D12_BARRIER_ACCESS_COPY_DEST.0 as u32;
            b.layout[side] = D3D12_BARRIER_LAYOUT_COPY_DEST.0 as u32;
        }
    }
    b
}

/// One enter, in total and by the kind of target (each D32S8 and D32 kind has
/// one target: the counter says whether its pass is live).
fn count_enter(kind: UavCompanion) {
    enginehook_telemetry::count!(super::COMPANION_ENTER);
    match kind {
        UavCompanion::Depth => enginehook_telemetry::count!(super::COMPANION_ENTER_D32S8_KEPT),
        UavCompanion::DepthOverwritten => enginehook_telemetry::count!(super::COMPANION_ENTER_D32S8_OVERWRITTEN),
        UavCompanion::DepthStencil | UavCompanion::DepthStencilHeld => enginehook_telemetry::count!(super::COMPANION_ENTER_D16S8),
        UavCompanion::Depth16 => enginehook_telemetry::count!(super::COMPANION_ENTER_D16),
        UavCompanion::Depth32 => enginehook_telemetry::count!(super::COMPANION_ENTER_D32),
        UavCompanion::Depth32Overwritten => enginehook_telemetry::count!(super::COMPANION_ENTER_D32_OVERWRITTEN),
        UavCompanion::Depth16Copied | UavCompanion::None => {}
    }
}

/// Records one checked barrier that names a depth target with `companions`.
pub(super) fn record(list: &ID3D12GraphicsCommandList7, title: &ConsoleTexture, companions: Companions) {
    let b = host_texture(title);
    let c = &companions;
    let (no_access, copy_dest, copy_source) = (
        D3D12_BARRIER_ACCESS_NO_ACCESS.0 as u32,
        D3D12_BARRIER_ACCESS_COPY_DEST.0 as u32,
        D3D12_BARRIER_ACCESS_COPY_SOURCE.0 as u32,
    );
    let (undefined, dest, source) = (
        D3D12_BARRIER_LAYOUT_UNDEFINED.0 as u32,
        D3D12_BARRIER_LAYOUT_COPY_DEST.0 as u32,
        D3D12_BARRIER_LAYOUT_COPY_SOURCE.0 as u32,
    );
    // `check` refused a UAV-layout barrier whose range selects nothing.
    let sel = select(b.range, c.planes(), c.slices)
        .unwrap_or(Selection { plane: 0, planes: c.planes(), slice: 0, slices: c.slices });
    let part = sel.companion_range();
    let slices = sel.slice..sel.slice + sel.slices;
    match (b.layout[0] == UA, b.layout[1] == UA) {
        (false, true) if c.kind.held() && enginehook_telemetry::ab_on!("depth-companion-held", true) => {
            enginehook_telemetry::count!(super::COMPANION_ENTER);
            enginehook_telemetry::count!(super::COMPANION_ENTER_HELD);
            let (group, n) = each(c, sel, |r| barrier(r, [COPY, b.sync[1]], [copy_source, b.access[1]], [source, UA], part, 0));
            let target = barrier(b.resource, [b.sync[0], COPY], [b.access[0], copy_dest], [b.layout[0], dest], b.range, b.flags);
            emit_textures(list, &[target, group[0], group[1]][..1 + n]);
        }
        // The held kind here is the trial's other arm: the copies as before.
        (false, true) if (c.kind.loads() || c.kind.held()) && b.flags & DISCARD == 0 => {
            count_enter(c.kind);
            let _event = own::scope(list, &own::COMPANION);
            let span = crate::measure::gpu_time::span_begin(list, crate::measure::gpu_time::SpanKind::CompanionCopy);
            let (group, n) = each(c, sel, |r| barrier(r, [COPY, COPY], [no_access, copy_dest], [undefined, dest], part, DISCARD));
            let target = barrier(b.resource, [b.sync[0], COPY], [b.access[0], copy_source], [b.layout[0], source], b.range, 0);
            emit_textures(list, &[target, group[0], group[1]][..1 + n]);
            for (plane, resource) in planes(c, sel) {
                for slice in slices.clone() {
                    let (dst, src) = (location(resource, slice), location(b.resource, plane * c.slices + slice));
                    // SAFETY: live booked textures; COPY_DEST / COPY_SOURCE just recorded.
                    unsafe { list.CopyTextureRegion(&dst, 0, 0, 0, &src, None) };
                }
            }
            let (group, n) = each(c, sel, |r| barrier(r, [COPY, b.sync[1]], [copy_dest, b.access[1]], [dest, UA], part, 0));
            let target = barrier(b.resource, [COPY, COPY], [copy_source, copy_dest], [source, dest], b.range, 0);
            emit_textures(list, &[target, group[0], group[1]][..1 + n]);
            span.end(list);
        }
        (false, true) => {
            count_enter(c.kind);
            let (group, n) = each(c, sel, |r| barrier(r, [COPY, b.sync[1]], [no_access, b.access[1]], [undefined, UA], part, DISCARD));
            let target = barrier(b.resource, [b.sync[0], COPY], [b.access[0], copy_dest], [b.layout[0], dest], b.range, b.flags);
            emit_textures(list, &[target, group[0], group[1]][..1 + n]);
        }
        (true, false) => {
            enginehook_telemetry::count!(super::COMPANION_LEAVE);
            let _event = own::scope(list, &own::COMPANION);
            let span = crate::measure::gpu_time::span_begin(list, crate::measure::gpu_time::SpanKind::CompanionCopy);
            let (group, n) = each(c, sel, |r| barrier(r, [b.sync[0], COPY], [b.access[0], copy_source], [UA, source], part, 0));
            emit_textures(list, &group[..n]);
            for (plane, resource) in planes(c, sel) {
                for slice in slices.clone() {
                    let (dst, src) = (location(b.resource, plane * c.slices + slice), location(resource, slice));
                    // SAFETY: live booked textures; COPY_DEST / COPY_SOURCE recorded.
                    unsafe { list.CopyTextureRegion(&dst, 0, 0, 0, &src, None) };
                }
            }
            let back = barrier(b.resource, [COPY, b.sync[1]], [copy_dest, b.access[1]], [dest, b.layout[1]], b.range, 0);
            emit_textures(list, std::slice::from_ref(&back));
            span.end(list);
        }
        (true, true) => {
            enginehook_telemetry::count!(super::COMPANION_UAV);
            let (group, n) = each(c, sel, |r| barrier(r, b.sync, b.access, b.layout, part, 0));
            emit_textures(list, &group[..n]);
        }
        (false, false) => {
            enginehook_telemetry::count!(super::COMPANION_OTHER);
            emit_textures(list, std::slice::from_ref(&b));
        }
    }
}
