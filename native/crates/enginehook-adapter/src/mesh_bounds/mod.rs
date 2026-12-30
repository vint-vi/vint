//! Measuring and diagnostics builds: the most groups each GPU-written mesh
//! record can hold, read where the engine's CPU knows it, handed with the
//! record to the backend's log (`enginehook_d3d12::measure::mesh_groups`).
//!
//! - Ring: the bound its execute's hook takes from the batch
//!   (`indirect_mesh::ring_entry`).
//! - [`mesh_word`] keeps the meshlet count for it. The batch names its
//!   instances: the batch-set object `[batch]` holds them at `+8`, the field
//!   the engine's cull registration copies into the cull descriptor.
//!
//! Nothing here changes what runs: the hooks call the engine's function with
//! its own arguments.

mod install;
#[cfg(test)]
mod tests;

use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_d3d12::measure::mesh_change::Change;
use enginehook_d3d12::measure::mesh_groups::{self, Execute, Producer, UNKNOWN};

pub use install::{audit, install, install_table};

/// Seam of the record bounds.
pub const SEAM: &str = "measure/mesh-bounds";

const SET_INSTANCES: usize = 8;
/// The meshlet count in a drawable mesh's word.
const WORD_MESHLETS: usize = 0x7FFF;

static MESH_WORD: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    /// The meshlets of the mesh this thread draws, until its execute.
    static MESHLETS: Cell<u32> = const { Cell::new(0) };
}

/// Reads a field of the title's memory.
///
/// # Safety
/// `base + offset` is a live, aligned `T`.
unsafe fn field<T: Copy>(base: usize, offset: usize) -> T {
    // SAFETY: by contract.
    unsafe { ((base + offset) as *const T).read_volatile() }
}

fn phase() -> u16 {
    crate::draw_list::index() as u16
}

extern "system" fn mesh_word(word: usize) -> u32 {
    MESHLETS.set((word & WORD_MESHLETS) as u32);
    // SAFETY: `install` stored the verified call's target before it patched
    // the call; the function reads `rcx` only.
    let run = unsafe { std::mem::transmute::<usize, extern "system" fn(usize) -> u32>(MESH_WORD.load(Ordering::Acquire)) };
    run(word)
}

/// A ring execute of a record of at most `bound` groups.
pub(crate) fn ring(bound: u32) {
    mesh_groups::note(Execute { producer: Producer::Ring, phase: phase(), record: 0, bound, change: Change::Unseen });
}

/// The bound of a pool record of `batch`; `meshlets` is 0 when this thread's
/// draw did not ask for a mesh.
///
/// # Safety
/// `batch` is a live batch of the engine.
unsafe fn batch_bound(batch: usize, meshlets: u32) -> u32 {
    if meshlets == 0 {
        return UNKNOWN;
    }
    // SAFETY: by contract; the batch-set object lives with its batch, and the
    // caller has just read its flag byte `+0x88`.
    let instances: u32 = unsafe { field(field::<usize>(batch, 0), SET_INSTANCES) };
    mesh_groups::pool_bound(instances, meshlets)
}

/// A pool execute of `batch` on the record at `address`.
///
/// # Safety
/// `batch` is the live batch the execute call was made with.
pub(crate) unsafe fn pool(address: usize, batch: usize) {
    // SAFETY: by contract.
    let bound = unsafe { batch_bound(batch, MESHLETS.take()) };
    mesh_groups::note(Execute { producer: Producer::Pool, phase: phase(), record: address, bound, change: Change::Unseen });
}

/// A pool execute that does not name its mesh.
pub(crate) fn card(address: usize) {
    mesh_groups::note(Execute { producer: Producer::PoolCard, phase: phase(), record: address, bound: UNKNOWN, change: Change::Unseen });
}
