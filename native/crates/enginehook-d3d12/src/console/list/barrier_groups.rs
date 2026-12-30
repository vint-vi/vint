//! `Barrier(groupCount, groups)` (`+0x490`): the title's enhanced barriers,
//! recorded with one host `ID3D12GraphicsCommandList7::Barrier` on the title's
//! own group array.
//!
//! The values are the one table's ([`barrier_table`](super::barrier_table)). The console records are the
//! desktop layouts (`D3D12_BARRIER_GROUP` 16 bytes, `D3D12_GLOBAL_BARRIER` 16, `D3D12_TEXTURE_BARRIER` 64,
//! `D3D12_BUFFER_BARRIER` 40) and the title builds them so. The resource of each barrier is the engine
//! record's `+0x20`, the native `ID3D12Resource` the buffer, texture and arena creates publish. The sync
//! and access bits and the layouts `0..=30` have the same values on both sides; the console's
//! `D3D12_BARRIER_LAYOUT_PRESENT` is 31 where the desktop's is `COMMON` (0).
//!
//! So a call is checked once (bits, layouts, flags, resources) and, when no
//! texture barrier names layout 31, the title's array is passed to the host as
//! it is: no copy, no allocation, no state. A texture group that names layout
//! 31 is recorded in runs around each such barrier, which is copied to the
//! stack with 31 as `COMMON`. A texture barrier that names a depth target
//! with a UAV companion is recorded the same way, in runs around it, by
//! [`barrier_companion`](super::barrier_companion). One that names a
//! CPU-overwritten texture is recorded as `COMMON -> COMMON` by
//! [`barrier_common`](super::barrier_common). A buffer barrier that moves a
//! batch-cull ring into or out of argument access is copied to the stack with
//! the mesh stage's read added ([`mesh_limit`](super::mesh_limit)). A texture
//! barrier that reads depth without its sync is copied to the stack with it
//! added ([`barrier_depth_read`](super::barrier_depth_read)). Anything
//! else stops by name with its fields.

use super::*;
use std::ffi::c_void;
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D12::{
    ID3D12GraphicsCommandList7, D3D12_BARRIER_GROUP, D3D12_BUFFER_BARRIER,
    D3D12_FEATURE_D3D12_OPTIONS12, D3D12_FEATURE_DATA_D3D12_OPTIONS12, D3D12_GLOBAL_BARRIER,
    D3D12_TEXTURE_BARRIER,
};

/// `D3D12_BARRIER_GROUP` as the title builds it (`{Type, NumBarriers, ptr}`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct ConsoleGroup {
    /// `D3D12_BARRIER_TYPE`: 0 global, 1 texture, 2 buffer.
    pub kind: u32,
    /// Barriers in the group.
    pub count: u32,
    /// The group's barrier records.
    pub barriers: *const c_void,
}

/// `D3D12_GLOBAL_BARRIER`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct ConsoleGlobal {
    /// `SyncBefore`, `SyncAfter`.
    pub sync: [u32; 2],
    /// `AccessBefore`, `AccessAfter`.
    pub access: [u32; 2],
}

/// `D3D12_TEXTURE_BARRIER` (accesses `+8`, layouts `+0x10`, resource `+0x18`,
/// range `+0x20`, flags `+0x38`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct ConsoleTexture {
    /// `SyncBefore`, `SyncAfter`.
    pub sync: [u32; 2],
    /// `AccessBefore`, `AccessAfter`.
    pub access: [u32; 2],
    /// `LayoutBefore`, `LayoutAfter`.
    pub layout: [u32; 2],
    /// The native texture (engine record `+0x20`).
    pub resource: *mut c_void,
    /// `D3D12_BARRIER_SUBRESOURCE_RANGE`.
    pub range: [u32; 6],
    /// `D3D12_TEXTURE_BARRIER_FLAGS`.
    pub flags: u32,
}

/// `D3D12_BUFFER_BARRIER` (accesses `+8`, resource `+0x10`, offset 0, size
/// `u64::MAX`).
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct ConsoleBuffer {
    /// `SyncBefore`, `SyncAfter`.
    pub sync: [u32; 2],
    /// `AccessBefore`, `AccessAfter`.
    pub access: [u32; 2],
    /// The native buffer (engine record `+0x20`).
    pub resource: *mut c_void,
    /// `Offset`.
    pub offset: u64,
    /// `Size`.
    pub size: u64,
}

