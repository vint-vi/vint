//! The device slots that map 1:1 onto one native D3D12 object: `0x70`
//! `CreateDescriptorHeap` (plain heaps and the identity heap), `0x138` `CreateQueryHeap`, `0x148`
//! `CreateCommandSignature` and `0xd8` `CreateCommittedResource` (the query
//! readback buffer).
//!
//! Each slot decodes the engine's descriptor once into a plan (`*_shape`,
//! device-free so a test asserts the refusal by name), creates the native
//! object on the one host device and answers the **native interface pointer**
//! under the IID the engine asked (`IUnknown::QueryInterface` on the native
//! object; the engine's reference is the one the query adds). An unknown shape
//! is a named `STRICT STOP`; nothing is replayed or kept after the call.

use super::*;
use crate::descriptor::console_heap::{self, ConsoleDescriptorHeap, HEAP_IIDS};
use crate::descriptor::heaps::{self, HeapRange};
use crate::descriptor::identity;
use crate::descriptor::immediate::slots::{IMMEDIATE_SAMPLER_BASE, IMMEDIATE_SAMPLER_SLOTS};
use crate::descriptor::targets::{TargetKind, TargetPlan};
use windows::Win32::Graphics::Direct3D12::{
    ID3D12DescriptorHeap, ID3D12QueryHeap, ID3D12Resource, ID3D12RootSignature,
    D3D12_COMMAND_SIGNATURE_DESC, D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
    D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE, D3D12_DESCRIPTOR_HEAP_TYPE,
    D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_TYPE_READBACK,
    D3D12_QUERY_HEAP_DESC, D3D12_QUERY_HEAP_TYPE_OCCLUSION,
    D3D12_QUERY_HEAP_TYPE_PIPELINE_STATISTICS, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER,
    D3D12_RESOURCE_STATE_COPY_DEST, D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};
use windows::core::{Interface, GUID};

/// The engine's IID bytes as the host's `GUID`.
fn to_guid(iid: &Iid) -> GUID {
    GUID::from_values(
        u32::from_le_bytes([iid[0], iid[1], iid[2], iid[3]]),
        u16::from_le_bytes([iid[4], iid[5]]),
        u16::from_le_bytes([iid[6], iid[7]]),
        [iid[8], iid[9], iid[10], iid[11], iid[12], iid[13], iid[14], iid[15]],
    )
}

/// Answers `object` under the engine's `iid` through the native
/// `QueryInterface`, so the engine's one reference is the query's and the
/// local `object` reference drops with the caller. `false` when the native
/// object does not serve the IID (the caller stops by name); `out` is then
/// untouched.
fn answer_native(object: &impl Interface, iid: *const Iid, out: *mut This) -> bool {
    // SAFETY: the callers checked `iid` and `out` non-null before creating
    // the object; `query` writes one new reference to `out` on success.
    let iid = to_guid(unsafe { &*iid });
    unsafe { object.query(&iid, out.cast()) }.is_ok()
}

// --- 0x70 CreateDescriptorHeap ---------------------------------------------

/// The decoded `D3D12_DESCRIPTOR_HEAP_DESC` (`{Type, NumDescriptors, Flags,
/// NodeMask}`, the title's heaps: the placed CBV_SRV_UAV visible, SAMPLER 128
/// visible, SAMPLER 128, RTV 4096, DSV 2048, CBV_SRV_UAV 3128 non-visible).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DescriptorHeapDesc {
    pub heap_type: u32,
    pub count: u32,
    pub flags: u32,
    pub node_mask: u32,
}

const _: () = assert!(std::mem::size_of::<DescriptorHeapDesc>() == 16);

/// The two qwords the engine stores right after the 16-byte desc it passes
/// (`rdx = rsp+0x30`): the requested CPU start at `+0x10`
/// (`mov [rsp+0x40],rbx`) and the byte span `count * increment` at `+0x18`.
/// Read only for the placed shader-visible CBV/SRV/UAV heap, which only that
/// constructor creates; the 3128-entry heaps pass a bare 16-byte desc.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlacedHeapTail {
    pub base: u64,
    pub bytes: u64,
}

