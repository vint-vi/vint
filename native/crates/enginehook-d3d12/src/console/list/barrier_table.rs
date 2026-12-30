//! The one barrier/state table: every console barrier value the title can
//! pass, and what the host records for it. Shared by the legacy barrier slot
//! (`0xd0`, [`super::work`] and [`super::barrier_states`]), the enhanced
//! barrier groups (`+0x490`, [`super::barrier_groups`]), the depth-UAV
//! companions ([`super::barrier_companion`]) and the readback copies
//! ([`super::barrier_readback`]), so an unknown value is one missing row
//! here, not one stop per path. Pure functions over `u32` words: no state, no
//! allocation, no lookup (a compare or a mask per field).
//!
//! The engine derives every barrier word (sync, access, layout) from one
//! resource state code (`1..=33`, any other code gives a default). It issues
//! nothing for an unchanged state, except state 5
//! (unordered access), which it records as a `UA -> UA` barrier: the UAV
//! ordering barrier. Texture flags are `DISCARD` alone (state 28 before, any
//! state but 29/30 after) or 0. The test `tests_barrier_table` replays every
//! code of the three switches through this table.
//!
//! The enhanced values are the desktop values, bit for bit, except the console `D3D12_BARRIER_LAYOUT_PRESENT` (31), which
//! is the desktop `COMMON` (0). The legacy rows are the DirectX-Specs
//! `D3D12EnhancedBarriers.md` "legacy state to layout" compatibility.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_LAYOUT, D3D12_BARRIER_LAYOUT_COMMON, D3D12_BARRIER_LAYOUT_COPY_DEST,
    D3D12_BARRIER_LAYOUT_COPY_SOURCE, D3D12_BARRIER_LAYOUT_DEPTH_STENCIL_READ,
    D3D12_BARRIER_LAYOUT_DEPTH_STENCIL_WRITE, D3D12_BARRIER_LAYOUT_GENERIC_READ, D3D12_BARRIER_LAYOUT_RENDER_TARGET,
    D3D12_BARRIER_LAYOUT_RESOLVE_DEST, D3D12_BARRIER_LAYOUT_RESOLVE_SOURCE, D3D12_BARRIER_LAYOUT_SHADER_RESOURCE,
    D3D12_BARRIER_LAYOUT_SHADING_RATE_SOURCE, D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS,
};

// ---------------------------------------------------------------- enhanced

/// Every `D3D12_BARRIER_SYNC` bit both SDKs define, same values: `ALL`
/// `0x1` .. `CLEAR_UNORDERED_ACCESS_VIEW` `0x8000`, video and acceleration
/// structure `0x100000` .. `0x1000000`, `SPLIT` `0x80000000`.
pub(super) const SYNC_KNOWN: u32 = 0x0000_FFFF | 0x01F0_0000 | 0x8000_0000;
/// Every `D3D12_BARRIER_ACCESS` bit both SDKs define, same values:
/// `VERTEX_BUFFER` `0x1` .. `VIDEO_ENCODE_WRITE` `0x400000`.
pub(super) const ACCESS_KNOWN: u32 = 0x007F_FFFF;
/// `D3D12_BARRIER_ACCESS_NO_ACCESS`: valid only alone.
pub(super) const ACCESS_NO_ACCESS: u32 = 0x8000_0000;
/// `D3D12_BARRIER_LAYOUT_UNDEFINED`.
pub(super) const LAYOUT_UNDEFINED: u32 = u32::MAX;
/// The last layout both SDKs number alike (`VIDEO_QUEUE_COMMON`).
pub(super) const LAYOUT_LAST_SHARED: u32 = 30;
/// The console's `D3D12_BARRIER_LAYOUT_PRESENT` (desktop: `COMMON`, 0).
pub(super) const LAYOUT_CONSOLE_PRESENT: u32 = 31;
/// `D3D12_BARRIER_LAYOUT_COMMON`.
pub(super) const LAYOUT_COMMON: u32 = 0;
/// `D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS`.
pub(super) const LAYOUT_UA: u32 = D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS.0 as u32;
/// `D3D12_BARRIER_LAYOUT_RENDER_TARGET`.
pub(super) const LAYOUT_RT: u32 = D3D12_BARRIER_LAYOUT_RENDER_TARGET.0 as u32;
/// `D3D12_TEXTURE_BARRIER_FLAG_DISCARD`, the one texture flag.
pub(super) const TEXTURE_FLAG_DISCARD: u32 = 0x1;