const _: () = assert!(size_of::<ConsoleGroup>() == 16 && size_of::<D3D12_BARRIER_GROUP>() == 16);
const _: () = assert!(align_of::<ConsoleGroup>() == align_of::<D3D12_BARRIER_GROUP>());
const _: () = assert!(size_of::<ConsoleGlobal>() == size_of::<D3D12_GLOBAL_BARRIER>());
const _: () = assert!(size_of::<ConsoleTexture>() == 64 && size_of::<D3D12_TEXTURE_BARRIER>() == 64);
const _: () = assert!(offset_of!(ConsoleTexture, resource) == offset_of!(D3D12_TEXTURE_BARRIER, pResource));
const _: () = assert!(offset_of!(ConsoleTexture, range) == offset_of!(D3D12_TEXTURE_BARRIER, Subresources));
const _: () = assert!(offset_of!(ConsoleTexture, flags) == offset_of!(D3D12_TEXTURE_BARRIER, Flags));
const _: () = assert!(size_of::<ConsoleBuffer>() == 40 && size_of::<D3D12_BUFFER_BARRIER>() == 40);
const _: () = assert!(offset_of!(ConsoleBuffer, resource) == offset_of!(D3D12_BUFFER_BARRIER, pResource));
const _: () = assert!(offset_of!(ConsoleBuffer, size) == offset_of!(D3D12_BUFFER_BARRIER, Size));

/// `D3D12_BARRIER_TYPE_*`.
pub(super) const GROUP_GLOBAL: u32 = 0;
pub(super) const GROUP_TEXTURE: u32 = 1;
pub(super) const GROUP_BUFFER: u32 = 2;

use super::barrier_table::{
    check_sync_access, host_layout, texture_flags_known, ACCESS_WITHOUT_SYNC, LAYOUT_COMMON, LAYOUT_CONSOLE_PRESENT, LAYOUT_UNDEFINED, SYNC_NONE,
    TEXTURE_FLAG_DISCARD,
};

/// One refused barrier, with every field the stop names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Refused {
    pub shape: &'static str,
    pub group: u32,
    pub index: u32,
    pub kind: u32,
    pub sync: [u32; 2],
    pub access: [u32; 2],
    pub layout: [u32; 2],
    pub flags: u32,
    /// The texture barrier's subresource range (zero for other kinds).
    pub range: [u32; 6],
}

impl Refused {
    fn group(shape: &'static str, group: u32, kind: u32) -> Self {
        Refused { shape, group, index: 0, kind, sync: [0; 2], access: [0; 2], layout: [0; 2], flags: 0, range: [0; 6] }
    }
}

/// A console layout with a row in the one table.
#[inline]
fn layout_known(layout: u32) -> bool {
    host_layout(layout).is_some()
}

/// The pair of a barrier that names no texture: no depth read to correct.
#[inline]
fn matched(sync: [u32; 2], access: [u32; 2]) -> std::result::Result<(), &'static str> {
    if check_sync_access(sync, access)? { Err(ACCESS_WITHOUT_SYNC) } else { Ok(()) }
}

/// What a checked call needs from [`record`] beyond the title's array.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Split {
    /// Some texture barrier names layout 31.
    pub present: bool,
    /// Some texture barrier names a depth target with a UAV companion.
    pub companion: bool,
    /// Some texture barrier names a texture with a readback child.
    pub readback: bool,
    /// Some texture barrier names a CPU-overwritten texture, which rests in
    /// `COMMON` whatever layout the engine names.
    pub common: bool,
    /// Some buffer barrier moves a batch-cull ring into or out of argument
    /// access.
    pub ring: bool,
    /// Some texture barrier reads depth without the sync that goes with it.
    /// Corrected in front of [`record`], so not one of [`Split::any`].
    pub depth_read: bool,
    /// Some barrier names no sync before it, or after it (`SYNC_NONE`): D3D12
    /// then allows its resource no earlier, or no later, use in the same
    /// `ExecuteCommandLists`. Nothing to split for either.
    pub unsynced: [bool; 2],
}