/// The one decode of a `0x70` desc.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum HeapPlan {
    /// A plain native heap.
    Plain(D3D12_DESCRIPTOR_HEAP_DESC),
    /// The placed shader-visible CBV/SRV/UAV heap: the identity heap.
    Placed { count: u32 },
    /// An RTV, DSV or CPU sampler heap: engine RAM at the CPU start (the
    /// engine's free-list links), the native heap at the same index.
    Target(TargetKind, D3D12_DESCRIPTOR_HEAP_DESC),
}

/// The plan of `0x70`, or the named refusal.
pub fn descriptor_heap_shape(desc: &DescriptorHeapDesc) -> std::result::Result<HeapPlan, &'static str> {
    if desc.heap_type > 3 {
        return Err("descriptor-heap-type");
    }
    if desc.count == 0 {
        return Err("descriptor-heap-count");
    }
    if desc.flags > D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE.0 as u32 {
        return Err("descriptor-heap-flags");
    }
    if desc.node_mask != 1 {
        return Err("descriptor-heap-node-mask");
    }
    let visible = desc.flags == D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE.0 as u32;
    if visible && desc.heap_type == D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV.0 as u32 {
        return Ok(HeapPlan::Placed { count: desc.count });
    }
    if visible && desc.heap_type > 1 {
        return Err("descriptor-heap-visibility");
    }
    // The visible sampler heap also holds the translated programs' immediate
    // samplers above the title's descriptors (`descriptor::immediate`).
    let immediate = visible && desc.heap_type == 1;
    if immediate && desc.count > IMMEDIATE_SAMPLER_BASE {
        return Err("sampler-heap-immediate-overlap");
    }
    let native = D3D12_DESCRIPTOR_HEAP_DESC {
        Type: D3D12_DESCRIPTOR_HEAP_TYPE(desc.heap_type as i32),
        NumDescriptors: if immediate { IMMEDIATE_SAMPLER_BASE + IMMEDIATE_SAMPLER_SLOTS } else { desc.count },
        Flags: if visible {
            D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE
        } else {
            D3D12_DESCRIPTOR_HEAP_FLAG_NONE
        },
        // The host has one node; the console's node 1 is node 0's mask.
        NodeMask: 0,
    };
    Ok(match TargetKind::of(desc.heap_type) {
        Some(kind) if !visible => HeapPlan::Target(kind, native),
        _ => HeapPlan::Plain(native),
    })
}

/// `CreateDescriptorHeap(desc, iid, out)`: one console heap object per
/// request.
pub(super) extern "system" fn create_descriptor_heap(
    this: This,
    desc: *const DescriptorHeapDesc,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    // A panic must not cross the `extern "system"` face; the body is safe
    // Rust so a test can catch the named stop.
    descriptor_heap_body(this, desc, iid, out)
}

fn refuse_heap(shape: &'static str) -> ! {
    count_refused();
    stop(shape);
}

