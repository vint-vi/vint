//! The console device: the object the title's device is, with the console
//! table in front of the one native `ID3D12Device` the app already created.
//!
//! `0x48` creates the title's console allocator ([`crate::console::allocator`], type 0 direct, type 2 compute) over one
//! host allocator, and `0x248`'s list records into that allocator. `0x80` creates the host root signature from the
//! versioned blob, `0x2b0` creates the graphics pipeline from the console stream and `0x1f0` the compute pipeline, each
//! publishing the engine-visible object. `0x248` makes the frame lists (desc flags 2: one per allocator, sealed at
//! creation and re-executed every frame) and the pool lists (flags 6: many lists on one allocator the title releases;
//! native `CreateCommandList1`, closed, allocator bound at the list's `Reset`; any other flags value is `list-flags`).
//! `0x70` (plain heaps), `0x138`, `0x148` and `0xd8` (the query readback buffer) answer native objects ([`native`]).
//! `0x70` answers a console heap object over each native heap (the placed shader-visible CBV/SRV/UAV heap is the identity
//! heap), `0x88` and `0xc0` write native descriptors ([`crate::descriptor::write`]). `0x188` (the one driver hint
//! `(0x11F, 1)`) is a counted no-op `S_OK`; `0x1c8`/`0x218` (console pipeline-cache blobs) decline with `E_NOTIMPL`,
//! which the title's own branch turns into the `0x2b0`/`0x1f0` create (`dispatch/declined_slot.rs`); `0x238` answers
//! arena node UAVs (`descriptor/node_uav.rs`). The slots still unported (`0x50`, `0x58`, `0xb0`, `0xb8`, `0xe0`, `0xe8`
//! and `0x3f8` have no reachable call site; `0x190`, `0x1b8`, `0x1e8`, `0x250`, `0x270`, `0x328`, `0x360`, `0x3b8`,
//! `0x420`, and the off-arena shapes of `0x230`, `0x238` and `0x428`) each stop by name with the shape they miss. `0x78`
//! answers the native descriptor increment (32 for CBV/SRV/UAV, else `descriptor-increment`); `0xc8` answers the console
//! image size of a texture description ([`layout`]); `0xd0` answers the title's node-1 `GetCustomHeapProperties` probes
//! (heap types 1/2/3) with the host device's own answer; `0x120` answers the console fence object ([`console_fence`]);
//! `0x278` (flip schedule) and `0x280` (flip wait) are ported; `0x288` answers the documented statistics failure.
//!
//! # The contract
//!
//! - **Result**: the title's device object is this console table. The live
//!   return of the app's `create/device` seam (`native_device`, on the applied
//!   answer) answers exactly this object, so the engine's device calls reach
//!   this table and never the old host's device. The one direct queue it
//!   creates (`0x40`) is the console queue over the app's one native direct
//!   queue, the four compute queues it creates (`0x180`) are real native
//!   COMPUTE queues, and every direct list it creates (`0x248`) is a native
//!   [`ConsoleList`] the console queue executes.
//! - **Decision**: `create/device` (the seam answers this object), device slot `0x40` (the queue descriptor's documented
//!   `Type`, `Priority`, `Flags` and `NodeMask`), device slot `0x48`, device slot `0x180` (the compute descriptor's
//!   `Type=2`, `Flags=0` and one of the four measured pipe/queue selectors) and device slot `0x248` (the list
//!   descriptor's documented `Type` and the allocator argument the title created at `0x48`). The kind comes from that one
//!   field and nothing else. Every list this slot creates is registered with the one console queue, which holds the
//!   bounded live set. Lists are reopened only by the title's own decision: a pool list's `ResetX` (list slot `0x458`)
//!   onto the engine's own allocator; the five frame lists are sealed by the title's creation `Close` and never reopened.
//!   Slot `0x78` answers the engine's own descriptor record width, and slot `0x120` answers the title's console fence
//!   over one native `ID3D12Fence`.
//! - **Object**: one console device: a `#[repr(C)]` [`ConsoleDevice`] over the
//!   [`Object`] base, carrying the one native device and the addresses of the
//!   five console queue boxes it owns (one direct, four async compute). No
//!   second device, no second direct queue and no fence.
//! - **Allocation**: the device box `create` makes, held by the app's host
//!   owner (`create/device`) with one reference; each `QueryInterface` answer
//!   adds one. The direct queue box is made once, here, and the four compute
//!   queue boxes are made at `0x180`, one native COMPUTE queue each; every box
//!   owns one reference that this device drops with its own box, through the
//!   last release. Each allocator at `0x48` is one console
//!   allocator box with the create's one reference, the title's. This device
//!   knows it by its address while it lives and holds no reference
//!   ([`crate::console::allocator_registry`]).
//! - **Completion**: the queue wrapper owns the close, the execute and the
//!   submission proof. The frame flip's completion is the process
//!   [`FlipEvent`] the present arms on the composed frame's fence value and
//!   with its frame pipeline token; the `0x280` flip wait waits that same event
//!   and proves that token, not a timer. The `0x288`
//!   statistics request has no completion to invent: the engine's post-call
//!   branch tolerates the documented failure.
//! - **Retirement**: COM refcount only; slot `0x10` is the boxed release
//!   through [`release_device`], which frees the box on its final release. A
//!   created list whose answer the caller refuses drops the queue registry's
//!   reference and then the installer's, so its native list goes with it; the
//!   allocator is the title's and is not released by that drop. The queue drops
//!   each registered list's reference with its own box; the title's `ResetX`
//!   is the one reset of a live list. The title releases its
//!   allocator itself (vtable `+0x10`), which frees it.
//! - **Failure**: every unported shape is a named `STRICT STOP`, never an
//!   HRESULT the engine's `int 3` turns into a half-built device:
//!   `device-iid`, `queue-desc`, `queue-kind`, `queue-priority`, `queue-flags`,
//!   `queue-node-mask`, `queue-iid`, `queue-x-desc`, `queue-x-kind`,
//!   `queue-x-flags`, `queue-x-pipe`, `queue-x-iid`, `queue-x-count`,
//!   `queue-x-create`, `queue-x-fence`, `queue-x-answer`,
//!   `allocator-type`, `allocator-iid`,
//!   `allocator-out`, `allocator-create`, `console-list-allocator`,
//!   `console-list-allocator-kind`, `list-kind`,
//!   `list-desc`, `list-iid`, `list-answer`, `heap-properties-out`,
//!   `heap-properties-node`, `heap-properties-type`, plus the slot names below.
//!   The process stops; it never continues into a half-built queue.
//! - **Counter**: `slot_stats` (test builds) and the telemetry slot counters cover every device slot this table installs,
//!   including `0x00` QueryInterface and `0x10` Release: `requests = applied +
//!   refused`, with `installed_slots()` naming the domain. No slot is answered
//!   softly and none is skipped; [`unproven_submissions`](crate::console::queue::unproven_submissions)
//!   is the queue's own reader for a batch that executed without a proof.
//! - **Frame events**: `0x278(2)` registers the process [`FlipEvent`]; `0x280(2, INFINITE)` waits it and then asks the
//!   event to prove the caller's **frame pipeline token** (a `D3D12XBOX_FRAME_PIPELINE_TOKEN`, not a fence value): the
//!   token's own entry in the event's bounded map must exist and must be the submission the event's stored frame fence
//!   has reached. The engine asks a lagged history token, so the proof is per token. A token with no arm, one already
//!   consumed or one a ring wrap evicted is `flip-token-unproven`; a frame still in flight is `flip-token-pending`; both
//!   are named stops, never a success with the caller's value. Event `0` (the frame origin) is a counted no-op for the
//!   schedule and the **producer** of the frame token for the wait (`flip-token-unsubmitted` until the present records
//!   its host submission). `0x270` pacing is `frame-interval-unported` (the output/swap chain is the present lane's);
//!   `0x288` is the expected decline `frame-statistics-declined`, never a zero-filled success.