impl Split {
    #[inline]
    fn sync(&mut self, sync: [u32; 2]) {
        self.unsynced[0] |= sync[0] == SYNC_NONE;
        self.unsynced[1] |= sync[1] == SYNC_NONE;
    }

    fn any(self) -> bool {
        self.present || self.companion || self.readback || self.common || self.ring
    }
}

/// Checks one call's groups (`direct`: the list is a direct list). The
/// [`Split`] says which barriers need the split record ([`record`]). Pure over
/// the records and the live companion pairs, so the tests assert each refusal.
///
/// # Safety
/// Each group's pointer names `count` records of its kind.
pub(super) unsafe fn check(groups: &[ConsoleGroup], direct: bool) -> std::result::Result<Split, Refused> {
    let mut split = Split::default();
    let mut census = Census::default();
    let pairs = crate::texture::companion::any();
    let children = crate::texture::readback::any();
    for (at, group) in groups.iter().enumerate() {
        let at = at as u32;
        if group.count > 0 && group.barriers.is_null() {
            return Err(Refused::group("barrier-group-null", at, group.kind));
        }
        match group.kind {
            GROUP_GLOBAL => {
                // SAFETY: the caller's contract.
                let records = unsafe { items(group.barriers.cast::<ConsoleGlobal>(), group.count) };
                census.globals += records.len() as u64;
                for (index, barrier) in records.iter().enumerate() {
                    census.sync(barrier.sync);
                    split.sync(barrier.sync);
                    if let Err(shape) = matched(barrier.sync, barrier.access) {
                        return Err(Refused {
                            index: index as u32,
                            sync: barrier.sync,
                            access: barrier.access,
                            ..Refused::group(shape, at, group.kind)
                        });
                    }
                }
            }
            GROUP_TEXTURE => {
                // SAFETY: the caller's contract.
                let records = unsafe { items(group.barriers.cast::<ConsoleTexture>(), group.count) };
                census.textures += records.len() as u64;
                for (index, barrier) in records.iter().enumerate() {
                    census.texture(barrier);
                    split.sync(barrier.sync);
                    if enginehook_telemetry::enabled() && barrier.flags & TEXTURE_FLAG_DISCARD != 0 {
                        enginehook_telemetry::count!(enginehook_telemetry::zeroed::TITLE_DISCARD);
                    }
                    let pair = check_sync_access(barrier.sync, barrier.access);
                    split.depth_read |= pair == Ok(true);
                    let shape = if barrier.resource.is_null() {
                        Some("barrier-resource-null")
                    } else if let Err(shape) = pair {
                        Some(shape)
                    } else if pair == Ok(true) && !direct {
                        // Neither the access nor its sync exists there.
                        Some("barrier-depth-read-list")
                    } else if !layout_known(barrier.layout[0]) || !layout_known(barrier.layout[1]) {
                        Some("barrier-layout")
                    } else if !texture_flags_known(barrier.flags) {
                        Some("barrier-texture-flags")
                    } else if let Some(companions) =
                        crate::texture::companion::of(barrier.resource).filter(|_| pairs)
                    {
                        split.companion = true;
                        if !direct {
                            Some("barrier-companion-list")
                        } else if barrier_companion::touches_uav(barrier.layout)
                            && barrier_companion::select(barrier.range, companions.planes(), companions.slices).is_none()
                        {
                            Some("barrier-companion-range")
                        } else {
                            None
                        }
                    } else if let Some((_, child)) = crate::texture::readback::of(barrier.resource).filter(|_| children) {
                        split.readback = true;
                        // Only a barrier that ends the write records the copy,
                        // on the list that ends it: the direct list, or the
                        // compute list whose queue's fence the gate then
                        // waits (`texture::readback::Taken::Compute`). A
                        // latest-completed child is read against the direct
                        // queue alone, so its copy stays on a direct list.
                        // Any other barrier on the texture is recorded as it
                        // is on any list (e.g. the compute list's UAV -> UAV
                        // ordering).
                        let ends = barrier_readback::ends_write(barrier.layout);
                        if ends && !direct && child.slot_stride != 0 {
                            Some("barrier-readback-list")
                        } else if ends && (!barrier_readback::holds_first(barrier.range) || barrier.flags != 0) {
                            Some("barrier-readback-range")
                        } else {
                            None
                        }
                    } else if let Some(engine) = crate::texture::common_rest::of(barrier.resource) {
                        split.common = true;
                        barrier_common::translate(barrier, engine).err()
                    } else {
                        None
                    };
                    if let Some(shape) = shape {
                        return Err(Refused {
                            shape,
                            group: at,
                            index: index as u32,
                            kind: group.kind,
                            sync: barrier.sync,
                            access: barrier.access,
                            layout: barrier.layout,
                            flags: barrier.flags,
                            range: barrier.range,
                        });
                    }
                    split.present |= barrier.layout.contains(&LAYOUT_CONSOLE_PRESENT);
                }
            }
            GROUP_BUFFER => {
                // SAFETY: the caller's contract.
                let records = unsafe { items(group.barriers.cast::<ConsoleBuffer>(), group.count) };
                census.buffers += records.len() as u64;
                for (index, barrier) in records.iter().enumerate() {
                    census.sync(barrier.sync);
                    split.sync(barrier.sync);
                    // Measuring build: the argument buffers' moves into
                    // indirect-argument access (`gpu_time::work`).
                    crate::measure::gpu_time::note_buffer_barrier(barrier.resource as usize, barrier.access);
                    let shape = if barrier.resource.is_null() {
                        Some("barrier-resource-null")
                    } else if barrier.offset != 0 || barrier.size != u64::MAX {
                        Some("barrier-buffer-range")
                    } else if let Err(shape) = matched(barrier.sync, barrier.access) {
                        Some(shape)
                    } else {
                        match mesh_limit::widens(barrier, direct) {
                            Ok(ring) => {
                                split.ring |= ring;
                                None
                            }
                            Err(shape) => Some(shape),
                        }
                    };
                    if let Some(shape) = shape {
                        return Err(Refused {
                            index: index as u32,
                            sync: barrier.sync,
                            access: barrier.access,
                            ..Refused::group(shape, at, group.kind)
                        });
                    }
                }
            }
            _ => return Err(Refused::group("barrier-group-type", at, group.kind)),
        }
    }
    census.publish();
    Ok(split)
}