/// `D3D12_BARRIER_SYNC_DEPTH_STENCIL`.
pub(super) const SYNC_DEPTH_STENCIL: u32 = 0x20;
/// `D3D12_BARRIER_SYNC_NONE`: goes with [`ACCESS_NO_ACCESS`] alone.
pub(super) const SYNC_NONE: u32 = 0;
/// The syncs that go with every access: `ALL`, and `SPLIT` ("no specific
/// restrictions on access bits").
const SYNC_ANY_ACCESS: u32 = 0x1 | 0x8000_0000;
/// `VERTEX_SHADING`, `COMPUTE_SHADING` and their aggregates `ALL_SHADING` and
/// `NON_PIXEL_SHADING`; `PIXEL_SHADING`; `DRAW`; `RAYTRACING`.
const VS: u32 = 0x8 | 0x1000 | 0x2000;
const CS: u32 = 0x80 | 0x1000 | 0x2000;
const PS: u32 = 0x10 | 0x1000;
const DRAW: u32 = 0x2;
const RAYS: u32 = 0x100 | 0x2000;
/// `EMIT_..._POSTBUILD_INFO`, `BUILD_...`, `COPY_RAYTRACING_ACCELERATION_STRUCTURE`.
const EMIT: u32 = 0x4000;
const BUILD: u32 = 0x0080_0000;
const COPY_AS: u32 = 0x0100_0000;

/// `D3D12EnhancedBarriers.md`, "Access Bits Barrier Sync Compatibility", in
/// the order of the access bits: a side that names the access must name one of
/// these syncs, or one of [`SYNC_ANY_ACCESS`].
const ACCESS_SYNC: [u32; 23] = [
    VS | DRAW,                         // VERTEX_BUFFER
    VS | PS | CS | DRAW,               // CONSTANT_BUFFER
    0x4 | DRAW,                        // INDEX_BUFFER
    0x40 | DRAW,                       // RENDER_TARGET
    VS | PS | CS | DRAW | RAYS | 0x8000 | EMIT, // UNORDERED_ACCESS
    SYNC_DEPTH_STENCIL | DRAW,         // DEPTH_STENCIL_WRITE
    SYNC_DEPTH_STENCIL | DRAW,         // DEPTH_STENCIL_READ
    VS | PS | CS | DRAW | RAYS | BUILD, // SHADER_RESOURCE
    VS | DRAW,                         // STREAM_OUTPUT
    0x800,                             // INDIRECT_ARGUMENT, PREDICATION
    0x200,                             // COPY_DEST
    0x200,                             // COPY_SOURCE
    0x400,                             // RESOLVE_DEST
    0x400,                             // RESOLVE_SOURCE
    CS | RAYS | BUILD | COPY_AS | EMIT, // RAYTRACING_ACCELERATION_STRUCTURE_READ
    CS | RAYS | BUILD | COPY_AS,       // RAYTRACING_ACCELERATION_STRUCTURE_WRITE
    PS,                                // SHADING_RATE_SOURCE
    0x0010_0000,                       // VIDEO_DECODE_READ
    0x0010_0000,                       // VIDEO_DECODE_WRITE
    0x0020_0000,                       // VIDEO_PROCESS_READ
    0x0020_0000,                       // VIDEO_PROCESS_WRITE
    0x0040_0000,                       // VIDEO_ENCODE_READ
    0x0040_0000,                       // VIDEO_ENCODE_WRITE
];
const _: () = assert!(ACCESS_KNOWN == (1 << ACCESS_SYNC.len()) - 1);

/// `D3D12_BARRIER_ACCESS_DEPTH_STENCIL_READ`.
const DEPTH_READ_ACCESS: u32 = 0x40;
/// An access named without one of its syncs.
pub(super) const ACCESS_WITHOUT_SYNC: &str = "barrier-access-without-sync";

