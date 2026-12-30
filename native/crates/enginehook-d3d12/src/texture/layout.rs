//! The one barrier model on title textures: enhanced layouts only.
//!
//! A title texture is created in the layout the engine's own barriers start
//! it from (`TexturePlan::layout`, the engine's state code at create) with
//! `CreatePlacedResource2`, so it never has a legacy state. Every barrier on it
//! is an `ID3D12GraphicsCommandList7::Barrier`: the title's (slot `0x490`,
//! and slot `0xd0` translated per barrier), the uploader's copy bracket and
//! the first-use discard. Legacy `ResourceBarrier` stays on buffers and on the
//! lane's own swap-chain images, which no enhanced barrier names.
//!
//! The access/sync pairs here are the ones the debug layer accepts with no
//! message on a placed texture (`tests_layout`): `UNDEFINED` before takes
//! `SYNC_NONE` / `ACCESS_NO_ACCESS`; any other layout `SYNC_ALL` /
//! `ACCESS_COMMON` (every access the layout admits).

use std::mem::ManuallyDrop;

use enginehook_contract::plan::{InitialLayout, Purpose, TexturePlan};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_ACCESS, D3D12_BARRIER_ACCESS_COMMON, D3D12_BARRIER_ACCESS_COPY_DEST,
    D3D12_BARRIER_ACCESS_NO_ACCESS, D3D12_BARRIER_TYPE_GLOBAL, D3D12_GLOBAL_BARRIER, D3D12_BARRIER_GROUP, D3D12_BARRIER_GROUP_0, D3D12_BARRIER_LAYOUT,
    D3D12_BARRIER_LAYOUT_COMMON, D3D12_BARRIER_LAYOUT_COPY_DEST, D3D12_BARRIER_LAYOUT_COPY_SOURCE,
    D3D12_BARRIER_LAYOUT_DEPTH_STENCIL_WRITE,
    D3D12_BARRIER_LAYOUT_RENDER_TARGET, D3D12_BARRIER_LAYOUT_SHADER_RESOURCE, D3D12_BARRIER_LAYOUT_UNDEFINED,
    D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS, D3D12_BARRIER_SUBRESOURCE_RANGE, D3D12_BARRIER_SYNC,
    D3D12_BARRIER_SYNC_ALL, D3D12_BARRIER_SYNC_COPY, D3D12_BARRIER_SYNC_NONE, D3D12_BARRIER_TYPE_TEXTURE,
    D3D12_TEXTURE_BARRIER, D3D12_TEXTURE_BARRIER_FLAGS, D3D12_TEXTURE_BARRIER_FLAG_DISCARD,
    D3D12_TEXTURE_BARRIER_FLAG_NONE, ID3D12GraphicsCommandList7, ID3D12Resource,
};

/// The host layout a plan's texture is created in: the engine's initial
/// layout, except a depth target with a UAV companion whose engine layout is
/// `UNORDERED_ACCESS`: the host depth target has no UAV, and the companion
/// barriers hold it in `COPY_DEST` while the UAV work runs on the companion
/// (`console::list::barrier_companion`); and a texture the CPU rewrites for
/// its whole life (`Purpose::Upload`), which rests in `COMMON` so that no copy
/// moves a layout under a list that reads it ([`super::common_rest`]).
pub fn host_layout(plan: &TexturePlan) -> D3D12_BARRIER_LAYOUT {
    if matches!(plan.purpose, Purpose::Upload { .. }) {
        return D3D12_BARRIER_LAYOUT_COMMON;
    }
    match plan.layout {
        InitialLayout::UnorderedAccess if plan.flags.uav_companion.any() => D3D12_BARRIER_LAYOUT_COPY_DEST,
        engine => named(engine),
    }
}

