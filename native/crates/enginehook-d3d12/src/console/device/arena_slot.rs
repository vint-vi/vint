//! Device slots `0x428` (the engine's placed buffer over R3..R5) and `0x230`
//! (placed raw/typed/structured views of node data), answered on the R3..R5
//! arena. Declared from `dispatch.rs`.
//!
//! - The slot creates nothing: it answers that resource under the engine's IID
//!   (one new reference, the engine's). Every other `0x428` shape keeps the
//!   slot's `resource-unported`; the arena shape before the booking is
//!   `regions-arena-order`.
//! - **`0x230`**:
//!   `(device, rdx = resource desc, r8 = view desc + node address at +0x28, r9 = destination)`,
//!   no return value (the callers ignore `rax`). A node inside the arena
//!   becomes a native buffer SRV on the arena buffer ([`node_view`]); any
//!   other address keeps `texture-view-by-address`.
//! - **`0x238`**:
//!   `(device, rdx = resource desc, r8 = UAV desc + node address at +0x28, r9 = destination)`,
//!   no return value (both callers ignore `rax`). A node inside the arena
//!   becomes a native buffer UAV on the arena buffer ([`node_uav`]); any other
//!   address keeps `buffer-uav-by-address`.

use std::ffi::c_void;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
    ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_UNKNOWN;
use windows::core::{GUID, Interface};

use enginehook_contract::refusal::{Value, hex};

use super::super::{count_applied, count_refused, slot, stop, stop_slot, stop_with, this_ref};
use crate::descriptor::node_uav::{self, NodeUavDesc};
use crate::descriptor::node_view::{self, NodeSrvDesc};
use crate::descriptor::arena;
use crate::object::{self, HRESULT, Iid, This};

/// The engine's flags on the arena desc.
pub const ARENA_ENGINE_FLAGS: i32 = 0x0002_0004;
/// The engine's initial-state argument (`r9d`).
pub const ARENA_ENGINE_STATE: u32 = 0xFFFF_FFFF;
/// The IID or out slot of the arena answer is null, or the IID not served.
pub const ARENA_ANSWER: &str = "regions-arena-answer";
/// The arena create arrived before the regions seam booked the buffer.
pub const ARENA_ORDER: &str = "regions-arena-order";

/// Whether the slot-`0x428` call is the engine's arena create the regions
/// plan describes. Device-free.
pub fn is_arena_create(
    plan: &arena::ArenaPlan,
    address: usize,
    desc: &D3D12_RESOURCE_DESC,
    state: u32,
    clear: *const c_void,
) -> bool {
    address == plan.cpu_base
        && desc.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER
        && desc.Alignment == 0
        && desc.Width == plan.engine_bytes
        && desc.Height == 1
        && desc.DepthOrArraySize == 1
        && desc.MipLevels == 1
        && desc.Format == DXGI_FORMAT_UNKNOWN
        && desc.SampleDesc.Count == 1
        && desc.SampleDesc.Quality == 0
        && desc.Layout == D3D12_TEXTURE_LAYOUT_ROW_MAJOR
        && desc.Flags.0 == ARENA_ENGINE_FLAGS
        && state == ARENA_ENGINE_STATE
        && clear.is_null()
}

fn to_guid(iid: &Iid) -> GUID {
    GUID::from_values(
        u32::from_le_bytes([iid[0], iid[1], iid[2], iid[3]]),
        u16::from_le_bytes([iid[4], iid[5]]),
        u16::from_le_bytes([iid[6], iid[7]]),
        [iid[8], iid[9], iid[10], iid[11], iid[12], iid[13], iid[14], iid[15]],
    )
}

/// `CreatePlacedResourceX(address, desc, state, clear, iid, out)`.
// The seven arguments are the console slot's own register layout.
#[allow(clippy::too_many_arguments)]
pub(super) extern "system" fn create_placed_resource_x(
    this: This,
    address: usize,
    desc: *const D3D12_RESOURCE_DESC,
    state: u32,
    clear: *const c_void,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    placed_resource_body(this, address, desc, state, clear, iid, out)
}