/// The access bits of one known side that no sync of it goes with. `COMMON`
/// (0) goes with any sync but `NONE`, `NO_ACCESS` with any; `NONE` goes with
/// `NO_ACCESS` alone.
#[inline]
fn unmatched(sync: u32, access: u32) -> Result<u32, &'static str> {
    if access == ACCESS_NO_ACCESS || sync & SYNC_ANY_ACCESS != 0 {
        return Ok(0);
    }
    if sync == 0 {
        return Err(ACCESS_WITHOUT_SYNC);
    }
    let (mut left, mut out) = (access, 0);
    while left != 0 {
        let bit = left.trailing_zeros();
        if sync & ACCESS_SYNC[bit as usize] == 0 {
            out |= 1 << bit;
        }
        left &= left - 1;
    }
    Ok(out)
}

/// The sync/access pair of one barrier, or the refusal's name. `Ok(true)`: a
/// side reads depth without the sync that goes with it, which
/// [`depth_read_sync`] adds; the engine's state 20 names `DEPTH_STENCIL_READ |
/// SHADER_RESOURCE` with `ALL_SHADING` alone. Any other access without its
/// sync has no such reading and is refused.
#[inline]
pub(super) fn check_sync_access(sync: [u32; 2], access: [u32; 2]) -> Result<bool, &'static str> {
    if (sync[0] | sync[1]) & !SYNC_KNOWN != 0 {
        return Err("barrier-sync-bits");
    }
    for side in access {
        if side & !(ACCESS_KNOWN | ACCESS_NO_ACCESS) != 0 {
            return Err("barrier-access-bits");
        }
        if side & ACCESS_NO_ACCESS != 0 && side != ACCESS_NO_ACCESS {
            return Err("barrier-no-access-mixed");
        }
    }
    match unmatched(sync[0], access[0])? | unmatched(sync[1], access[1])? {
        0 => Ok(false),
        DEPTH_READ_ACCESS => Ok(true),
        _ => Err(ACCESS_WITHOUT_SYNC),
    }
}

/// The sync of one checked side, with `DEPTH_STENCIL` added when it reads
/// depth without a sync that goes with it. The rule reads one side alone, so
/// two barriers that chain in the title's words chain in these.
#[inline]
pub(super) const fn depth_read_sync(sync: u32, access: u32) -> u32 {
    if access & (DEPTH_READ_ACCESS | ACCESS_NO_ACCESS) == DEPTH_READ_ACCESS
        && sync & (SYNC_ANY_ACCESS | SYNC_DEPTH_STENCIL | DRAW) == 0
    {
        sync | SYNC_DEPTH_STENCIL
    } else {
        sync
    }
}

/// The host layout of a console layout: `0..=30` and `UNDEFINED` as they
/// are, 31 (`PRESENT`) as `COMMON`; `None` for any other number (no engine
/// state code produces one).
#[inline]
pub(super) const fn host_layout(layout: u32) -> Option<u32> {
    match layout {
        LAYOUT_CONSOLE_PRESENT => Some(LAYOUT_COMMON),
        LAYOUT_UNDEFINED => Some(LAYOUT_UNDEFINED),
        l if l <= LAYOUT_LAST_SHARED => Some(l),
        _ => None,
    }
}

/// Whether the texture flags have a row (`DISCARD` or none).
#[inline]
pub(super) const fn texture_flags_known(flags: u32) -> bool {
    flags & !TEXTURE_FLAG_DISCARD == 0
}

/// Whether the layout is one the engine writes a texture in (UAV dispatch or
/// render-target clear/draw).
#[inline]
pub(super) const fn is_write(layout: u32) -> bool {
    layout == LAYOUT_UA || layout == LAYOUT_RT
}

// ---------------------------------------------------------------- legacy
//
// Slot `0xd0` reads these through `work::translate_barrier`; until that
// translation is moved onto them, only the tests and `state_layout` use them.

/// The desktop states (`0x1`..`0x2000`, video
/// `0x10000`..`0x800000`, present, acceleration structure, shading rate).
#[cfg_attr(not(test), allow(dead_code))]
pub(super) const STATE_DESKTOP: u32 = 0x0000_3FFF | 0x01FF_0000;