use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use windows::Win32::Graphics::Direct3D12::{
    ID3D12Device, D3D12_COMMAND_LIST_TYPE_COMPUTE,
    D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_QUEUE_DESC, D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_TYPE,
};
use windows::Win32::Graphics::Dxgi::DXGI_ERROR_UNSUPPORTED;

use crate::console::fence as console_fence;
use crate::console::pipeline_stream;
use crate::console::list::{self, ConsoleList, ListKind};
use crate::console::allocator as console_allocator;
use crate::console::queue::{self as console_queue, ConsoleQueue, EngineClocks, FrameOrder};
use crate::error::{Error, Result, Step};
use enginehook_contract::refusal::{hresult, Value};
use crate::object::{self, Iid, Object, Table, This, HRESULT};
use crate::pipeline::{
    PipelineObject, RootSignature, RootSignatureObject,
    RootSignaturePlan, ShaderStage,
};
use crate::queue::{ComputeQueue, DirectQueue};

pub const DEVICE_IID: Iid = object::guid(
    0x5405c344,
    0xd457,
    0x444e,
    [0xb4, 0xdd, 0x23, 0x66, 0xe4, 0x5a, 0xee, 0x39],
);

/// The interfaces this object serves: the console device only. The IID gate is
/// [`object::is`], which serves `IUnknown` above these.
pub const DEVICE_IIDS: [Iid; 1] = [DEVICE_IID];