/// The checked call's records as the measuring build sorts them
/// (`gpu_time::barriers`); a global barrier names no resource.
///
/// # Safety
/// [`check`] accepted `groups`.
#[cfg(feature = "telemetry")]
unsafe fn shapes(groups: &[ConsoleGroup]) -> impl Iterator<Item = crate::measure::gpu_time::barriers::Shape> + '_ {
    use crate::measure::gpu_time::barriers::Shape;
    let of = |group: &ConsoleGroup, kind: u32| if group.kind == kind { group.count } else { 0 };
    groups.iter().flat_map(move |group| {
        // SAFETY: the caller's contract; a group of another kind reads nothing.
        let textures = unsafe { items(group.barriers.cast::<ConsoleTexture>(), of(group, GROUP_TEXTURE)) };
        // SAFETY: as above.
        let buffers = unsafe { items(group.barriers.cast::<ConsoleBuffer>(), of(group, GROUP_BUFFER)) };
        let texture = |b: &ConsoleTexture| Shape {
            resource: b.resource as usize,
            sync: b.sync,
            access: b.access,
            layout: b.layout,
            range: b.range,
            flags: b.flags,
        };
        let buffer = |b: &ConsoleBuffer| Shape { resource: b.resource as usize, sync: b.sync, access: b.access, ..Shape::default() };
        textures.iter().map(texture).chain(buffers.iter().map(buffer))
    })
}

/// `D3D12_BARRIER_SYNC_ALL`.
const SYNC_ALL: u32 = 0x1;

/// The shape census of one checked call (telemetry only: plain locals,
/// published once per call; nothing reads them to decide).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Census {
    pub globals: u64,
    pub textures: u64,
    pub buffers: u64,
    pub layout_moves: u64,
    pub layout_common: u64,
    pub sync_all: u64,
    /// `UNDEFINED -> layout` without `DISCARD`: the engine's clears (states
    /// 29/30), whose whole-view clear initialises the texture.
    pub undefined_kept: u64,
}