/// [`create_descriptor_heap`]'s body: decode, create, answer, or stop by name.
///
/// Every heap is answered as a [`ConsoleDescriptorHeap`]: the title reads the
/// start handles by value (see that module), which a native heap pointer
/// cannot answer. The placed heap is the identity heap; a plain heap is one
/// native heap, recorded in the handle model before it is published.
pub(super) fn descriptor_heap_body(
    this: This,
    desc: *const DescriptorHeapDesc,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    let Some(desc_ref) = (unsafe { desc.as_ref() }) else {
        refuse_heap("descriptor-heap-desc");
    };
    let plan = descriptor_heap_shape(desc_ref).unwrap_or_else(|shape| refuse_heap(shape));
    if iid.is_null() || out.is_null() {
        refuse_heap("descriptor-heap-out");
    }
    if !object::is(iid, &HEAP_IIDS) {
        refuse_heap("descriptor-heap-iid");
    }
    let Some(device) = this_ref(this) else {
        refuse_heap("console-device");
    };
    let heap = match plan {
        HeapPlan::Placed { count } => {
            // SAFETY: the placed desc comes only from the engine constructor
            // that stores the two qwords right after the 16-byte desc (type doc).
            let tail = unsafe { desc.add(1).cast::<PlacedHeapTail>().read_unaligned() };
            match identity::create(device.device(), tail.base, tail.bytes, count) {
                Ok(identity) => ConsoleDescriptorHeap::placed(identity.engine_cpu_start(), identity.gpu_start()),
                Err(shape) => refuse_heap(shape),
            }
        }
        HeapPlan::Plain(native) => {
            // SAFETY: `native` is a fully initialised descriptor on the stack.
            let heap: ID3D12DescriptorHeap = match enginehook_telemetry::doing::during(enginehook_telemetry::doing::Doing::DescriptorHeap, || unsafe { device.device().CreateDescriptorHeap(&native) }) {
                Ok(heap) => heap,
                Err(error) => {
                    count_refused();
                    stop_hr(
                        "descriptor-heap-create",
                        &error,
                        &[
                            ("count", native.NumDescriptors.into()),
                            ("heap_type", Value::Hex(native.Type.0 as u64)),
                            ("flags", Value::Hex(native.Flags.0 as u64)),
                        ],
                    );
                }
            };
            let visible = native.Flags == D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE;
            crate::machine::memory::shared_ledger::descriptors(device.device(), &heap, native.Type, native.NumDescriptors, visible);
            // SAFETY: live heap and device; the start handles are valid for
            // the heap's life, the GPU one only on a shader-visible heap.
            let (cpu, gpu, increment) = unsafe {
                (
                    heap.GetCPUDescriptorHandleForHeapStart().ptr,
                    visible
                        .then(|| heap.GetGPUDescriptorHandleForHeapStart().ptr),
                    device.device().GetDescriptorHandleIncrementSize(native.Type),
                )
            };
            let range = HeapRange {
                cpu_start: cpu,
                // The title's count: its handles and table words address only
                // its own descriptors (the native visible sampler heap is larger).
                count: desc_ref.count,
                increment,
                heap_type: native.Type.0 as u32,
                gpu_start: gpu,
                // The registry gives a CPU-only views heap its words.
                words: crate::descriptor::view_word::WordTable::NONE,
            };
            let registry = heaps::register(range).unwrap_or_else(|shape| refuse_heap(shape));
            if range.heap_type == 1 && gpu.is_some() {
                if let Err(shape) = heaps::register_visible_sampler(range, heap.clone()) {
                    refuse_heap(shape);
                }
                // Slots booked by pipelines created before the heap.
                crate::descriptor::immediate::sync();
            }
            ConsoleDescriptorHeap::native(heap, cpu, gpu, registry)
        }
        HeapPlan::Target(kind, native) => target_heap(device.device(), kind, &native),
    };
    if console_heap::hand_out(heap, iid, out) != object::S_OK {
        refuse_heap("descriptor-heap-answer");
    }
    count_applied();
    object::S_OK
}

/// The RTV, DSV or CPU sampler heap of `0x70`: the native heap, the engine RAM block of the
/// same span (the CPU start the engine sees) and the published identity.
fn target_heap(device: &ID3D12Device, kind: TargetKind, native: &D3D12_DESCRIPTOR_HEAP_DESC) -> ConsoleDescriptorHeap {
    // SAFETY: a live device and one of its heap types.
    let increment = unsafe { device.GetDescriptorHandleIncrementSize(native.Type) };
    let plan = TargetPlan::new(native.NumDescriptors, increment).unwrap_or_else(|shape| refuse_heap(shape));
    // SAFETY: `native` is a fully initialised descriptor on the stack.
    let heap: ID3D12DescriptorHeap = match enginehook_telemetry::doing::during(enginehook_telemetry::doing::Doing::DescriptorHeap, || unsafe { device.CreateDescriptorHeap(native) }) {
        Ok(heap) => heap,
        Err(error) => {
            count_refused();
            stop_hr(
                "descriptor-heap-create",
                &error,
                &[
                    ("count", native.NumDescriptors.into()),
                    ("heap_type", Value::Hex(native.Type.0 as u64)),
                ],
            );
        }
    };
    crate::machine::memory::shared_ledger::descriptors(device, &heap, native.Type, native.NumDescriptors, false);
    // SAFETY: a live heap; its CPU start is valid for the heap's life.
    let native_start = unsafe { heap.GetCPUDescriptorHandleForHeapStart().ptr };
    ConsoleDescriptorHeap::target(kind, heap, native_start, plan.increment(), plan.engine_block(), plan.span())
        .unwrap_or_else(|shape| refuse_heap(shape))
}