/// [`create_placed_resource_x`]'s body in safe Rust.
#[allow(clippy::too_many_arguments)]
pub(super) fn placed_resource_body(
    this: This,
    address: usize,
    desc: *const D3D12_RESOURCE_DESC,
    state: u32,
    clear: *const c_void,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    let plan = arena::plan();
    // SAFETY: the engine's desc on its stack, valid for the call.
    let desc = unsafe { desc.as_ref() };
    let (Some(plan), Some(desc)) = (plan, desc) else {
        count_refused();
        stop_slot(slot::PLACED_RESOURCE_X);
    };
    if !is_arena_create(&plan, address, desc, state, clear) {
        count_refused();
        stop_slot(slot::PLACED_RESOURCE_X);
    }
    if iid.is_null() || out.is_null() {
        count_refused();
        stop(ARENA_ANSWER);
    }
    if this_ref(this).is_none() {
        count_refused();
        stop("console-device");
    }
    let Some(raw) = arena::resource() else {
        count_refused();
        stop(ARENA_ORDER);
    };
    let raw = raw as *mut c_void;
    // SAFETY: the registered pointer is the booked buffer, alive for the
    // process (the book holds it); borrowed, no reference taken here.
    let Some(resource) = (unsafe { ID3D12Resource::from_raw_borrowed(&raw) }) else {
        count_refused();
        stop(ARENA_ORDER);
    };
    // SAFETY: `iid` and `out` checked non-null; `query` writes one new
    // reference to `out` on success: the engine's.
    let guid = to_guid(unsafe { &*iid });
    if unsafe { resource.query(&guid, out.cast()) }.is_err() {
        count_refused();
        stop(ARENA_ANSWER);
    }
    count_applied();
    object::S_OK
}

/// `CreatePlacedRawShaderResourceViewX(resource_desc, view_desc, dst)`.
pub(super) extern "system" fn create_placed_srv_x(
    this: This,
    _resource_desc: *const D3D12_RESOURCE_DESC,
    desc: *const NodeSrvDesc,
    dst: usize,
) {
    placed_srv_body(this, desc, dst);
}

/// [`create_placed_srv_x`]'s body in safe Rust.
pub(super) fn placed_srv_body(this: This, desc: *const NodeSrvDesc, dst: usize) {
    if desc.is_null() {
        count_refused();
        stop_slot(slot::PLACED_SRV_X);
    }
    // SAFETY: the engine's desc on its stack (0x30 bytes), valid for the
    // call; read field by field ([`NodeSrvDesc::read`]).
    let read = || unsafe { NodeSrvDesc::read(desc) };
    let Some(device) = this_ref(this) else {
        count_refused();
        stop("console-device");
    };
    match node_view::create_node_srv(device.device(), &read(), dst) {
        Ok(true) => count_applied(),
        Ok(false) => {
            count_refused();
            stop_slot(slot::PLACED_SRV_X);
        }
        Err(shape) => {
            count_refused();
            // Read again: the desc of the usual way stays in registers.
            stop_node_srv(shape, &read());
        }
    }
}

/// `CreatePlacedRawUnorderedAccessViewX(resource_desc, view_desc, dst)`.
pub(super) extern "system" fn create_placed_uav_x(
    this: This,
    _resource_desc: *const D3D12_RESOURCE_DESC,
    desc: *const NodeUavDesc,
    dst: usize,
) {
    placed_uav_body(this, desc, dst);
}

/// [`create_placed_uav_x`]'s body in safe Rust.
pub(super) fn placed_uav_body(this: This, desc: *const NodeUavDesc, dst: usize) {
    if desc.is_null() {
        count_refused();
        stop_slot(slot::PLACED_UAV_X);
    }
    // SAFETY: the engine's desc on its stack (0x40 bytes), valid for the call.
    let desc = unsafe { desc.read_unaligned() };
    let Some(device) = this_ref(this) else {
        count_refused();
        stop("console-device");
    };
    match node_uav::create_node_uav(device.device(), &desc, dst) {
        Ok(true) => count_applied(),
        Ok(false) => {
            count_refused();
            stop_slot(slot::PLACED_UAV_X);
        }
        Err(shape) => {
            count_refused();
            stop_node_uav(shape, &desc);
        }
    }
}