/// The enhanced layout an engine layout names (its barrier layout switch).
pub const fn named(layout: InitialLayout) -> D3D12_BARRIER_LAYOUT {
    match layout {
        InitialLayout::Common => D3D12_BARRIER_LAYOUT_COMMON,
        InitialLayout::ShaderResource => D3D12_BARRIER_LAYOUT_SHADER_RESOURCE,
        InitialLayout::RenderTarget => D3D12_BARRIER_LAYOUT_RENDER_TARGET,
        InitialLayout::DepthStencilWrite => D3D12_BARRIER_LAYOUT_DEPTH_STENCIL_WRITE,
        InitialLayout::UnorderedAccess => D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS,
    }
}

/// The layout the UAV companion is created in: `UNORDERED_ACCESS` when the
/// engine starts the depth target there (its first barrier leaves the UAV
/// layout from the companion), `COPY_SOURCE` for a companion that holds the
/// content between two uses (`UavCompanion::held`: its enter barrier starts
/// there, as after a leave), else `COMMON` (the enter starts from `UNDEFINED`).
pub fn companion_layout(plan: &TexturePlan) -> D3D12_BARRIER_LAYOUT {
    if plan.layout == InitialLayout::UnorderedAccess {
        D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS
    } else if plan.flags.uav_companion.held() {
        D3D12_BARRIER_LAYOUT_COPY_SOURCE
    } else {
        D3D12_BARRIER_LAYOUT_COMMON
    }
}

/// Whether the host layout needs a resource flag the plan does not set
/// (`texture-initial-layout-flags`): a render target layout without
/// `ALLOW_RENDER_TARGET`, a depth layout without `ALLOW_DEPTH_STENCIL`, an
/// unordered-access layout without `ALLOW_UNORDERED_ACCESS`, a shader-resource
/// layout on a texture that denies shader resources.
pub fn layout_unsupported(plan: &TexturePlan, layout: D3D12_BARRIER_LAYOUT) -> bool {
    let f = &plan.flags;
    match layout {
        D3D12_BARRIER_LAYOUT_RENDER_TARGET => !f.render_target,
        D3D12_BARRIER_LAYOUT_DEPTH_STENCIL_WRITE => !f.depth_stencil,
        D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS => !f.unordered_access,
        D3D12_BARRIER_LAYOUT_SHADER_RESOURCE => f.deny_shader_resource,
        _ => false,
    }
}

/// The write layout a placed GPU-written texture is initialised in: the
/// render-target or depth layout, else (a UAV-only texture) the
/// unordered-access one. UAV textures are compressed too, and a placed range
/// may be reused memory.
pub fn write_layout(plan: &TexturePlan) -> Option<D3D12_BARRIER_LAYOUT> {
    if plan.flags.render_target {
        Some(D3D12_BARRIER_LAYOUT_RENDER_TARGET)
    } else if plan.flags.depth_stencil {
        Some(D3D12_BARRIER_LAYOUT_DEPTH_STENCIL_WRITE)
    } else if plan.flags.unordered_access {
        Some(D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS)
    } else {
        None
    }
}

/// Every subresource.
pub const ALL: D3D12_BARRIER_SUBRESOURCE_RANGE =
    D3D12_BARRIER_SUBRESOURCE_RANGE { IndexOrFirstMipLevel: u32::MAX, NumMipLevels: 0, FirstArraySlice: 0, NumArraySlices: 0, FirstPlane: 0, NumPlanes: 0 };

/// One subresource index.
pub const fn one(subresource: u32) -> D3D12_BARRIER_SUBRESOURCE_RANGE {
    D3D12_BARRIER_SUBRESOURCE_RANGE { IndexOrFirstMipLevel: subresource, NumMipLevels: 0, FirstArraySlice: 0, NumArraySlices: 0, FirstPlane: 0, NumPlanes: 0 }
}

/// The sync and access of one side of a barrier in `layout` (module note).
#[inline]
fn side(layout: D3D12_BARRIER_LAYOUT) -> (D3D12_BARRIER_SYNC, D3D12_BARRIER_ACCESS) {
    if layout == D3D12_BARRIER_LAYOUT_UNDEFINED {
        (D3D12_BARRIER_SYNC_NONE, D3D12_BARRIER_ACCESS_NO_ACCESS)
    } else {
        (D3D12_BARRIER_SYNC_ALL, D3D12_BARRIER_ACCESS_COMMON)
    }
}