// --- 0x138 CreateQueryHeap -------------------------------------------------

/// The decoded `D3D12_QUERY_HEAP_DESC` `{Type, Count, NodeMask}`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QueryHeapDesc {
    pub heap_type: u32,
    pub count: u32,
    pub node_mask: u32,
}

/// The query-heap plan of `0x138`. The engine asks heap type 0 with query type
/// 0 (occlusion) or heap type 2 with query type 3 (pipeline statistics): the
/// console enum is the desktop one, so the two types pass through.
pub fn query_heap_shape(desc: &QueryHeapDesc) -> std::result::Result<D3D12_QUERY_HEAP_DESC, &'static str> {
    let heap_type = match desc.heap_type {
        0 => D3D12_QUERY_HEAP_TYPE_OCCLUSION,
        2 => D3D12_QUERY_HEAP_TYPE_PIPELINE_STATISTICS,
        _ => return Err("query-heap-type"),
    };
    if desc.count == 0 {
        return Err("query-heap-count");
    }
    if desc.node_mask > 1 {
        return Err("query-heap-node-mask");
    }
    Ok(D3D12_QUERY_HEAP_DESC {
        Type: heap_type,
        Count: desc.count,
        NodeMask: desc.node_mask,
    })
}

/// `CreateQueryHeap(desc, iid, out)`.
pub(super) extern "system" fn create_query_heap(
    this: This,
    desc: *const QueryHeapDesc,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    // A panic must not cross the `extern "system"` face; the body is safe
    // Rust so a test can catch the named stop.
    query_heap_body(this, desc, iid, out)
}

/// [`create_query_heap`]'s body: decode, create, answer, or stop by name.
pub(super) fn query_heap_body(
    this: This,
    desc: *const QueryHeapDesc,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    let Some(desc) = (unsafe { desc.as_ref() }) else {
        count_refused();
        stop("query-heap-desc");
    };
    let native = match query_heap_shape(desc) {
        Ok(native) => native,
        Err(shape) => {
            count_refused();
            stop(shape);
        }
    };
    if iid.is_null() || out.is_null() {
        count_refused();
        stop("query-heap-out");
    }
    let Some(device) = this_ref(this) else {
        count_refused();
        stop("console-device");
    };
    let mut heap: Option<ID3D12QueryHeap> = None;
    // SAFETY: `native` is initialised and `heap` is a valid out slot.
    if let Err(error) = unsafe { device.device().CreateQueryHeap(&native, &mut heap) } {
        count_refused();
        stop_hr("query-heap-create", &error, &[("this", ptr(this))]);
    }
    let Some(heap) = heap else {
        count_refused();
        stop("query-heap-create");
    };
    // Eight bytes a query, the size of a timestamp.
    crate::machine::memory::shared_ledger::object(crate::machine::memory::shared_ledger::Item::QueryHeaps, &heap, u64::from(native.Count) * 8);
    if !answer_native(&heap, iid, out) {
        count_refused();
        stop("query-heap-iid");
    }
    count_applied();
    object::S_OK
}

// --- 0x148 CreateCommandSignature ------------------------------------------

pub use super::signature::{command_signature_shape, refused_kind, CommandSignatureDesc, ConsoleArgumentDesc};

/// `CreateCommandSignature(desc, root, iid, out)`.
pub(super) extern "system" fn create_command_signature(
    this: This,
    desc: *const CommandSignatureDesc,
    root: This,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    // A panic must not cross the `extern "system"` face; the body is safe
    // Rust so a test can catch the named stop.
    command_signature_body(this, desc, root, iid, out)
}

