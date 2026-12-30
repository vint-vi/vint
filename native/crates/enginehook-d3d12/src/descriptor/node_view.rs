//! Device slot `0x230` for engine node data: a buffer view whose console
//! address (`+0x28` of the engine's desc, right after the 40-byte D3D12 SRV
//! desc) lies inside the R3..R5 arena becomes a native buffer SRV on the arena
//! buffer, `FirstElement` moved by `(node - R3 base) / element`. A typed view
//! whose node is no whole element from the arena base lies on a buffer
//! placed over the same heap 128 KiB or 64 KiB before R3
//! ([`arena::element_start`], [`super::arena_heap::VIEW_BASES`]): a real
//! typed view, no copy.
//!
//! An address outside the arena is not a node: the slot keeps its own refusal
//! (`texture-view-by-address`).

use core::ptr::addr_of;

use enginehook_telemetry::{count, counters};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUFFER_SRV, D3D12_BUFFER_SRV_FLAGS, D3D12_SHADER_RESOURCE_VIEW_DESC, D3D12_SHADER_RESOURCE_VIEW_DESC_0, ID3D12Device, ID3D12Resource,
};
use windows::core::Interface;

pub use super::shape::element_bytes;
use super::shape::{self, BufferDesc, Element, Kind};
use super::{arena, arena_census, view};

counters! {
    pub NODE_SRV_APPLIED = "descriptor/node-srv-applied";
    pub NODE_SRV_REFUSED = "descriptor/node-srv-refused";
}

/// A typed or raw node view whose offset is a whole element from none of the buffers it may be
/// created on: for an SRV the [`super::arena_heap::VIEW_BASES`] buffers, for a UAV the arena
/// buffer alone (a UAV on a lead buffer would write memory the engine's UAV barriers on the
/// arena buffer do not name: unproven). Structured node views take any 4-aligned offset: they
/// are raw views on the host ([`super::view_word::srv_word_at`]). A typed view cannot take that
/// path: translated stages read `buffer_load_format_* idxen` through a typed handle
/// (`dx.op.bufferLoad` by element index), which honours neither the word's stride nor its start
/// remainder, so it must start on a whole element of a real buffer.
pub const NODE_OFFSET: &str = "descriptor-node-offset";
/// A node view (slot `0x230` or `0x238`) that is not a buffer view, or whose
/// buffer is not registered.
pub const NODE_SHAPE: &str = "descriptor-node-shape";
/// A node view that runs past the arena buffer.
pub const NODE_RANGE: &str = "descriptor-node-range";

/// The engine's slot-`0x230` view desc: the D3D12 SRV desc, then the node's
/// console address.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct NodeSrvDesc {
    pub view: D3D12_SHADER_RESOURCE_VIEW_DESC,
    pub node: u64,
}

const _: () = assert!(std::mem::offset_of!(NodeSrvDesc, node) == 0x28);

impl NodeSrvDesc {
    /// The engine's desc at `at`, read field by field: the engine builds it
    /// with one store per field right before the call, and a whole-struct
    /// copy (16-byte loads over those stores) waits for them to reach the
    /// cache instead of taking them from the store buffer. The buffer arm is the only union arm read: a node view
    /// of any other dimension is [`NODE_SHAPE`] before any arm is used, so
    /// the four bytes past the buffer arm (a texture-array view's
    /// `ResourceMinLODClamp`) are not read.
    ///
    /// The count, the stride and the flags are read one by one and stay so (volatile): the title stores four
    /// bytes at +0x18 and eight at +0x1C, and the compiler would make one load of eight at +0x18, which spans the
    /// two stores and waits for both to reach the cache.
    ///
    /// # Safety
    /// `at` points to 0x30 readable bytes, four-aligned.
    #[inline]
    pub unsafe fn read(at: *const NodeSrvDesc) -> NodeSrvDesc {
        // The title's desc stands on its stack, eight-aligned at least.
        // SAFETY: a field of the desc, by the caller's word.
        let word = |at: *const u32| unsafe { at.read_volatile() };
        // SAFETY: inside the 0x30 bytes the caller vouches for; unaligned reads.
        unsafe {
            let view = addr_of!((*at).view);
            let buffer = addr_of!((*view).Anonymous.Buffer);
            NodeSrvDesc {
                view: D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: addr_of!((*view).Format).read_unaligned(),
                    ViewDimension: addr_of!((*view).ViewDimension).read_unaligned(),
                    Shader4ComponentMapping: addr_of!((*view).Shader4ComponentMapping).read_unaligned(),
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Buffer: D3D12_BUFFER_SRV {
                            FirstElement: addr_of!((*buffer).FirstElement).read_unaligned(),
                            NumElements: word(addr_of!((*buffer).NumElements).cast()),
                            StructureByteStride: word(addr_of!((*buffer).StructureByteStride).cast()),
                            Flags: D3D12_BUFFER_SRV_FLAGS(word(addr_of!((*buffer).Flags).cast()) as i32),
                        },
                    },
                },
                node: addr_of!((*at).node).read_unaligned(),
            }
        }
    }
}

/// A node view decoded to the native buffer view it becomes, as scalars:
/// the desc handed to the driver is built once, whole, at the create
/// ([`view::place_srv`], [`view::place_uav`]), never copied and patched.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NativeArm {
    /// The native format ([`BufferDesc::native_format`]).
    pub format: i32,
    pub first: u64,
    pub count: u32,
    pub stride: u32,
    pub flags: i32,
}