/// `D3D12_RESOURCE_STATE_*` bits the rows below read.
const RENDER_TARGET: u32 = 0x4;
const UNORDERED_ACCESS: u32 = 0x8;
const DEPTH_WRITE: u32 = 0x10;
const DEPTH_READ: u32 = 0x20;
const SHADER_RESOURCE: u32 = 0x40 | 0x80;
const COPY_DEST: u32 = 0x400;
const COPY_SOURCE: u32 = 0x800;
const RESOLVE_DEST: u32 = 0x1000;
const RESOLVE_SOURCE: u32 = 0x2000;
const SHADING_RATE_SOURCE: u32 = 0x0100_0000;
/// The read states `GENERIC_READ` holds (vertex/constant, index, shader
/// resources, indirect argument, copy source).
const GENERIC_READ: u32 = 0x1 | 0x2 | SHADER_RESOURCE | 0x200 | COPY_SOURCE;

/// A desktop state word, or the named refusal for a bit it does not define.
#[inline]
#[cfg_attr(not(test), allow(dead_code))]
pub(super) const fn legacy_state(state: u32) -> Result<u32, &'static str> {
    if state & !STATE_DESKTOP != 0 {
        return Err("barrier-state");
    }
    Ok(state)
}

/// What a legacy transition records on the host.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum LegacyMove {
    /// The desktop states differ: a transition between them.
    Change { before: u32, after: u32 },
    /// The same desktop state, unordered access: the UAV ordering barrier
    /// (the engine's own `UA -> UA` record for an unchanged state 5).
    Uav,
    /// The same desktop state otherwise: nothing (the engine issues no
    /// barrier for an unchanged state).
    Nothing,
}

/// The host form of a legacy transition between two console state words.
#[inline]
#[cfg_attr(not(test), allow(dead_code))]
pub(super) const fn legacy_transition(before: u32, after: u32) -> Result<LegacyMove, &'static str> {
    let before = match legacy_state(before) {
        Ok(state) => state,
        Err(shape) => return Err(shape),
    };
    let after = match legacy_state(after) {
        Ok(state) => state,
        Err(shape) => return Err(shape),
    };
    Ok(if before != after {
        LegacyMove::Change { before, after }
    } else if before & UNORDERED_ACCESS != 0 {
        LegacyMove::Uav
    } else {
        LegacyMove::Nothing
    })
}

/// The texture layout of a legacy desktop state, or the named refusal for a state with no layout.
pub(super) fn state_layout(state: u32) -> Result<D3D12_BARRIER_LAYOUT, &'static str> {
    Ok(match state {
        0 => D3D12_BARRIER_LAYOUT_COMMON,
        RENDER_TARGET => D3D12_BARRIER_LAYOUT_RENDER_TARGET,
        UNORDERED_ACCESS => D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS,
        DEPTH_WRITE => D3D12_BARRIER_LAYOUT_DEPTH_STENCIL_WRITE,
        COPY_DEST => D3D12_BARRIER_LAYOUT_COPY_DEST,
        COPY_SOURCE => D3D12_BARRIER_LAYOUT_COPY_SOURCE,
        RESOLVE_DEST => D3D12_BARRIER_LAYOUT_RESOLVE_DEST,
        RESOLVE_SOURCE => D3D12_BARRIER_LAYOUT_RESOLVE_SOURCE,
        SHADING_RATE_SOURCE => D3D12_BARRIER_LAYOUT_SHADING_RATE_SOURCE,
        s if s & DEPTH_READ != 0 && s & !(DEPTH_READ | SHADER_RESOURCE) == 0 => D3D12_BARRIER_LAYOUT_DEPTH_STENCIL_READ,
        s if s & SHADER_RESOURCE != 0 && s & !SHADER_RESOURCE == 0 => D3D12_BARRIER_LAYOUT_SHADER_RESOURCE,
        s if s & !GENERIC_READ == 0 => D3D12_BARRIER_LAYOUT_GENERIC_READ,
        _ => return Err("barrier-state-layout"),
    })
}