/// The node's byte offset in the arena buffer; outside of it from R3, or the
/// full address when no arena is registered.
fn node_offset(node: u64) -> u64 {
    let past = || arena::plan().map_or(node, |plan| node.wrapping_sub(plan.cpu_base as u64));
    arena::cpu_offset(node).unwrap_or_else(past)
}

/// The node-SRV stop with every field of the engine's view desc, the node's
/// arena offset and the title call chain (the stop that aborts first prints
/// the backtrace; a second thread's stop carries its own chain here).
#[cold]
#[inline(never)]
#[track_caller]
fn stop_node_srv(shape: &'static str, desc: &NodeSrvDesc) -> ! {
    // SAFETY: a field read of the union's buffer arm; the values are only
    // printed (the shape check already named a non-buffer dimension).
    let buffer = unsafe { desc.view.Anonymous.Buffer };
    let chain = enginehook_seam::stack::title_chain_here(10);
    stop_with(
        shape,
        &[
            ("node", hex(desc.node)),
            ("offset", hex(node_offset(desc.node))),
            ("dimension", hex(desc.view.ViewDimension.0 as u32)),
            ("format", hex(desc.view.Format.0 as u32)),
            ("mapping", hex(desc.view.Shader4ComponentMapping)),
            ("first", Value::U(buffer.FirstElement)),
            ("count", Value::U(u64::from(buffer.NumElements))),
            ("stride", Value::U(u64::from(buffer.StructureByteStride))),
            ("remainder", Value::U(remainder(desc.node, element_of(desc.view.Format.0, buffer.StructureByteStride, buffer.Flags.0)))),
            ("flags", hex(buffer.Flags.0 as u32)),
            ("title_frames", Value::Show(&chain)),
        ],
    )
}

/// The bytes one element covers, for the stop report only: the structured
/// stride, 4 for a raw view, the typed format's size (0 when unknown).
fn element_of(format: i32, stride: u32, flags: i32) -> u64 {
    match (stride, flags & 1) {
        (0, 0) => node_view::element_bytes(format).unwrap_or(0),
        (0, _) => 4,
        (s, _) => u64::from(s),
    }
}

/// The node offset modulo its element (stride, raw word or typed format
/// size): the bytes a native view by element on the arena buffer cannot
/// express (0 when the element is unknown).
fn remainder(node: u64, element: u64) -> u64 {
    match element {
        0 => 0,
        e => node_offset(node) % e,
    }
}

/// The node-UAV stop, the same fields as [`stop_node_srv`].
#[cold]
#[inline(never)]
#[track_caller]
fn stop_node_uav(shape: &'static str, desc: &NodeUavDesc) -> ! {
    // SAFETY: as in `stop_node_srv`.
    let buffer = unsafe { desc.view.Anonymous.Buffer };
    let chain = enginehook_seam::stack::title_chain_here(10);
    stop_with(
        shape,
        &[
            ("node", hex(desc.node)),
            ("offset", hex(node_offset(desc.node))),
            ("dimension", hex(desc.view.ViewDimension.0 as u32)),
            ("format", hex(desc.view.Format.0 as u32)),
            ("first", Value::U(buffer.FirstElement)),
            ("count", Value::U(u64::from(buffer.NumElements))),
            ("stride", Value::U(u64::from(buffer.StructureByteStride))),
            ("remainder", Value::U(remainder(desc.node, element_of(desc.view.Format.0, buffer.StructureByteStride, buffer.Flags.0)))),
            ("counter_offset", Value::U(buffer.CounterOffsetInBytes)),
            ("flags", hex(buffer.Flags.0 as u32)),
            ("title_frames", Value::Show(&chain)),
        ],
    )
}

#[cfg(test)]
#[path = "tests_arena_slot.rs"]
mod tests;
