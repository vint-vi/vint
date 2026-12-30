//! Small ring records drawn directly: `DispatchMesh(bound, 1, 1)` with the
//! pipeline's limited variant ([`crate::pipeline::LimitedVariant`]), which
//! draws nothing for a group id at or above the record's `x`.
//!
//! # Which records
//!
//! Only the batch-cull ring's: its call site knows the most groups the record
//! can hold (instances x meshlets, `ring_execute`). The plan is taken once,
//! at the execute, from facts known there: the bound is at most
//! [`LIMITED_MOST`] and the bound pipeline has a limited variant. Every other
//! record keeps `ExecuteIndirect`.
//!
//! # The record's access
//!
//! The variant reads `x` as a shader resource in the mesh stage; the title's
//! barrier makes it an indirect argument only. Both accesses are read-only, so
//! the title's one barrier into that state is widened to both, and its later
//! barrier out of it names both as the state before ([`widened`]). The rule
//! looks at one side of one barrier alone (a side that names the indirect
//! argument access), so two barriers that chain in the title's terms chain in
//! the widened ones. No barrier is added.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_ACCESS_INDIRECT_ARGUMENT, D3D12_BARRIER_ACCESS_SHADER_RESOURCE, D3D12_BARRIER_SYNC_ALL, D3D12_BARRIER_SYNC_SPLIT,
    D3D12_BARRIER_SYNC_VERTEX_SHADING,
};

use super::ConsoleBuffer;

/// The most groups a ring record is drawn directly with. Measured
/// (one record, `x` = 1): `ExecuteIndirect` costs
/// 0.485 us whatever the count, the limited dispatch 0.073 at 16 groups,
/// 0.129 at 32, 0.246 at 64 and 0.492 at 128. At 64 it still halves the cost,
/// and with a depth state change before each draw it loses nothing (0.685
/// against 0.693), so the state change need not be known here.
pub const LIMITED_MOST: u32 = 64;

/// Whether a record of at most `bound` groups is small enough. A bound of 0
/// has no direct draw to make.
#[inline]
pub fn small(bound: u32) -> bool {
    bound.wrapping_sub(1) < LIMITED_MOST
}

enginehook_telemetry::counters! {
    // Ring records drawn directly with the limited variant.
    pub LIMITED_DRAWS = "console/list-mesh-limited-draws";
    // Groups those draws launched (units), the empty ones among them.
    pub LIMITED_GROUPS = "console/list-mesh-limited-groups";
    // Pipeline binds a limited draw made itself (the title's bind before it
    // took the base), and base binds after a limited draw.
    pub LIMITED_BINDS = "console/list-mesh-limited-binds";
    pub LIMITED_UNBINDS = "console/list-mesh-limited-unbinds";
    // Ring records left to `ExecuteIndirect`: the bound is over the limit (or
    // 0), or the pipeline has no limited variant.
    pub LIMITED_NOT_BOUND = "console/list-mesh-limited-not-bound";
    pub LIMITED_NOT_VARIANT = "console/list-mesh-limited-not-variant";
    // The title's barrier records widened to the mesh stage's read.
    pub LIMITED_WIDENED = "console/list-mesh-limited-widened";
}

/// The rings the title keeps.
const RINGS: usize = 3;

/// One ring buffer: its native resource and its address.
struct Ring {
    resource: AtomicUsize,
    address: AtomicU64,
}

static RING: [Ring; RINGS] = [const { Ring { resource: AtomicUsize::new(0), address: AtomicU64::new(0) } }; RINGS];

/// A fourth ring: the title creates three, once.
pub const RINGS_FULL: &str = "indirect-mesh-rings-full";
/// A limited draw on a buffer that is no registered ring.
pub const RING_UNKNOWN: &str = "indirect-mesh-ring-unregistered";
/// A split barrier on a ring: its two halves would have to name one widened
/// state on two lists; the title issues none.
pub const RING_SPLIT: &str = "indirect-mesh-ring-split-barrier";
/// A ring moved into or out of argument access on a compute list, which has
/// no mesh stage to name.
pub const RING_COMPUTE: &str = "indirect-mesh-ring-compute-barrier";

/// Registers a ring buffer at its creation, before the title's first barrier
/// on it.
pub fn register_ring(resource: usize, address: u64) -> Result<(), &'static str> {
    for ring in &RING {
        match ring.resource.load(Ordering::Acquire) {
            at if at == resource => {
                ring.address.store(address, Ordering::Release);
                return Ok(());
            }
            0 => {
                ring.address.store(address, Ordering::Release);
                if ring.resource.compare_exchange(0, resource, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                    return Ok(());
                }
            }
            _ => {}
        }
    }
    Err(RINGS_FULL)
}

/// The address of the ring `resource`, or `None` for another buffer.
#[inline]
pub(super) fn ring_address(resource: usize) -> Option<u64> {
    let ring = RING.iter().find(|ring| ring.resource.load(Ordering::Acquire) == resource)?;
    (resource != 0).then(|| ring.address.load(Ordering::Acquire))
}

const ARGUMENT: u32 = D3D12_BARRIER_ACCESS_INDIRECT_ARGUMENT.0 as u32;
const RESOURCE: u32 = D3D12_BARRIER_ACCESS_SHADER_RESOURCE.0 as u32;
const SYNC_ALL: u32 = D3D12_BARRIER_SYNC_ALL.0 as u32;
const SYNC_SPLIT: u32 = D3D12_BARRIER_SYNC_SPLIT.0 as u32;
/// The sync scope of a mesh stage's shader reads.
const SYNC_MESH: u32 = D3D12_BARRIER_SYNC_VERTEX_SHADING.0 as u32;

/// Whether `barrier` moves a ring into or out of argument access, or the
/// refusal of a form that cannot be widened. `direct`: on a direct list.
#[inline]
pub(super) fn widens(barrier: &ConsoleBuffer, direct: bool) -> Result<bool, &'static str> {
    if (barrier.access[0] | barrier.access[1]) & ARGUMENT == 0 || ring_address(barrier.resource as usize).is_none() {
        return Ok(false);
    }
    if (barrier.sync[0] | barrier.sync[1]) & SYNC_SPLIT != 0 {
        return Err(RING_SPLIT);
    }
    if !direct {
        return Err(RING_COMPUTE);
    }
    Ok(true)
}

/// `barrier` with each side that names argument access naming the mesh
/// stage's read too. Only for a barrier [`widens`] accepted.
#[inline]
pub(super) fn widened(barrier: &ConsoleBuffer) -> ConsoleBuffer {
    let mut out = *barrier;
    for side in 0..2 {
        if out.access[side] & ARGUMENT != 0 {
            out.access[side] |= RESOURCE;
            if out.sync[side] & SYNC_ALL == 0 {
                out.sync[side] |= SYNC_MESH;
            }
        }
    }
    out
}

/// Forgets every ring (tests).
#[cfg(test)]
pub(super) fn forget_rings() {
    for ring in &RING {
        ring.resource.store(0, Ordering::Release);
    }
}