impl Census {
    #[inline]
    pub(super) fn sync(&mut self, sync: [u32; 2]) {
        self.sync_all += u64::from((sync[0] | sync[1]) & SYNC_ALL != 0);
    }

    #[inline]
    pub(super) fn texture(&mut self, barrier: &ConsoleTexture) {
        self.sync(barrier.sync);
        self.layout_moves += u64::from(barrier.layout[0] != barrier.layout[1]);
        self.undefined_kept += u64::from(
            barrier.layout[0] == LAYOUT_UNDEFINED && barrier.layout[1] != LAYOUT_UNDEFINED && barrier.flags & TEXTURE_FLAG_DISCARD == 0,
        );
        let common = |l: u32| l == LAYOUT_COMMON || l == LAYOUT_CONSOLE_PRESENT;
        self.layout_common += u64::from(common(barrier.layout[0]) || common(barrier.layout[1]));
    }

    fn publish(&self) {
        if self.globals != 0 {
            enginehook_telemetry::count_hot!(super::BARRIER_GLOBALS, self.globals);
        }
        if self.textures != 0 {
            enginehook_telemetry::count_hot!(super::BARRIER_TEXTURES, self.textures);
        }
        if self.buffers != 0 {
            enginehook_telemetry::count_hot!(super::BARRIER_BUFFERS, self.buffers);
        }
        if self.layout_moves != 0 {
            enginehook_telemetry::count_hot!(super::BARRIER_LAYOUT_MOVES, self.layout_moves);
        }
        if self.layout_common != 0 {
            enginehook_telemetry::count_hot!(super::BARRIER_LAYOUT_COMMON, self.layout_common);
        }
        if self.undefined_kept != 0 {
            enginehook_telemetry::count_hot!(super::BARRIER_UNDEFINED_KEPT, self.undefined_kept);
        }
        if self.sync_all != 0 {
            enginehook_telemetry::count_hot!(super::BARRIER_SYNC_ALL, self.sync_all);
        }
    }
}

/// The host form of a texture barrier: layout 31 as `COMMON`.
#[inline]
pub(super) fn host_texture(barrier: &ConsoleTexture) -> ConsoleTexture {
    // `check` accepted both layouts, so each has a row.
    let host = |layout: u32| host_layout(layout).unwrap_or(layout);
    ConsoleTexture { layout: [host(barrier.layout[0]), host(barrier.layout[1])], ..*barrier }
}

/// One host `Barrier` over `groups` (nothing for an empty run).
#[inline]
pub(super) fn emit(list: &ID3D12GraphicsCommandList7, groups: &[ConsoleGroup]) {
    if groups.is_empty() {
        return;
    }
    // SAFETY: `ConsoleGroup` is `D3D12_BARRIER_GROUP`'s layout (asserted above)
    // and every record behind it was checked; the resources are the title's
    // live native resources, borrowed; the list copies the barriers.
    unsafe {
        list.Barrier(std::slice::from_raw_parts(groups.as_ptr().cast::<D3D12_BARRIER_GROUP>(), groups.len()))
    };
    #[cfg(feature = "shader-capture")]
    for group in groups.iter().filter(|g| g.kind == GROUP_TEXTURE && g.count > 0) {
        // SAFETY: as above; the layouts are asserted equal.
        let barriers = unsafe { std::slice::from_raw_parts(group.barriers.cast::<D3D12_TEXTURE_BARRIER>(), group.count as usize) };
        crate::measure::capture::note_barriers(list, barriers);
    }
}

/// One host texture group over `barriers` (nothing for an empty run).
#[inline]
pub(super) fn emit_textures(list: &ID3D12GraphicsCommandList7, barriers: &[ConsoleTexture]) {
    if barriers.is_empty() {
        return;
    }
    let group = ConsoleGroup { kind: GROUP_TEXTURE, count: barriers.len() as u32, barriers: barriers.as_ptr().cast() };
    emit(list, std::slice::from_ref(&group));
}

/// Buffer barriers copied to the stack per host call.
const RING_RUN: usize = 16;