pub const ROOT_SIGNATURE_IID: Iid = object::guid(
    0xc54a6b66,
    0x72df,
    0x4ee8,
    [0x8b, 0xe5, 0xa9, 0x46, 0xa1, 0x42, 0x92, 0x14],
);

pub const PIPELINE_IID: Iid = object::guid(
    0x765a30f3,
    0xf624,
    0x4c6f,
    [0xa8, 0x28, 0xac, 0xe9, 0x48, 0x62, 0x24, 0x45],
);

pub const ALLOCATOR_IID: Iid = object::guid(
    0x6102dee4,
    0xaf59,
    0x4b09,
    [0xb9, 0x99, 0xb4, 0x4d, 0x73, 0xf0, 0x9b, 0x24],
);

/// The object's table length: the console device's own table inside the object
/// base's 160-entry table.
const DEVICE_SLOTS: usize = object::console_slots::DEVICE;

/// The device's byte offsets.
pub mod slot {
    /// `IUnknown::Release`.
    pub const RELEASE: usize = 0x10;
    /// `CreateCommandQueue(desc, iid, out)`: the one direct queue.
    pub const QUEUE_CREATE: usize = 0x40;
    /// `CreateCommandAllocator(type, iid, out)`.
    pub const ALLOCATOR_CREATE: usize = 0x48;
    /// `CreateGraphicsPipelineState(desc, iid, out)`.
    pub const PIPELINE_GRAPHICS: usize = 0x50;
    /// `CreateComputePipelineState(desc, iid, out)`.
    pub const PIPELINE_COMPUTE: usize = 0x58;
    /// `CreateDescriptorHeap(desc, iid, out)`.
    pub const DESCRIPTOR_HEAP: usize = 0x70;
    /// `GetDescriptorHandleIncrementSize(heap_type)`.
    pub const INCREMENT_SIZE: usize = 0x78;
    /// `CreateRootSignature(node_mask, blob, size, iid, out)`.
    pub const ROOT_SIGNATURE_CREATE: usize = 0x80;
    /// `CreateConstantBufferView(desc, handle)`.
    pub const CONSTANT_BUFFER_VIEW: usize = 0x88;
    /// `CreateShaderResourceView(...)`.
    pub const SHADER_RESOURCE_VIEW: usize = 0x90;
    /// `CreateUnorderedAccessView(...)`.
    pub const UNORDERED_ACCESS_VIEW: usize = 0x98;
    /// `CreateRenderTargetView(...)`.
    pub const RENDER_TARGET_VIEW: usize = 0xa0;
    /// `CreateDepthStencilView(...)`.
    pub const DEPTH_STENCIL_VIEW: usize = 0xa8;
    /// `CreateSampler(...)`.
    pub const SAMPLER: usize = 0xb0;
    /// `CopyDescriptors(...)`.
    pub const COPY_DESCRIPTORS: usize = 0xb8;
    /// `CopyDescriptorsSimple(...)`.
    pub const COPY_DESCRIPTORS_SIMPLE: usize = 0xc0;
    /// `GetResourceAllocationInfo(...)`.
    pub const RESOURCE_ALLOCATION_INFO: usize = 0xc8;
    /// `GetCustomHeapProperties(node_mask, heap_type)`.
    pub const HEAP_PROPERTIES: usize = 0xd0;
    /// `CreateCommittedResource(...)`.
    pub const COMMITTED_RESOURCE: usize = 0xd8;
    /// `CreateHeap(desc, iid, out)`.
    pub const HEAP: usize = 0xe0;
    /// `CreatePlacedResource(...)`.
    pub const PLACED_RESOURCE: usize = 0xe8;
    /// `CreateFence(initial, flags, iid, out)`.
    pub const FENCE_CREATE: usize = 0x120;
    /// `CreateQueryHeap(desc, iid, out)`.
    pub const QUERY_HEAP: usize = 0x138;
    /// `CreateCommandSignature(desc, root, iid, out)`.
    pub const SIGNATURE_CREATE: usize = 0x148;
    /// `CreateCommandQueueX(desc, iid, out)`: the four async COMPUTE queues.
    pub const QUEUE_CREATE_X: usize = 0x180;
    /// `SetDriverHintX(feature, value)`.
    pub const DRIVER_HINT_X: usize = 0x188;
    /// Crash-dump callback registration.
    pub const DEVICE_LOST_REGISTER: usize = 0x190;
    /// `CreateDerivedGraphicsPipelineStateX(base, count, descs, iid, out)`.
    pub const DERIVED_GRAPHICS: usize = 0x1b8;
    /// The graphics PSO the title asks for from its cache record.
    pub const CACHED_GRAPHICS: usize = 0x1c8;
    /// Sampler create (desc with a float border colour at `+0x44`; inferred).
    pub const SAMPLER_X: usize = 0x1e8;
    /// `CreateComputePipelineStateX(desc, 0, null, iid, out)`.
    pub const COMPUTE_PIPELINE_X: usize = 0x1f0;
    /// The compute PSO the title asks for from its cache record.
    pub const CACHED_COMPUTE: usize = 0x218;
    /// `CreatePlacedRawShaderResourceViewX(...)`.
    pub const PLACED_SRV_X: usize = 0x230;
    /// `CreatePlacedRawUnorderedAccessViewX(...)`.
    pub const PLACED_UAV_X: usize = 0x238;
    /// `CreateCommandListX(desc, allocator, initial, iid, out)`.
    pub const LIST_CREATE_X: usize = 0x248;
    pub const REGISTRATION_X: usize = 0x250;
    /// `SetFrameIntervalX(...)`.
    pub const FRAME_INTERVAL: usize = 0x270;
    /// `ScheduleFrameEventX(...)`.
    pub const FRAME_EVENT_SCHEDULE: usize = 0x278;
    /// `WaitFrameEventX(...)`.
    pub const FRAME_EVENT_WAIT: usize = 0x280;
    /// `GetFrameStatisticsX(out)`.
    pub const FRAME_STATISTICS: usize = 0x288;
    /// `CreatePipelineState` (console stream form).
    pub const PIPELINE_STREAM: usize = 0x2b0;
    /// `CreateStateObject` (ray tracing).
    pub const STATE_OBJECT: usize = 0x328;
    /// Resource layout / allocation info (console).
    pub const RESOURCE_LAYOUT_X: usize = 0x360;
    /// Crash-dump write (callback of `0x190`).
    pub const CRASH_DUMP_WRITE: usize = 0x3b8;
    /// Device suspend / crash request.
    pub const DEVICE_SUSPEND: usize = 0x420;
    /// The title's committed-resource slot.
    pub const COMMITTED_RESOURCE_X: usize = 0x3f8;
    /// The title's placed-at-VA resource slot.
    pub const PLACED_RESOURCE_X: usize = 0x428;
}