/// A texture barrier `before -> after` on `range` of `resource`, borrowed (no
/// reference: the caller holds `resource` for the synchronous `Barrier`).
pub fn barrier(
    resource: &ID3D12Resource,
    before: D3D12_BARRIER_LAYOUT,
    after: D3D12_BARRIER_LAYOUT,
    range: D3D12_BARRIER_SUBRESOURCE_RANGE,
    flags: D3D12_TEXTURE_BARRIER_FLAGS,
) -> D3D12_TEXTURE_BARRIER {
    let (sync_before, access_before) = side(before);
    let (sync_after, access_after) = side(after);
    D3D12_TEXTURE_BARRIER {
        SyncBefore: sync_before,
        SyncAfter: sync_after,
        AccessBefore: access_before,
        AccessAfter: access_after,
        LayoutBefore: before,
        LayoutAfter: after,
        // SAFETY: `Option<ID3D12Resource>` is one nullable interface pointer;
        // the copy takes no reference and `ManuallyDrop` never releases one.
        pResource: unsafe { std::mem::transmute_copy::<ID3D12Resource, ManuallyDrop<Option<ID3D12Resource>>>(resource) },
        Subresources: range,
        Flags: flags,
    }
}

/// The layout the uploader's copy into (or out of) a texture resting in
/// `rest` runs in: `COMMON` stays `COMMON` (it admits `COPY_DEST` and
/// `COPY_SOURCE` access, so the copy changes no layout and needs no ordering
/// with engine lists that read other subresources, or the same one, on other
/// queues); any other resting
/// layout copies in `copy` (`COPY_DEST` or `COPY_SOURCE`).
#[inline]
pub fn copy_layout(rest: D3D12_BARRIER_LAYOUT, copy: D3D12_BARRIER_LAYOUT) -> D3D12_BARRIER_LAYOUT {
    if rest == D3D12_BARRIER_LAYOUT_COMMON { D3D12_BARRIER_LAYOUT_COMMON } else { copy }
}

/// Whether a texture's uploads (and read-outs) record on the copy queue:
/// it rests in `COMMON` and no engine queue writes it
/// (`HostTexture::engine_written`: its layout at the copy is always
/// `COMMON`), so a copy list touches it with no layout transition. The
/// CPU-written volume that keeps a UAV bind has its metadata initialised by
/// its create-time discard, which the direct queue runs before the
/// texture's first copy. Anything else keeps the direct queue.
#[inline]
pub fn copy_queue_texture(rest: D3D12_BARRIER_LAYOUT, engine_written: bool) -> crate::resource::upload::Engine {
    use crate::resource::upload::Engine;
    if rest == D3D12_BARRIER_LAYOUT_COMMON && !engine_written { Engine::Copy } else { Engine::Direct }
}

/// Records one global barrier group. Never on a copy queue's list: other projects
/// saw AMD's copy engine hang there.
#[inline]
pub fn record_global(list: &ID3D12GraphicsCommandList7, barrier: &D3D12_GLOBAL_BARRIER) {
    let group = D3D12_BARRIER_GROUP {
        Type: D3D12_BARRIER_TYPE_GLOBAL,
        NumBarriers: 1,
        Anonymous: D3D12_BARRIER_GROUP_0 { pGlobalBarriers: barrier },
    };
    // SAFETY: an open list; the barrier is copied before returning.
    unsafe { list.Barrier(std::slice::from_ref(&group)) };
}