/// One checked buffer group with its ring barriers widened
/// ([`mesh_limit::widened`]), in the title's order.
fn emit_rings(list: &ID3D12GraphicsCommandList7, records: &[ConsoleBuffer]) {
    for run in records.chunks(RING_RUN) {
        let mut host = [run[0]; RING_RUN];
        for (out, barrier) in host.iter_mut().zip(run) {
            *out = host_buffer(barrier);
        }
        emit(list, &[ConsoleGroup { kind: GROUP_BUFFER, count: run.len() as u32, barriers: host.as_ptr().cast() }]);
    }
}

/// The host form of a checked buffer barrier.
#[inline]
pub(super) fn host_buffer(barrier: &ConsoleBuffer) -> ConsoleBuffer {
    if mesh_limit::widens(barrier, true) != Ok(true) {
        return *barrier;
    }
    enginehook_telemetry::count!(mesh_limit::LIMITED_WIDENED);
    mesh_limit::widened(barrier)
}

/// Whether a barrier names a depth target with companions, or a copied one in
/// its UAV layout (its other barriers are the title's own).
#[inline]
fn companion_takes_part(barrier: &ConsoleTexture) -> bool {
    crate::texture::companion::of(barrier.resource)
        .is_some_and(|c| !c.kind.copied() || barrier_companion::touches_uav(barrier.layout))
}

/// Whether a checked texture barrier needs its own record.
#[inline]
fn special(barrier: &ConsoleTexture, split: Split) -> bool {
    (split.present && barrier.layout.contains(&LAYOUT_CONSOLE_PRESENT))
        || (split.companion && companion_takes_part(barrier))
        || (split.readback && crate::texture::readback::of(barrier.resource).is_some())
        || (split.common && crate::texture::common_rest::of(barrier.resource).is_some())
}

/// Records a checked call. Without layout 31, a companion barrier or a ring's: one host
/// `Barrier` on the title's array. With one: the groups before each texture
/// group that names one in one call, that group in runs around each such
/// barrier (31 copied to the stack as `COMMON`; a companion barrier recorded
/// by [`barrier_companion::record`]), and the rest.
///
/// A texture with a readback child is recorded by
/// [`barrier_readback::record`], which names the copy to the console list
/// `owner` and noted for its submission.
///
/// # Safety
/// [`check`] accepted `groups`.
unsafe fn record(list: &ID3D12GraphicsCommandList7, groups: &[ConsoleGroup], split: Split, owner: &ConsoleList) {
    if !split.any() {
        emit(list, groups);
        return;
    }
    let mut run = 0;
    for (at, group) in groups.iter().enumerate() {
        if group.kind == GROUP_BUFFER && split.ring {
            // SAFETY: checked by `check`.
            let records = unsafe { items(group.barriers.cast::<ConsoleBuffer>(), group.count) };
            if records.iter().any(|barrier| mesh_limit::widens(barrier, true) == Ok(true)) {
                emit(list, &groups[run..at]);
                emit_rings(list, records);
                run = at + 1;
            }
            continue;
        }
        if group.kind != GROUP_TEXTURE {
            continue;
        }
        // SAFETY: checked by `check`.
        let records = unsafe { items(group.barriers.cast::<ConsoleTexture>(), group.count) };
        if !records.iter().any(|barrier| special(barrier, split)) {
            continue;
        }
        emit(list, &groups[run..at]);
        let mut start = 0;
        for (index, barrier) in records.iter().enumerate() {
            if special(barrier, split) {
                emit_textures(list, &records[start..index]);
                let readback = crate::texture::readback::of(barrier.resource).filter(|_| split.readback);
                match (crate::texture::companion::of(barrier.resource).filter(|_| split.companion), readback) {
                    (Some(companions), _) if companions.kind.copied() => {
                        emit_textures(list, &[barrier_companion::copied(barrier)]);
                    }
                    (Some(companions), _) => {
                        barrier_companion::record(list, barrier, companions);
                        owner.pass_cmd(super::pass_time::Cmd::Own);
                    }
                    (None, Some((at, child))) => {
                        let (this, generation) = (owner as *const ConsoleList as usize, owner.generation());
                        let direct = owner.kind() == Some(ListKind::Direct);
                        if barrier_readback::record(list, barrier, at, child, this, generation, direct) {
                            owner.readback.note(at);
                            owner.pass_cmd(super::pass_time::Cmd::Own);
                        }
                    }
                    (None, None) => {
                        // `check` accepted the translation of a common rest.
                        let common = crate::texture::common_rest::of(barrier.resource).filter(|_| split.common);
                        let host = common.and_then(|engine| barrier_common::translate(barrier, engine).ok());
                        emit_textures(list, std::slice::from_ref(&host.unwrap_or_else(|| host_texture(barrier))));
                    }
                }
                start = index + 1;
            }
        }
        emit_textures(list, &records[start..]);
        run = at + 1;
    }
    emit(list, &groups[run..]);
}