// Every constant reproduces the notes' offset and fits the table.
const _: () = assert!(slot::RELEASE == 0x10);
const _: () = assert!(slot::QUEUE_CREATE == 0x40);
const _: () = assert!(slot::ALLOCATOR_CREATE == 0x48);
const _: () = assert!(slot::DESCRIPTOR_HEAP == 0x70);
const _: () = assert!(slot::INCREMENT_SIZE == 0x78);
const _: () = assert!(slot::ROOT_SIGNATURE_CREATE == 0x80);
const _: () = assert!(slot::CONSTANT_BUFFER_VIEW == 0x88);
const _: () = assert!(slot::SAMPLER == 0xb0);
const _: () = assert!(slot::HEAP_PROPERTIES == 0xd0);
const _: () = assert!(slot::FENCE_CREATE == 0x120);
const _: () = assert!(slot::QUERY_HEAP == 0x138);
const _: () = assert!(slot::SIGNATURE_CREATE == 0x148);
const _: () = assert!(slot::QUEUE_CREATE_X == 0x180);
const _: () = assert!(slot::DRIVER_HINT_X == 0x188);
const _: () = assert!(slot::DERIVED_GRAPHICS == 0x1b8);
const _: () = assert!(slot::CACHED_GRAPHICS == 0x1c8);
const _: () = assert!(slot::COMPUTE_PIPELINE_X == 0x1f0);
const _: () = assert!(slot::CACHED_COMPUTE == 0x218);
const _: () = assert!(slot::PLACED_SRV_X == 0x230);
const _: () = assert!(slot::PLACED_UAV_X == 0x238);
const _: () = assert!(slot::LIST_CREATE_X == 0x248);
const _: () = assert!(slot::FRAME_INTERVAL == 0x270);
const _: () = assert!(slot::FRAME_EVENT_SCHEDULE == 0x278);
const _: () = assert!(slot::FRAME_EVENT_WAIT == 0x280);
const _: () = assert!(slot::FRAME_STATISTICS == 0x288);
const _: () = assert!(slot::PIPELINE_STREAM == 0x2b0);
const _: () = assert!(slot::COMMITTED_RESOURCE_X == 0x3f8);
const _: () = assert!(slot::PLACED_RESOURCE_X == 0x428);
const _: () = assert!(slot::PLACED_RESOURCE_X / 8 < DEVICE_SLOTS);
const _: () = assert!(slot::DEVICE_LOST_REGISTER == 0x190);
const _: () = assert!(slot::SAMPLER_X == 0x1e8);
const _: () = assert!(slot::REGISTRATION_X == 0x250);
const _: () = assert!(slot::STATE_OBJECT == 0x328);
const _: () = assert!(slot::RESOURCE_LAYOUT_X == 0x360);
const _: () = assert!(slot::CRASH_DUMP_WRITE == 0x3b8);
const _: () = assert!(slot::DEVICE_SUSPEND == 0x420);

