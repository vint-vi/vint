//! The UAV companions of a depth-stencil target the engine writes through
//! UAVs (`TextureFlags::uav_companion`).
//!
//! D3D12 has no resource that is both a depth-stencil target and a UAV. The
//! plan books the depth target (DS + SRV) and its companions of the same size
//! and slice count (UAV): an R32_FLOAT one for a D32 depth plane (an
//! R16_UNORM one for a D16 target) and, for a D16S8 console target, an
//! R8_UINT one for the stencil plane, created and dropped together
//! inside one [`HostTexture`](super::HostTexture): one owner, one generation.
//! The engine's plane UAV views land on them (`descriptor::view::create_uav`);
//! its texture barriers that enter and leave the UAV layout move to them, and
//! the one that leaves it copies each companion into its plane once
//! (`console::list::barrier_companion`); a loading pair also copies the planes
//! in at the enter. The copies are device-verified
//! (`texture::tests_companion`, `tests_layout`): R32_FLOAT <-> plane 0 and
//! R8_UINT <-> plane 1 of R32G8X24_TYPELESS, R16_UNORM <-> each slice of an
//! R16_TYPELESS array, no debug-layer message.
//!
//! The console layer sees only the native `ID3D12Resource*` (the engine
//! record's `+0x20`), so the pairs the live textures own are published here
//! for those two seams in an open-addressed table keyed by the target pointer
//! (the light-depth slots alone hold several sets of three
//! D16 targets per size), registered at create and removed in the owner's
//! `Drop` before the resources are freed. A lookup is one counter load while
//! none is live, else a hash and a short probe.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};

use enginehook_contract::plan::UavCompanion;
use enginehook_contract::refusal::Refusal;
use enginehook_telemetry::counters;

use super::ptr_table::PtrTable;

counters! {
    pub COMPANION_REQUESTS = "texture/uav-companion-requests";
    pub COMPANION_APPLIED = "texture/uav-companion-applied";
    pub COMPANION_REFUSED = "texture/uav-companion-refused";
}

/// A companion plan whose shape is not the proven one (2D, one mip, one
/// sample, depth target, the kind's host format, one slice unless the kind
/// takes arrays).
pub const SHAPE: Refusal = Refusal::new("texture-uav-companion-shape");
/// More live companion pairs than the table has indices for
/// (`ptr_table::MAX_KEYS`, 65,536). The title's bound. A pair is removed in
/// its owner's `Drop`, so a long session adds none: a full table is a broken
/// invariant.
pub const FULL: Refusal = Refusal::new("texture-uav-companion-full");

/// `DXGI_FORMAT_R32_FLOAT`: the D32 depth companion's format.
pub const COMPANION_FORMAT: u32 = UavCompanion::DEPTH_FORMAT;
/// `DXGI_FORMAT_R8_UINT`: the stencil companion's format.
pub const STENCIL_FORMAT: u32 = UavCompanion::STENCIL_FORMAT;

/// The companions of one live depth target.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Companions {
    /// The depth-plane companion, null for a copied kind (`Depth16Copied`).
    pub depth: *mut c_void,
    /// The R8_UINT stencil-plane companion, null when the plan has none.
    pub stencil: *mut c_void,
    /// The plan's companion kind (views and barriers read only this).
    pub kind: UavCompanion,
    /// Array slices of the target and of each companion (one mip each).
    pub slices: u32,
}

impl Companions {
    /// The planes the companions stand for (1 or 2).
    pub fn planes(&self) -> u32 {
        if self.stencil.is_null() { 1 } else { 2 }
    }
}

#[derive(Default)]
struct Pair {
    depth: AtomicUsize,
    stencil: AtomicUsize,
    kind: AtomicU32,
    slices: AtomicU32,
}

/// What each live target stands for.
static TARGETS: PtrTable<Pair> = PtrTable::new();

const fn kind_word(kind: UavCompanion) -> u32 {
    match kind {
        UavCompanion::None => 0,
        UavCompanion::Depth => 1,
        UavCompanion::DepthStencil => 2,
        UavCompanion::Depth16 => 3,
        UavCompanion::Depth32 => 4,
        UavCompanion::Depth16Copied => 5,
        UavCompanion::DepthOverwritten => 6,
        UavCompanion::DepthStencilHeld => 7,
        UavCompanion::Depth32Overwritten => 8,
    }
}

const fn word_kind(word: u32) -> UavCompanion {
    match word {
        1 => UavCompanion::Depth,
        2 => UavCompanion::DepthStencil,
        3 => UavCompanion::Depth16,
        4 => UavCompanion::Depth32,
        5 => UavCompanion::Depth16Copied,
        6 => UavCompanion::DepthOverwritten,
        7 => UavCompanion::DepthStencilHeld,
        8 => UavCompanion::Depth32Overwritten,
        _ => UavCompanion::None,
    }
}

/// Publishes `target -> companions`. Refuses when the table is full.
pub(super) fn register(target: usize, depth: usize, stencil: usize, kind: UavCompanion, slices: u32) -> Result<(), Refusal> {
    let publish = |pair: &Pair| {
        pair.depth.store(depth, Ordering::Release);
        pair.stencil.store(stencil, Ordering::Release);
        pair.kind.store(kind_word(kind), Ordering::Release);
        pair.slices.store(slices, Ordering::Release);
    };
    if TARGETS.insert(target, publish) { Ok(()) } else { Err(FULL) }
}

/// Removes `target`'s pair (its owner is being dropped).
pub(super) fn unregister(target: usize) {
    TARGETS.remove(target, |_| ());
}

/// Whether any pair is live (one load: the barrier and view seams' fast exit).
#[inline]
pub fn any() -> bool {
    TARGETS.any()
}

/// The companions of a live depth target, or `None`.
#[inline]
pub fn of(target: *mut c_void) -> Option<Companions> {
    let (_, pair) = TARGETS.find(target as usize)?;
    Some(Companions {
        depth: pair.depth.load(Ordering::Acquire) as *mut c_void,
        stencil: pair.stencil.load(Ordering::Acquire) as *mut c_void,
        kind: word_kind(pair.kind.load(Ordering::Acquire)),
        slices: pair.slices.load(Ordering::Acquire),
    })
}