/// The host list's `ID3D12GraphicsCommandList7`, read once at list creation,
/// when the device reports `EnhancedBarriersSupported`; `None` otherwise (the
/// slot then stops as `enhanced-barriers-unsupported`).
pub(super) fn barrier_list_of(native: &ListHandle) -> Option<ID3D12GraphicsCommandList7> {
    let list = native.raw().cast::<ID3D12GraphicsCommandList7>().ok()?;
    let mut device: Option<ID3D12Device> = None;
    // SAFETY: a live host list answers the device it was created on.
    unsafe { native.raw().GetDevice(&mut device) }.ok()?;
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS12::default();
    // SAFETY: the out struct is the feature's own, sized by `size_of`.
    unsafe {
        device?.CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS12,
            std::ptr::from_mut(&mut options).cast(),
            size_of_val(&options) as u32,
        )
    }
    .ok()?;
    options.EnhancedBarriersSupported.as_bool().then_some(list)
}

/// Diagnostics: after a call that moves a target out of the render-target
/// layout, the target is moved to `COPY_SOURCE`, copied for the probe and
/// moved back to the layout, sync and access its last barrier in the call
/// named ([`crate::present::probe::pass_barriers`]).
#[cfg(feature = "diagnostics")]
fn probe_pass(key: (usize, u64), list: &ID3D12GraphicsCommandList7, groups: &[ConsoleGroup]) {
    use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
    let mut host = Vec::new();
    for group in groups.iter().filter(|g| g.kind == GROUP_TEXTURE) {
        // SAFETY: checked by `check`.
        let records = unsafe { items(group.barriers.cast::<ConsoleTexture>(), group.count) };
        host.extend(records.iter().map(host_texture));
    }
    for [to_copy, back] in crate::present::probe::pass_barriers(&host) {
        emit_textures(list, std::slice::from_ref(&to_copy));
        // SAFETY: the barrier's live native texture, borrowed.
        if let Some(resource) = unsafe { ID3D12Resource::from_raw_borrowed(&to_copy.resource) } {
            crate::present::probe::record_pass(key, list, resource);
        }
        emit_textures(list, std::slice::from_ref(&back));
    }
}

/// Measuring build, sampled frames: after a call that gives one of the
/// title's culling counters an access that ends its writes, the counter is
/// copied to a readback buffer (`gpu_time::cull`) and returned to the sync
/// and access the title's barrier named.
#[cfg(feature = "telemetry")]
pub(super) fn sample_culling(list: &ID3D12GraphicsCommandList7, groups: &[ConsoleGroup]) -> bool {
    use windows::Win32::Graphics::Direct3D12::{ID3D12Resource, D3D12_BARRIER_ACCESS_COPY_SOURCE, D3D12_BARRIER_SYNC_COPY, D3D12_BARRIER_SYNC_SPLIT};
    let copying = (D3D12_BARRIER_SYNC_COPY.0 as u32, D3D12_BARRIER_ACCESS_COPY_SOURCE.0 as u32);
    let mut copied = false;
    for group in groups.iter().filter(|g| g.kind == GROUP_BUFFER) {
        // SAFETY: checked by `check`.
        let records = unsafe { items(group.barriers.cast::<ConsoleBuffer>(), group.count) };
        // A split barrier has not ended the writes yet.
        for barrier in records.iter().filter(|b| b.sync[1] & D3D12_BARRIER_SYNC_SPLIT.0 as u32 == 0) {
            let Some(copy) = crate::measure::gpu_time::cull_on::take(barrier.resource as usize, barrier.access[1]) else { continue };
            // SAFETY: the barrier's live native buffer, borrowed.
            let Some(source) = (unsafe { ID3D12Resource::from_raw_borrowed(&barrier.resource) }) else { continue };
            // The state the host list holds it in: a ring's is widened.
            let barrier = &host_buffer(barrier);
            let (sync, access) = (barrier.sync[1], barrier.access[1]);
            let one = |record: &ConsoleBuffer| {
                emit(list, &[ConsoleGroup { kind: GROUP_BUFFER, count: 1, barriers: std::ptr::from_ref(record).cast() }]);
            };
            one(&ConsoleBuffer { sync: [sync, copying.0], access: [access, copying.1], ..*barrier });
            // SAFETY: an open list; the source holds `bytes` (`take`) and the
            // readback slot is inside its buffer, always a copy destination.
            unsafe { list.CopyBufferRegion(copy.destination, copy.offset, source, 0, copy.bytes) };
            one(&ConsoleBuffer { sync: [copying.0, sync], access: [copying.1, access], ..*barrier });
            copied = true;
        }
    }
    copied
}