/// The table index of the byte `offset`.
const fn at(offset: usize) -> usize {
    offset / 8
}

/// A shape this object does not port: the central named stop.
#[cold]
#[inline(never)]
#[track_caller]
fn stop(shape: &'static str) -> ! {
    stop_with(shape, &[])
}

/// [`stop`] with the context that explains it. The line is written and
/// flushed; a test reads it through `catch_unwind`, the product aborts.
#[cold]
#[inline(never)]
#[track_caller]
fn stop_with(shape: &'static str, fields: &[enginehook_contract::refusal::Field<'_>]) -> ! {
    enginehook_contract::refusal::stop_with(
        "console/device",
        enginehook_contract::refusal::Refusal::new(shape),
        fields,
    )
}

/// A pointer shown in hex.
fn ptr<T>(p: *const T) -> Value<'static> {
    Value::Hex(p as usize as u64)
}

/// Stops with the name `error` carries ([`table::shape_of`]) and the host's
/// own answer (`hr`, or the error's text) plus the call site's `extra` fields.
#[cold]
#[inline(never)]
#[track_caller]
fn stop_error(error: &Error, extra: &[enginehook_contract::refusal::Field<'_>]) -> ! {
    stop_cause(table::shape_of(error), error, extra)
}

/// [`stop_error`] under the name `shape` the call site fixes.
#[cold]
#[inline(never)]
#[track_caller]
fn stop_cause(
    shape: &'static str,
    error: &Error,
    extra: &[enginehook_contract::refusal::Field<'_>],
) -> ! {
    let shown: &dyn std::fmt::Display = error;
    let mut fields = vec![("step", Value::Name(error.step().name()))];
    match error {
        Error::Hr { code, .. } => fields.push(("hr", hresult(code.0))),
        _ => fields.push(("detail", Value::Show(shown))),
    }
    fields.extend_from_slice(extra);
    stop_with(shape, &fields)
}

/// Stops with `shape` and the host's `HRESULT` from a `windows` call, plus
/// the call site's `extra` fields.
#[cold]
#[inline(never)]
#[track_caller]
fn stop_hr(
    shape: &'static str,
    error: &windows::core::Error,
    extra: &[enginehook_contract::refusal::Field<'_>],
) -> ! {
    let mut fields = vec![("hr", hresult(error.code().0))];
    fields.extend_from_slice(extra);
    stop_with(shape, &fields)
}

/// `list_type` is the one field the kind is read from.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandListDesc {
    /// `Type`: `0` direct, `2` compute, on the title's two descriptors.
    pub list_type: u32,
    /// `Flags`: `2` (`DISABLE_AUTOMATIC_KICKOFFS`) on both descriptors.
    pub flags: u32,
    /// `NodeMask`: `1` on both descriptors.
    pub node_mask: u32,
    /// `ResourceBarrierBatchSize`: `0` on both descriptors.
    pub barrier_batch_size: u32,
}

const _: () = assert!(std::mem::size_of::<CommandListDesc>() == 16);
const _: () = assert!(std::mem::offset_of!(CommandListDesc, list_type) == 0);
const _: () = assert!(std::mem::offset_of!(CommandListDesc, flags) == 4);
const _: () = assert!(std::mem::offset_of!(CommandListDesc, node_mask) == 8);
const _: () = assert!(std::mem::offset_of!(CommandListDesc, barrier_batch_size) == 12);

/// The console device object the title holds.
///
/// The head is the [`Object`] base, the native device at `+0x10`, and the
/// engine's **flag byte** at `+0x18`. Everything after that is native state the
/// title never reads.
///
/// `+0x18` is not a pointer: eleven engine sites do `cmp byte [device+0x18],0`
/// and choose between a raw 32-byte console descriptor write (0) and a device
/// call (nonzero): slot `0x88` `CreateConstantBufferView` or slot `0xc0`
/// `CopyDescriptorsSimple`. The PC device answers **1**, so every gated
/// descriptor reaches a native call; the raw GFX10 bytes are never written. The
/// queue box is at `+0x20`, where the engine reads nothing.
#[repr(C)]
pub struct ConsoleDevice {
    object: Object,
    /// The one native device, the same COM object the app's host opened.
    device: ID3D12Device,
    /// `+0x18`: the engine's descriptor-mode byte. Always 1 (see the struct doc).
    flag: u8,
    /// Padding, so the native queue pointer starts at `+0x20`.
    _flag_pad: [u8; 7],
    /// The one console queue box's address. The box holds one reference this
    /// device owns and drops with its own box.
    queue: usize,
    /// The four async compute queue boxes the title made at slot `0x180`, each
    /// with one reference this device owns and drops with its own box.
    compute: Mutex<Vec<usize>>,
    /// The live command allocators slot `0x48` published. A list create matches
    /// its allocator argument here; one of another device is a named refusal.
    allocators: Arc<crate::console::allocator_registry::Registry>,
    /// The engine queues' clocks the adapter's queue order made: the direct
    /// queue and every compute order this device makes join them.
    clocks: Arc<EngineClocks>,
    /// The one GPU memory allocator (the book's backend's): the data blocks
    /// of the command allocators slot `0x48` makes are placed by it.
    memory: Arc<crate::resource::alloc::Allocator>,
    /// The native command allocators those record on.
    natives: console_allocator::Natives,
}

// The object base must be the box's first field: `release_boxed` forms the box
// from the header's address.
const _: () = assert!(std::mem::offset_of!(ConsoleDevice, object) == 0);
// The head the engine reads: the descriptor-mode byte at `+0x18` (`cmp
// [device+0x18],0` at the eleven sites) and nothing else. The native queue pointer is past it.
const _: () = assert!(std::mem::offset_of!(ConsoleDevice, device) == 0x10);
const _: () = assert!(std::mem::offset_of!(ConsoleDevice, flag) == 0x18);
const _: () = assert!(std::mem::offset_of!(ConsoleDevice, queue) == 0x20);

impl Drop for ConsoleDevice {
    fn drop(&mut self) {
        // The queue boxes may be the title's alone or this device's alone, so
        // the drop is the last release: a count-only release would leak the
        // box and the native queue it holds.
        drop_owned_queue(self.queue as This);
        let compute = self
            .compute
            .get_mut()
            .unwrap_or_else(PoisonError::into_inner);
        for queue in compute.drain(..) {
            drop_owned_queue(queue as This);
        }
    }
}

impl ConsoleDevice {
    /// The one native device the console lists are created on.
    pub fn device(&self) -> &ID3D12Device {
        &self.device
    }

    /// The one console queue box, with its reference owned by this device.
    fn queue_object(&self) -> This {
        self.queue as This
    }

    /// The one console queue, by the box this device owns.
    fn queue_ref(&self) -> &ConsoleQueue {
        // SAFETY: `create` published one live box and this device holds the
        // reference that keeps it alive for this device's lifetime.
        unsafe { &*(self.queue as *const ConsoleQueue) }
    }
}

/// The last release of a console list this slot created and then did not hand
/// out: the installer's one reference.
///
/// It must be the boxed release. The counting [`object::release`] answers the
/// count but never drops the box, so the console list, its native list and its
/// allocator would all leak; the boxed release frees exactly the one box, and
/// its `Drop` releases the native list and allocator with it.
fn drop_created_list(list: This) -> u32 {
    object::release_boxed::<ConsoleList>(list)
}

/// The last release of the one console queue box this device owns.
fn drop_owned_queue(queue: This) -> u32 {
    object::release_boxed::<ConsoleQueue>(queue)
}

mod table;
pub use table::*;
mod native;
pub use native::*;
mod signature;
mod dispatch;
pub use dispatch::*;
mod stream;
pub use stream::COUNTERS as PSO_CREATE_COUNTERS;
mod pipeline_probe;
mod cable_raster;
use stream::*;
mod heap;
pub use heap::*;
mod frame;
pub use frame::COUNTERS as FRAME_COUNTERS;
pub use frame::*;
mod layout;
pub use layout::COUNTERS as LAYOUT_COUNTERS;
pub use layout::*;
/// The documented fields of the compute descriptor B.4 reads.
#[repr(C)]
#[derive(Clone, Copy)]
struct ComputeDesc {
    root_signature: This,
    bytecode: *const u8,
    bytecode_len: u64,
    node_mask: u32,
    _pad: u32,
    cached_pso: *const u8,
    cached_pso_len: u64,
    flags: u32,
    _tail: u32,
}

const _: () = assert!(std::mem::offset_of!(ComputeDesc, node_mask) == 0x18);
const _: () = assert!(std::mem::offset_of!(ComputeDesc, cached_pso) == 0x20);
const _: () = assert!(std::mem::offset_of!(ComputeDesc, flags) == 0x30);

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_frame;
#[cfg(test)]
mod tests_lists;
#[cfg(test)]
mod tests_slots;
#[cfg(test)]
mod tests_layout;
