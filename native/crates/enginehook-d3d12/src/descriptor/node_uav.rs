//! Device slot `0x238` (`CreatePlacedRawUnorderedAccessViewX`) for engine node
//! data: a buffer UAV whose console address (`+0x28` of the engine's desc,
//! right after the 40-byte D3D12 UAV desc) lies inside the R3..R5 arena
//! becomes a native buffer UAV on the arena buffer, `FirstElement` moved by
//! `(node - R3 base) / element`. The UAV twin of [`super::node_view`],
//! decoded by the same generic node functions and view decode table.
//!
//! An address outside the arena keeps the slot's own refusal
//! (`buffer-uav-by-address`).

use enginehook_telemetry::{count, counters};
use windows::Win32::Graphics::Direct3D12::{D3D12_UNORDERED_ACCESS_VIEW_DESC, ID3D12Device};

use super::node_view::{self, NODE_RANGE, NODE_SHAPE};
use super::{arena, arena_census, view};

counters! {
    pub NODE_UAV_APPLIED = "descriptor/node-uav-applied";
    pub NODE_UAV_REFUSED = "descriptor/node-uav-refused";
    // The applied node UAVs by the engine region of their node (units: view
    // bytes): R4 holds frame pool 5, R5 the CPU-written pools 0..3, R3 persistent
    // nodes, the card memory pool 4 and the instance constants.
    pub NODE_UAV_R3 = "descriptor/node-uav-r3";
    pub NODE_UAV_R4 = "descriptor/node-uav-r4";
    pub NODE_UAV_R5 = "descriptor/node-uav-r5";
    pub NODE_UAV_CARD = "descriptor/node-uav-card";
}

/// The engine's slot-`0x238` view desc: the D3D12 UAV desc, then the node's
/// console address (`mov [r10+28h], r8`, `mov [r8+28h], rdi`).
#[repr(C)]
#[derive(Clone, Copy)]
pub struct NodeUavDesc {
    pub view: D3D12_UNORDERED_ACCESS_VIEW_DESC,
    pub node: u64,
}

const _: () = assert!(std::mem::offset_of!(NodeUavDesc, node) == 0x28);

/// `0x238` for a node: `Ok(false)` when `desc.node` is not inside the
/// registered arena (the slot's own refusal applies), `Ok(true)` once the
/// native UAV is written at `dst`.
pub fn create_node_uav(device: &ID3D12Device, desc: &NodeUavDesc, dst: usize) -> Result<bool, &'static str> {
    let Ok(node) = usize::try_from(desc.node) else {
        return Ok(false);
    };
    if arena::node(node, 1).is_none() {
        return Ok(false);
    }
    let result = (|| {
        let bytes = node_view::view_bytes(&desc.view)?;
        let (_, offset) = arena::node(node, bytes).ok_or(NODE_RANGE)?;
        if enginehook_telemetry::enabled() {
            count_region(arena::region(offset), bytes);
        }
        arena_census::note(arena_census::Kind::Output, offset, bytes);
        // Index 0: the arena buffer slot `0x428` answered (created with the
        // engine's UAV bit, `arena_heap::buffer_desc`).
        let (native, bytes, index) = node_view::native_arm(&desc.view, offset)?;
        let (raw, width) = arena::view_buffer(index).ok_or(NODE_SHAPE)?;
        let raw = raw as *mut core::ffi::c_void;
        let resource = node_view::view_resource(&raw)?;
        view::place_uav(device, (resource, width), native, bytes, dst)
    })();
    match result {
        Ok(()) => enginehook_telemetry::count_hot!(NODE_UAV_APPLIED),
        Err(_) => count!(NODE_UAV_REFUSED),
    }
    result.map(|()| true)
}

/// The per-region counters. The arguments go unread when telemetry is
/// compiled out.
#[allow(unused_variables)]
fn count_region(region: Option<arena::Region>, bytes: u64) {
    match region {
        Some(arena::Region::R3) => enginehook_telemetry::count_hot!(NODE_UAV_R3, bytes),
        Some(arena::Region::R4) => enginehook_telemetry::count_hot!(NODE_UAV_R4, bytes),
        Some(arena::Region::R5) => enginehook_telemetry::count_hot!(NODE_UAV_R5, bytes),
        Some(arena::Region::Card) => enginehook_telemetry::count_hot!(NODE_UAV_CARD, bytes),
        None => {}
    }
}