/// [`create_command_signature`]'s body: decode, create, answer, or stop by name.
pub(super) fn command_signature_body(
    this: This,
    desc: *const CommandSignatureDesc,
    root: This,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    let Some(desc) = (unsafe { desc.as_ref() }) else {
        count_refused();
        stop("command-signature-desc");
    };
    let args = match command_signature_shape(desc) {
        Ok(args) => args,
        Err(shape) => {
            count_refused();
            let kind = refused_kind(desc).map_or(-1, i64::from);
            stop_with(shape, &[("arg_type", Value::I(kind)), ("args", Value::U(u64::from(desc.arg_count)))]);
        }
    };
    if iid.is_null() || out.is_null() {
        count_refused();
        stop("command-signature-out");
    }
    let Some(device) = this_ref(this) else {
        count_refused();
        stop("console-device");
    };
    let host_root: Option<&ID3D12RootSignature> = if root.is_null() {
        None
    } else {
        match RootSignatureObject::from_console_pointer(root as usize as u64) {
            Some(object) => Some(object.host()),
            None => {
                count_refused();
                stop("command-signature-root");
            }
        }
    };
    let mesh = match crate::console::list::indirect_mesh::mesh_signature(&args, desc.byte_stride) {
        Ok(mesh) => mesh,
        Err(shape) => {
            count_refused();
            stop(shape);
        }
    };
    let native = D3D12_COMMAND_SIGNATURE_DESC {
        ByteStride: desc.byte_stride,
        NumArgumentDescs: desc.arg_count,
        pArgumentDescs: args.as_ptr(),
        NodeMask: desc.node_mask,
    };
    let mut signature: Option<windows::Win32::Graphics::Direct3D12::ID3D12CommandSignature> = None;
    // SAFETY: `native` points at the decoded host arguments, live for the
    // call; `signature` is a valid out slot.
    if let Err(error) = unsafe {
        device
            .device()
            .CreateCommandSignature(&native, host_root, &mut signature)
    } {
        count_refused();
        stop_hr(
            "command-signature-create",
            &error,
            &[("this", ptr(this)), ("stride", native.ByteStride.into()), ("args", native.NumArgumentDescs.into())],
        );
    }
    let Some(signature) = signature else {
        count_refused();
        stop("command-signature-create");
    };
    if !answer_native(&signature, iid, out) {
        count_refused();
        stop("command-signature-iid");
    }
    if let Err(shape) = crate::console::list::indirect_mesh::note_signature(signature.as_raw() as usize, mesh) {
        count_refused();
        stop(shape);
    }
    #[cfg(feature = "shader-capture")]
    crate::measure::capture::note_signature(signature.as_raw() as usize, &args, desc.byte_stride);
    #[cfg(feature = "telemetry-full")]
    crate::measure::gpu_time::indirect_groups::note_signature(
        signature.as_raw() as usize,
        matches!(&args[..], [one] if one.Type == windows::Win32::Graphics::Direct3D12::D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH),
    );
    count_applied();
    object::S_OK
}

// --- 0xd8 CreateCommittedResource ------------------------------------------

/// `D3D12_HEAP_PROPERTIES` as the title passes it.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HeapPropsDesc {
    pub heap_type: u32,
    pub cpu_page: u32,
    pub pool: u32,
    pub creation_node: u32,
    pub visible_node: u32,
}

/// The one committed-resource shape this slot creates: the query READBACK buffer (heap props
/// `{3,0,0,1}`, a buffer of `count * stride` bytes, state `COPY_DEST`). The engine owns the
/// returned object (one, made at boot, ended by its own `Release`): it is not in the
/// `ResourceBook`, a recorded exception, and this slot keeps no table of it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadbackBufferPlan {
    /// The buffer width in bytes.
    pub bytes: u64,
}

/// The decode of `0xd8`: any shape other than the readback buffer is
/// `committed-resource-unported`.
pub fn readback_buffer_shape(
    props: &HeapPropsDesc,
    heap_flags: u32,
    desc: &D3D12_RESOURCE_DESC,
    state: u32,
    clear_value: *const c_void,
) -> std::result::Result<ReadbackBufferPlan, &'static str> {
    const REFUSED: &str = "committed-resource-unported";
    if props.heap_type != D3D12_HEAP_TYPE_READBACK.0 as u32
        || props.cpu_page != 0
        || props.pool != 0
        || props.creation_node != 1
        || props.visible_node > 1
        || heap_flags != D3D12_HEAP_FLAG_NONE.0 as u32
        || state != D3D12_RESOURCE_STATE_COPY_DEST.0 as u32
        || !clear_value.is_null()
    {
        return Err(REFUSED);
    }
    if desc.Dimension != D3D12_RESOURCE_DIMENSION_BUFFER
        || desc.Width == 0
        || desc.Height != 1
        || desc.DepthOrArraySize != 1
        || desc.MipLevels != 1
        || desc.Format != DXGI_FORMAT_UNKNOWN
        || desc.SampleDesc.Count != 1
        || desc.SampleDesc.Quality != 0
        || desc.Layout != D3D12_TEXTURE_LAYOUT_ROW_MAJOR
        || desc.Flags.0 != 0
    {
        return Err(REFUSED);
    }
    Ok(ReadbackBufferPlan { bytes: desc.Width })
}