/// The uploader's barrier into its copy layout `copy` (`COPY_DEST`, or
/// `COMMON` for a texture resting there, [`copy_layout`]): from `UNDEFINED`
/// with `DISCARD` before the texture's first content (the copy is its content,
/// and the flag initialises the compression metadata), else from `rest`.
pub fn to_copy(
    resource: &ID3D12Resource,
    rest: Option<D3D12_BARRIER_LAYOUT>,
    copy: D3D12_BARRIER_LAYOUT,
    range: D3D12_BARRIER_SUBRESOURCE_RANGE,
) -> D3D12_TEXTURE_BARRIER {
    let (before, flags) = match rest {
        Some(rest) => (rest, D3D12_TEXTURE_BARRIER_FLAG_NONE),
        None => (D3D12_BARRIER_LAYOUT_UNDEFINED, D3D12_TEXTURE_BARRIER_FLAG_DISCARD),
    };
    D3D12_TEXTURE_BARRIER {
        SyncAfter: D3D12_BARRIER_SYNC_COPY,
        AccessAfter: D3D12_BARRIER_ACCESS_COPY_DEST,
        ..barrier(resource, before, copy, range, flags)
    }
}

/// The uploader's barrier back from its copy layout `copy` to `rest`.
pub fn from_copy(
    resource: &ID3D12Resource,
    copy: D3D12_BARRIER_LAYOUT,
    rest: D3D12_BARRIER_LAYOUT,
    range: D3D12_BARRIER_SUBRESOURCE_RANGE,
) -> D3D12_TEXTURE_BARRIER {
    D3D12_TEXTURE_BARRIER {
        SyncBefore: D3D12_BARRIER_SYNC_COPY,
        AccessBefore: D3D12_BARRIER_ACCESS_COPY_DEST,
        ..barrier(resource, copy, rest, range, D3D12_TEXTURE_BARRIER_FLAG_NONE)
    }
}

/// The first-use initialisation of a placed GPU-written texture created in `rest`: a
/// discard barrier `UNDEFINED -> write` (metadata initialisation, no content
/// claim, no zero fill), then `write -> rest` when they differ. Answers the
/// barriers and how many are used; each is its own `Barrier` call (the second
/// orders after the first).
pub fn first_use(resource: &ID3D12Resource, write: D3D12_BARRIER_LAYOUT, rest: D3D12_BARRIER_LAYOUT) -> ([D3D12_TEXTURE_BARRIER; 2], usize) {
    let discard = barrier(resource, D3D12_BARRIER_LAYOUT_UNDEFINED, write, ALL, D3D12_TEXTURE_BARRIER_FLAG_DISCARD);
    let settle = barrier(resource, write, rest, ALL, D3D12_TEXTURE_BARRIER_FLAG_NONE);
    ([discard, settle], if write == rest { 1 } else { 2 })
}

/// Records `barriers` as one texture group (nothing for none).
#[inline]
pub fn record(list: &ID3D12GraphicsCommandList7, barriers: &[D3D12_TEXTURE_BARRIER]) {
    if barriers.is_empty() {
        return;
    }
    let group = D3D12_BARRIER_GROUP {
        Type: D3D12_BARRIER_TYPE_TEXTURE,
        NumBarriers: barriers.len() as u32,
        Anonymous: D3D12_BARRIER_GROUP_0 { pTextureBarriers: barriers.as_ptr() },
    };
    // SAFETY: an open list; the barriers borrow live resources and the list
    // copies them before returning.
    unsafe { list.Barrier(std::slice::from_ref(&group)) };
}

/// Test-only: the bracket that reads `resource` (in `rest`) as a copy source
/// and returns it.
#[cfg(test)]
pub(crate) fn read_bracket(resource: &ID3D12Resource, rest: D3D12_BARRIER_LAYOUT) -> [D3D12_TEXTURE_BARRIER; 2] {
    use windows::Win32::Graphics::Direct3D12::D3D12_BARRIER_LAYOUT_COPY_SOURCE as SOURCE;
    [
        barrier(resource, rest, SOURCE, ALL, D3D12_TEXTURE_BARRIER_FLAG_NONE),
        barrier(resource, SOURCE, rest, ALL, D3D12_TEXTURE_BARRIER_FLAG_NONE),
    ]
}