/// The element of a node view (SRV or UAV): the buffer arm decoded by the
/// view decode table ([`shape::buffer_element`]); a counter is refused by
/// the descriptor layer's own name (the engine passes none).
#[inline]
fn element<D: BufferDesc>(view: &D) -> Result<Element, &'static str> {
    let arm = view.arm().ok_or(NODE_SHAPE)?;
    if arm.counter != 0 {
        return Err(shape::UAV_COUNTER);
    }
    shape::buffer_element(view.format(), arm.flags, arm.stride)
}

/// The bytes `[node, node + bytes)` the engine's view covers from its node.
#[inline]
pub fn view_bytes<D: BufferDesc>(view: &D) -> Result<u64, &'static str> {
    let element = element(view)?.bytes();
    let arm = view.arm().ok_or(NODE_SHAPE)?;
    arm.first.checked_add(u64::from(arm.count)).and_then(|count| count.checked_mul(element)).ok_or(NODE_RANGE)
}

/// The native view of a node at byte `offset` of the arena buffer: the checked
/// buffer arm ([`BufferDesc::native_format`]), the bytes its start still lies
/// past `FirstElement`, and the index of the [`super::arena_heap::VIEW_BASES`]
/// buffer it is created on. Typed and raw views move `FirstElement` by whole
/// elements (bytes 0) on the first buffer whose start leaves `offset` a whole
/// element ([`arena::element_start`]: the arena buffer for every 16-aligned
/// offset of a 1/2/4/8/16-byte element, the buffer 128 KiB or 64 KiB before R3
/// for a 12-byte element at `4` or `8 mod 12`; UAVs the arena buffer only,
/// [`NODE_OFFSET`]); a structured view keeps its arm and hands the whole
/// `offset` to [`view::place_srv`] / [`view::place_uav`] on the arena buffer,
/// which place it as a raw view at any 4-aligned byte (stride 20 at
/// `8 mod 20`). Device-free.
///
/// Always inlined, for [`create_node_srv`]'s reason.
#[inline(always)]
pub fn native_arm<D: BufferDesc>(view: &D, offset: u64) -> Result<(NativeArm, u64, usize), &'static str> {
    let element = element(view)?;
    let arm = view.arm().ok_or(NODE_SHAPE)?;
    let format = view.native_format(&arm)?;
    let mut native = NativeArm { format, first: arm.first, count: arm.count, stride: arm.stride, flags: arm.flags };
    if let Element::Structured(_) = element {
        return Ok((native, offset, 0));
    }
    let bytes = element.bytes();
    let (index, start) = arena::element_start(offset, bytes).ok_or(NODE_OFFSET)?;
    if index != 0 && D::KIND == Kind::Uav {
        return Err(NODE_OFFSET);
    }
    native.first = arm.first.checked_add(arena::whole(start, bytes)).ok_or(NODE_RANGE)?;
    Ok((native, 0, index))
}

/// [`native_arm`] as the engine's desc with that arm: its format and
/// `FirstElement` replaced, every other field kept (the desc form the
/// tests compare the scalar path with). Device-free.
#[cfg(test)]
pub fn native_desc<D: BufferDesc>(view: &D, offset: u64) -> Result<(D, u64, usize), &'static str> {
    let (arm, bytes, index) = native_arm(view, offset)?;
    let mut native = *view;
    native.set_format(arm.format);
    native.set_first(arm.first);
    Ok((native, bytes, index))
}

/// The arena-view buffer `index` as the native resource it is.
pub(super) fn view_resource<'a>(raw: &'a *mut core::ffi::c_void) -> Result<&'a ID3D12Resource, &'static str> {
    // SAFETY: a buffer of the booked arena host (the book owns it for the
    // process; the arena buffer's reference is also the engine's).
    unsafe { ID3D12Resource::from_raw_borrowed(raw) }.ok_or(NODE_SHAPE)
}

/// [`create_node_srv`] for a node inside the arena.
#[inline(always)]
fn place_node(device: &ID3D12Device, desc: &NodeSrvDesc, node: usize, dst: usize) -> Result<(), &'static str> {
    let bytes = view_bytes(&desc.view)?;
    let (_, offset) = arena::node(node, bytes).ok_or(NODE_RANGE)?;
    arena_census::note(arena_census::Kind::List, offset, bytes);
    let (native, bytes, index) = native_arm(&desc.view, offset)?;
    let (raw, width) = arena::view_buffer(index).ok_or(NODE_SHAPE)?;
    let raw = raw as *mut core::ffi::c_void;
    let resource = view_resource(&raw)?;
    // The range is checked against this buffer's own width
    // (`view_word::buffer_plan`, `descriptor-view-buffer-range`).
    view::place_srv(device, (resource, width), desc.view.Shader4ComponentMapping, native, bytes, dst)
}

/// `0x230` for a node: `Ok(false)` when `desc.node` is not inside the
/// registered arena (the slot's own refusal applies), `Ok(true)` once the
/// native view is written at `dst`.
///
/// Always inlined, with what it calls on the way: the desc then stays in
/// registers and is not read back from memory, where a load of two of its fields would wait for their stores.
#[inline(always)]
pub fn create_node_srv(device: &ID3D12Device, desc: &NodeSrvDesc, dst: usize) -> Result<bool, &'static str> {
    let Ok(node) = usize::try_from(desc.node) else {
        return Ok(false);
    };
    if arena::node(node, 1).is_none() {
        return Ok(false);
    }
    let result = place_node(device, desc, node, dst);
    match result {
        Ok(()) => enginehook_telemetry::count_hot!(NODE_SRV_APPLIED),
        Err(_) => count!(NODE_SRV_REFUSED),
    }
    result.map(|()| true)
}