/// `CreateCommittedResource(props, heap_flags, desc, state, clear, iid, out)`:
/// the native READBACK buffer, answered as the native `ID3D12Resource`, which
/// the engine owns ([`ReadbackBufferPlan`]).
// The eight arguments are the console slot's own register layout.
#[allow(clippy::too_many_arguments)]
pub(super) extern "system" fn create_committed_resource(
    this: This,
    props: *const HeapPropsDesc,
    heap_flags: u32,
    desc: *const D3D12_RESOURCE_DESC,
    state: u32,
    clear_value: *const c_void,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    // A panic must not cross the `extern "system"` face; the body is safe
    // Rust so a test can catch the named stop.
    committed_resource_body(this, props, heap_flags, desc, state, clear_value, iid, out)
}

/// [`create_committed_resource`]'s body: decode, create, answer, or stop by name.
#[allow(clippy::too_many_arguments)]
pub(super) fn committed_resource_body(
    this: This,
    props: *const HeapPropsDesc,
    heap_flags: u32,
    desc: *const D3D12_RESOURCE_DESC,
    state: u32,
    clear_value: *const c_void,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    let (Some(props), Some(desc)) = (unsafe { props.as_ref() }, unsafe { desc.as_ref() }) else {
        count_refused();
        stop("committed-resource-unported");
    };
    let plan = match readback_buffer_shape(props, heap_flags, desc, state, clear_value) {
        Ok(plan) => plan,
        Err(shape) => {
            count_refused();
            stop(shape);
        }
    };
    if iid.is_null() || out.is_null() {
        count_refused();
        stop("committed-resource-out");
    }
    let Some(device) = this_ref(this) else {
        count_refused();
        stop("console-device");
    };
    let native_props = windows::Win32::Graphics::Direct3D12::D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_READBACK,
        CreationNodeMask: 1,
        VisibleNodeMask: 1,
        ..Default::default()
    };
    let native_desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: plan.bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let _doing = enginehook_telemetry::doing::enter(enginehook_telemetry::doing::Doing::TitleReadback);
    let mut resource: Option<ID3D12Resource> = None;
    // SAFETY: both descriptors are initialised locals; `resource` is a valid
    // out slot.
    if let Err(error) = enginehook_telemetry::zeroed!(COMMITTED_READBACK, plan.bytes, unsafe {
        device.device().CreateCommittedResource(
            &native_props,
            D3D12_HEAP_FLAG_NONE,
            &native_desc,
            D3D12_RESOURCE_STATE_COPY_DEST,
            None,
            &mut resource,
        )
    }) {
        count_refused();
        stop_hr(
            "committed-resource-create",
            &error,
            &[("this", ptr(this)), ("bytes", plan.bytes.into())],
        );
    }
    let Some(resource) = resource else {
        count_refused();
        stop("committed-resource-create");
    };
    #[cfg(feature = "shader-capture")]
    crate::measure::capture::note_resource(&resource, None, Default::default(), 0);
    #[cfg(feature = "diagnostics")]
    crate::measure::debug_name::set(&resource, format_args!("title readback bytes={}", plan.bytes));
    if !answer_native(&resource, iid, out) {
        count_refused();
        stop("committed-resource-iid");
    }
    crate::machine::memory::memory_detail::made(crate::machine::memory::memory_detail::Origin::TitleReadback, plan.bytes);
    crate::machine::memory::shared_ledger::object(crate::machine::memory::shared_ledger::Item::OtherReadback, &resource, plan.bytes);
    count_applied();
    object::S_OK
}
