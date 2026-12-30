//! The guard of the list slots that pass an engine GPU address through to
//! D3D12 unchanged (root SRV/UAV `0x158..0x170`, index buffer `0x178`,
//! vertex buffers `0x180`): an address inside the CPU allocation of the
//! engine's R3..R5 arena (`descriptor::arena::cpu_offset`) is an engine CPU
//! pointer the console could use as a GPU VA (equal CPU and GPU addresses
//! there) and that faults the GPU on PC. Live: DRED page fault at arena CPU
//! base + 0x4ca4000 (R5) at the first
//! 3D frames, consumer unknown. The slot stops by name with the slot, the
//! address, its arena offset and the title chain, before the native call.
//!
//! Cost on the bind path: one atomic load and one compare per address; the
//! report is formatted only on the stop. A diagnostics build also stops at an
//! address in no live booked resource (`va_check`: a look in the thread's last
//! ranges, else in the table). No other build looks: in the measuring build
//! the look cost the recording threads about 0.5 ms a frame and was in every
//! figure taken there.

use super::*;
use crate::descriptor::arena;

/// The stop name.
pub const ARENA_CPU_ADDRESS: &str = "list-gpu-address-arena-cpu";

/// `Some` (the stop's `HRESULT`) when `address` lies in the arena's CPU
/// allocation; the list is then faulted and the run stops.
#[inline]
pub(super) fn arena_cpu(this: This, offset: usize, address: u64) -> Option<HRESULT> {
    if let Some(at) = arena::cpu_offset(address) {
        return Some(refuse_arena_cpu(this, offset, address, at));
    }
    #[cfg(feature = "diagnostics")]
    if address != 0 && !crate::measure::va_check::is_live(address) {
        return refuse_outside_resource(this, offset, "address", |user| crate::measure::va_check::outside(address, user, true));
    }
    None
}

/// The diagnostics build's stop of a slot whose address (or indirect
/// buffer) is in no live booked resource (`va_check`): the list kind and the
/// bound pipeline join the report `find` makes. `None`: logged, not stopped.
#[cfg(feature = "diagnostics")]
#[cold]
#[inline(never)]
pub(super) fn refuse_outside_resource(
    this: This,
    offset: usize,
    what: &str,
    find: impl FnOnce(&str) -> Option<String>,
) -> Option<HRESULT> {
    let kind = this_ref(this).and_then(ConsoleList::kind);
    let pipeline = bound(this).map_or(0, |bound| bound.pipeline_raw());
    let detail = find(&format!("{what} list={kind:?} pipeline={pipeline:#x}"))?;
    Some(refuse_shape(this, offset, &detail))
}

/// [`arena_cpu`] over every bound vertex view.
#[inline]
pub(super) fn arena_cpu_vertex(this: This, views: &[D3D12_VERTEX_BUFFER_VIEW]) -> Option<HRESULT> {
    views
        .iter()
        .find_map(|view| arena_cpu(this, console_slot::IA_SET_VERTEX_BUFFERS, view.BufferLocation))
}

#[cold]
#[inline(never)]
fn refuse_arena_cpu(this: This, offset: usize, address: u64, at: u64) -> HRESULT {
    let frames = enginehook_seam::stack::title_chain_here(10);
    refuse_shape(
        this,
        offset,
        &format!("{ARENA_CPU_ADDRESS} address={address:#x} arena_offset={at:#x} title_frames={frames}"),
    )
}