/// A refused call: the list is faulted and the run stops with every field.
fn refuse_barrier(this: This, refused: Refused) -> HRESULT {
    fault(this);
    DRAW_REFUSALS.refuse(|| {
        format!(
            "slot={:#x} shape={} group={} index={} type={} sync={:#x}/{:#x} access={:#x}/{:#x} layout={:#x}/{:#x} flags={:#x} range={:?}",
            console_slot::BARRIER_GROUPS,
            refused.shape,
            refused.group,
            refused.index,
            refused.kind,
            refused.sync[0],
            refused.sync[1],
            refused.access[0],
            refused.access[1],
            refused.layout[0],
            refused.layout[1],
            refused.flags,
            refused.range,
        )
    });
    object::E_NOTIMPL
}

/// `Barrier(groupCount, groups)` (`+0x490`): checked once, then one host
/// `Barrier` on the title's array (see the module note). A refusal records
/// nothing of the call. Either list kind.
pub(super) extern "system" fn barrier_groups(this: This, count: u32, groups: *const ConsoleGroup) -> HRESULT {
    if let Err(answer) = recording_any(this) {
        return answer;
    }
    // `recording_any` proved a live list.
    let Some(list) = this_ref(this) else {
        return E_INVALIDARG;
    };
    let Some(host) = list.barriers.as_ref() else {
        return refuse_shape(this, console_slot::BARRIER_GROUPS, "enhanced-barriers-unsupported");
    };
    if count > 0 && groups.is_null() {
        return refuse_shape(this, console_slot::BARRIER_GROUPS, "barrier-groups-null");
    }
    // SAFETY: the SDK prototype names `count` groups, each naming its records.
    let groups = unsafe { items(groups, count) };
    let direct = list.kind() == Some(ListKind::Direct);
    // SAFETY: as above.
    match unsafe { check(groups, direct) } {
        // SAFETY: `check` accepted the call.
        Ok(split) => {
            #[cfg(all(feature = "telemetry", not(feature = "telemetry-full")))]
            // SAFETY: `check` accepted the call.
            list.sort_barriers(unsafe { shapes(groups) });
            #[cfg(feature = "telemetry")]
            // SAFETY: as above.
            unsafe { shapes(groups) }.for_each(|b| crate::machine::memory::target_use::barrier(b.resource, b.layout[0]));
            list.note_unsynced(split.unsynced);
            if split.depth_read {
                // SAFETY: `check` accepted the call, and the same records with a sync added.
                unsafe { barrier_depth_read::corrected(groups, |groups| record(host, groups, split, list)) };
            } else {
                // SAFETY: `check` accepted the call.
                unsafe { record(host, groups, split, list) };
            }
            #[cfg(feature = "telemetry")]
            if direct && crate::measure::gpu_time::cull_on::armed() && sample_culling(host, groups) {
                list.pass_cmd(super::pass_time::Cmd::Own);
            }
            #[cfg(feature = "diagnostics")]
            if direct && crate::present::probe::armed() {
                probe_pass((std::ptr::from_ref(list) as usize, list.generation()), host, groups);
            }
        }
        Err(refused) => return refuse_barrier(this, refused),
    }
    enginehook_telemetry::count_hot!(BARRIER_GROUP_CALLS);
    super::pass_time::cmd(this, super::pass_time::Cmd::Barrier);
    S_OK
}
