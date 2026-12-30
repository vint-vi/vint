//! The console command list: the object the title's five lists are, with the
//! title's direct fields and the newer `ID3D12GraphicsCommandList6` table in
//! front of a native D3D12 [`List`](crate::command::List).
//!
//! The title makes them at device slot `0x248`. The title asks for the **v6 console layout**: entries from
//! desktop slot 59 upward are shifted by +2 relative to the old table, so every slot is named by its
//! `ID3D12GraphicsCommandList` number in [`slots`] and its table entry is that number through [`newer_slot`].
//!
//! # The contract
//!
//! - **Result**: the title records draws, state and copies into an *open*
//!   native D3D12 list through the console object it created at device slot
//!   `0x248`, and the queue submits that list closed.
//! - **Decision**: the device's list create call adopts the slot-`0x48`
//!   allocator by pointer, and the allocator's published type is the kind
//!   (0 direct, 2 compute); the descriptor's `Type` must match it. [`create`]
//!   builds the one [`ListHandle`] arm that kind names.
//! - **Object**: one console list: a `#[repr(C)]` [`ConsoleList`] whose head is
//!   exactly the field layout the title reads and writes directly, and whose
//!   tail is the native state.
//! - **Allocation**: the box [`create`] returns, one reference; the [`Object`]
//!   prefix's table is [`TABLE`]. The native D3D12 list records into the one
//!   allocator the title created at device slot `0x48`; the list borrows it
//!   ([`AllocatorRef`]) and owns no reference, so releasing the list never
//!   releases the title's allocator.
//! - **Open**: [`DirectList::create_on`](crate::command::List::create_on)
//!   closes the native list before it returns, so [`ConsoleList::new`]
//!   **reopens it** with `List::reset_on` before the object is published. That
//!   is the decision that starts the title's recording: after it, every
//!   recording slot records into an open list.
//!   [`ConsoleList::recording_open`] is the fact, set only by a successful
//!   reset.
//! - **Close**: the title calls `Close` once at creation and records afterwards. The *native* close belongs to
//!   the queue lane: [`ConsoleList::close_native`] performs it exactly once (a second call is the named
//!   `console-list-already-closed`), clears [`ConsoleList::recording_open`] and sets
//!   [`ConsoleList::native_closed`]; [`ConsoleList::ready_for_execute`] gates submission on it.
//! - **Retirement**: slot `0x10` is [`object::release_boxed`], which frees the
//!   box on the final release and drops the native list with it.
//! - **Failure**: a slot this file cannot record is never a silent no-op and
//!   never success. Each one answers a failing `HRESULT` and **faults** the
//!   list ([`ConsoleList::faulted`]) so every later recording slot refuses and
//!   [`ConsoleList::ready_for_execute`] rejects it. A ported slot whose
//!   arguments name a shape the native call cannot take (a foreign pipeline or
//!   root-signature object, a render-target handle outside the RTV/DSV heaps, a
//!   barrier state neither SDK knows, a missing host feature) is a draw-path
//!   refusal under its own shape: the
//!   first use is a `STRICT STOP` (`seam=console/list`). Both kinds create: a
//!   direct list is a host DIRECT list, a compute list a host COMPUTE list, and
//!   each records only the slots its kind accepts (a graphics-only call on a
//!   compute list is the named `wrong-kind-call`).
//!
//! # Ported slots
//!
//! The console gives each slot the desktop
//! prototype, and every object the lists receive is already native (pipeline
//! and root-signature objects carry the host object at a fixed offset; buffers,
//! textures, query heaps, command signatures and the query readback buffer are
//! the native interfaces themselves). So each slot is a check of a few
//! nanoseconds and the host call: [`binds`] (pipeline, root signatures, render
//! targets, clears), [`work`] (barriers, copies, `ExecuteIndirect`, queries,
//! dispatch) and [`newer`] (depth bounds, shading rate, mesh dispatch, the
//! driver-statistics hint). The barrier is the one translation: the console
//! record is the desktop layout plus console-only hint bits, translated once
//! per call into a stack batch.
//!
//! # Descriptor-table binds
//!
//! Slots `0x118`/`0x120` carry the engine's GPU descriptor handle: its table
//! CPU base plus the placed heap's bias. The placed heap is the identity heap
//! (`crate::descriptor::identity`), so that value is the native GPU handle.
//! The host root signature declares each title table parameter as one 32-bit
//! constant at the same index (`crate::pipeline::derive_root_signature`), and
//! the bind writes the table's byte offset in its heap there
//! ([`crate::descriptor::heaps::table_word`]): one range test and one
//! subtraction, no lookup. Each list generation binds the two shader-visible
//! heaps once (`SetDescriptorHeaps`, which the console runtime did
//! implicitly). A handle outside both heaps is the named
//! `descriptor-table-outside-heap` draw-path stop.
//!
//! # Host policy: the inline packet limits
//!
//! The title records several calls as inline packets into a per-list buffer and
//! calls the vtable slot only when the inline packet does not fit (draw, draw
//! indexed, topology, stencil reference, index buffer, vertex buffers, graphics
//! root descriptor table). The buffer is a console runtime detail this object
//! does not model. [`ConsoleList::new`] sets the three fields that gate it - the
//! write cursor at `+0x18` and the two limits at `+0x28` and `+0x30` - to zero,
//! which is the state the title's `put_check` reads as "no room", so every call
//! takes the vtable fallback this file implements. The zeroed flag bytes at
//! `+0x140` are the same "not yet set" state the title starts a list from.
//!
//! The zero limit is a title fact, not a host assumption: `put_check` compares
//! the inline cursor against the limit and takes the no-room branch when the
//! cursor is not below it. With `+0x28`/`+0x30` at zero the
//! comparison is never below, so no packet is written and every call takes the
//! vtable fallback this file records. The fields are the list's own creation
//! state; nothing here decodes a title record to choose a case.

use std::mem::offset_of;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use super::site::Site;
use windows::Win32::Foundation::RECT as D3D12_RECT;
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY;
use windows::Win32::Graphics::Direct3D12::{
    ID3D12Device, D3D12_COMMAND_LIST_TYPE_COMPUTE,
    D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_GPU_DESCRIPTOR_HANDLE,
    D3D12_INDEX_BUFFER_VIEW, D3D12_VERTEX_BUFFER_VIEW, D3D12_VIEWPORT,
};

use crate::command::{self, AllocatorRef, ComputeList, DirectList};
use crate::error::{Error, Result, Step};
use crate::object::{self, Iid, Object, Table, This, E_INVALIDARG, HRESULT, S_OK};
use crate::queue::QueueKind;

/// The slot constants: the newer v6 table's byte offsets, each named after the
/// method it carries.
#[path = "list/slots.rs"]
mod slots;
pub use slots::{console_slot, newer_offset, newer_slot};

/// A GPU virtual address: the host crate does not generate the C alias while it
/// does generate the `u64` field the root calls take, and the two are the same
/// value. `command` keeps the host spelling; this is the same type.
#[allow(non_camel_case_types)]
type D3D12_GPU_VIRTUAL_ADDRESS = command::D3D12_GPU_VIRTUAL_ADDRESS;

pub const LIST_IID: Iid = object::guid(
    0xc3827890,
    0x4024,
    0x474c,
    [0x98, 0xcf, 0x64, 0x5b, 0x51, 0xdc, 0x48, 0x74],
);

/// `ID3D12GraphicsCommandList` (`5b160d0f-ac1b-4185-8ba8-b3ae42a5a455`), the base of [`LIST_IID`]'s chain: the title asks for it
/// (device slot `0x248`). The v6 object's table starts with the base table, so the same pointer serves both.
pub const GRAPHICS_LIST_IID: Iid = object::guid(
    0x5b160d0f,
    0xac1b,
    0x4185,
    [0x8b, 0xa8, 0xb3, 0xae, 0x42, 0xa5, 0xa4, 0x55],
);

/// The interfaces this object serves: the v6 console list and its base. The
/// IID gate is [`object::is`], which serves `IUnknown` above these.
pub const LIST_IIDS: [Iid; 2] = [LIST_IID, GRAPHICS_LIST_IID];

/// The object's slot count: the console's 150-entry list table inside the
/// object base's 160-entry table.
const LIST_SLOTS: usize = object::console_slots::TABLE;

/// The table index of the byte `offset`.
const fn at(offset: usize) -> usize {
    offset / 8
}

/// The draw-path refusals: a slot the title reaches that no native plan can
/// record yet. The title ignores the `HRESULT`, so a soft refusal would let it
/// draw with no pipeline, no root signature, no barrier or no indirect
/// arguments. The census counts every use and, the first one is a `STRICT STOP`.
static DRAW_REFUSALS: Site = Site::new("console/list", "draw-path-unported");

/// An unported list slot the title reached: every one is a `STRICT STOP` at
/// the slot, named by [`refusal_name`].
static SLOT_REFUSALS: Site = Site::new("console/list", "console-list-slot-unported");

/// A recording call on a list that is not recording (faulted, closed, or with
/// no native list): a stop, never a dropped call.
static NOT_RECORDING: Site = Site::new("console/list", "console-list-not-recording");

/// A native recording call the host refused (a translation the host could
/// not take): a stop at the slot, never a dropped call.
static RECORD_REFUSALS: Site = Site::new("console/list", "console-list-record-refused");

/// A list whose kind word is neither `0` nor `2`: the field sits in title-writable
/// memory at `+0x10`, so an unknown value is a fault, never `Direct`.
static KIND_FAULTS: Site = Site::new("console/list", "kind-untrusted");

/// A console list dropped while the frame fence that proves its work finished
/// was never recorded. Released host memory a running submission may still read
/// is worse than a leak, so the drop refuses by name and leaks.
static RETIRE_REFUSALS: Site = Site::new("console/list", "retire-unproven");

/// The creation-time Xbox sync hints taken as the named no-op they are.
///
/// `SyncBottomOfPipeX` / `SyncTopOfPipeX` are console command-processor hazard
/// hints over a 48-bit GPU range, with no desktop D3D12 counterpart. The title
/// does not test their HRESULT (only the following `Close`), so the decided
/// answer is `S_OK` and a census line, never a fault on a list the title
/// records through. Host ordering is the queue's frame fence plus the
/// renderer's explicit resource barriers; the hint adds no host operation.
static SYNC_NOOPS: Site = Site::new("console/list", "sync-xbox-noop");

/// The recording list's top-of-pipe cache maintenance (flags `0xC280`): GPU
/// caches are the driver's on PC, so no host command; counted
/// (`list/sync.rs`).
static SYNC_CACHE_MAINTENANCE: Site = Site::new("console/list", "sync-cache-maintenance");

/// The engine's index-buffer unbind (a null view from the draw flush, after
/// an IA reset wrote `ctx+0x12638 = 0`): native `IASetIndexBuffer(NULL)`.
static INDEX_UNBINDS: Site = Site::new("console/list", "index-buffer-unbind");

/// The image forms of the title's shading rate, which it cannot turn on
/// itself:
/// `RSSetShadingRateImage` (`+0x3f8`) and the pixel-center offsets form of `RSSetShadingRateX` (`+0x400`). No
/// run logged a payload; ignoring them shades every pixel at full rate, which
/// is never worse than the console image. The first call is a warning, every
/// call is counted.
static SHADING_IGNORED: Site = Site::new("console/list", "shading-rate-ignored");

/// A pool list's `Reset` the native path refuses (null allocator, an initial
/// pipeline, a list still open, a faulted list): named, never a soft success.
static POOL_RESET_REFUSALS: Site = Site::new("console/list", "pool-list-reset-refused");

/// A recording call that reached the other list kind: a graphics-only slot on a
/// compute list, or a compute-only slot on a direct one. Counted and faulted,
/// never recorded into the wrong host list.
static WRONG_KIND: Site = Site::new("console/list", "wrong-kind-call");

enginehook_telemetry::counters! {
    pub BARRIERS = "console/list-barriers";
    pub BARRIER_GROUP_CALLS = "console/list-barrier-group-calls";
    // Our own barriers around each mesh record build (events: `Barrier`
    // calls, units: buffer records).
    pub MESH_BARRIERS = "console/list-mesh-barriers";
    // Mesh executes on the title's own buffer (a proven producer stores
    // `(x, 1, 1)`): no record build, no barrier of ours.
    pub MESH_HOST_RECORDS = "console/list-mesh-host-records";
    // The title's barrier records by kind and shape (units: records), per
    // checked call: what the host's `Barrier` is asked to do.
    pub BARRIER_GLOBALS = "console/list-barrier-globals";
    pub BARRIER_TEXTURES = "console/list-barrier-textures";
    pub BARRIER_BUFFERS = "console/list-barrier-buffers";
    // Texture records whose layout changes (a possible decompress/resolve).
    pub BARRIER_LAYOUT_MOVES = "console/list-barrier-layout-moves";
    // Texture records with `COMMON` (or the console `PRESENT`) on a side.
    pub BARRIER_LAYOUT_COMMON = "console/list-barrier-layout-common";
    // Records of any kind with `SYNC_ALL` on a side (a full pipeline drain).
    pub BARRIER_SYNC_ALL = "console/list-barrier-sync-all";
    // The engine's `UNDEFINED -> layout` without `DISCARD` (its clears).
    pub BARRIER_UNDEFINED_KEPT = "console/list-barrier-undefined-kept";
    // Texture barriers on a depth target with a UAV companion, by move.
    pub COMPANION_ENTER = "console/list-barrier-companion-enter";
    // The enters by target: the mirror reflection's depth (kept), the tiled
    // lighting's (overwritten), and the D16S8, D16 and D32 kinds.
    pub COMPANION_ENTER_D32S8_KEPT = "console/list-companion-enter-d32s8-kept";
    pub COMPANION_ENTER_D32S8_OVERWRITTEN = "console/list-companion-enter-d32s8-overwritten";
    pub COMPANION_ENTER_D16S8 = "console/list-companion-enter-d16s8";
    // Enters of the D16S8 target whose companions hold the content: no copy.
    pub COMPANION_ENTER_HELD = "console/list-companion-enter-held";
    pub COMPANION_ENTER_D16 = "console/list-companion-enter-d16";
    pub COMPANION_ENTER_D32 = "console/list-companion-enter-d32";
    // Enters of the output-size D32 target its pass overwrites: no copy.
    pub COMPANION_ENTER_D32_OVERWRITTEN = "console/list-companion-enter-d32-overwritten";
    // Copies into a readback child at the barrier that ends the texture's write.
    pub READBACK_COPIES = "console/list-barrier-readback-copies";
    pub COMPANION_LEAVE = "console/list-barrier-companion-leave";
    pub COMPANION_UAV = "console/list-barrier-companion-uav";
    pub COMPANION_OTHER = "console/list-barrier-companion-other";
    pub DRIVER_HINT_NOOPS = "console/list-driver-hint-noop";
    pub MARKER_WRITES = "console/list-marker-writes";
    pub TIMESTAMP_WRITES = "console/list-timestamp-writes";
    pub WAIT_REQUESTS = "console/list-wait-requests";
    pub WAIT_APPLIED = "console/list-wait-applied";
    pub WAIT_REFUSED = "console/list-wait-refused";
    pub LABEL_WAITS = "console/list-label-waits";
    pub LABEL_WRITES = "console/list-label-writes";
    pub LABEL_ORDERED_WAITS = "console/list-label-ordered-waits";
    pub LABEL_LATE_WAITS = "console/list-label-late-waits";
    // Late waits whose label had already completed at record: no cut.
    pub LABEL_LATE_WAITS_MET = "console/list-label-late-waits-met";
    // Work recorded on the host lists: is anything drawn at all.
    pub DRAWS = "console/list-draws";
    pub DRAWS_INDEXED = "console/list-draws-indexed";
    pub DISPATCHES = "console/list-dispatches";
    pub EXECUTE_INDIRECTS = "console/list-execute-indirect";
    pub RT_CLEARS = "console/list-rt-clears";
    pub RT_SETS = "console/list-rt-sets";
    // Every bind slot (pipeline, root signature, root table/constants/views,
    // vertex/index buffers, render targets): one sampled event per call.
    pub BINDS = "console/list-binds";
    // Promoted view-table binds whose handle the constant-view table already
    // holds (a host call a fold would save; counted, never skipped).
    pub TABLE_REBINDS = "console/list-table-rebinds";
    // `SetPipelineState` calls, and of those the ones naming the host
    // pipeline the list already holds (the driver filters them; a fold
    // would only save the call).
    pub PIPELINE_SETS = "console/list-pipeline-sets";
    pub PIPELINE_REPEATS = "console/list-pipeline-repeats";
    // `RSSetDepthBias` calls: binds of a pipeline whose bias the list sets
    // (`depth_bias`) that changed what the list held.
    pub DEPTH_BIAS_SETS = "console/list-depth-bias-sets";
    // Pipeline objects bound for the first time in the process: how many of
    // the title's created pipelines are ever drawn with.
    pub PIPELINES_FIRST_BOUND = "console/list-pipelines-first-bound";
    // `Set{Graphics,Compute}RootSignature` calls, and the ones naming the
    // signature the bind point already holds.
    pub ROOT_SIGNATURE_SETS = "console/list-root-signature-sets";
    pub ROOT_SIGNATURE_REPEATS = "console/list-root-signature-repeats";
}

mod kinds;
pub use kinds::*;
mod console_list;
pub use console_list::*;
mod table;
pub use table::*;
mod refusal;
pub use refusal::*;
mod recording;
pub use recording::*;
mod dispatch;
// VINT, 2026-12-30. Optional direct-list reflection processing.
mod reflections;
use dispatch::*;
mod arena_cpu;
pub use arena_cpu::ARENA_CPU_ADDRESS;
use arena_cpu::{arena_cpu, arena_cpu_vertex};
mod sync;
mod binds;
use binds::*;
mod work;
pub use work::ConsoleBarrier;
pub mod indirect_mesh;
pub mod mesh_limit;
use work::*;
mod newer;
use newer::*;
pub mod shading_rate;
use shading_rate::rs_set_shading_rate;
mod copy_texture;
pub use copy_texture::{ConsoleFootprint, ConsoleLocationHead};
use copy_texture::*;
mod barrier_common;
mod barrier_companion;
mod barrier_depth_read;
pub mod depth_copy;
mod barrier_readback;
mod copy_readback;
mod readback_write_end;
mod foreign;
pub use foreign::{foreign_recorded, foreign_recording, FOREIGN_LIST, FOREIGN_LIST_CLOSED, FOREIGN_LIST_KIND};
pub use readback_write_end::{
    record_clear_end_copy, record_produced_copy, record_requested_copy, record_write_end_buffer_copy, record_write_end_copy,
};
mod barrier_table;
mod barrier_states;
mod barrier_groups;
pub use barrier_groups::{ConsoleBuffer, ConsoleGlobal, ConsoleGroup, ConsoleTexture};
use barrier_groups::*;
mod markers;
pub use markers::{
    marker_block_registered, marker_writes_supported, register_marker_block, MarkerBlock,
};
pub(crate) use markers::marker_words;
use markers::*;
pub(super) mod waits;
use waits::*;
mod labels;
mod carry;
mod depth_bias;
#[cfg(feature = "telemetry")]
mod unset_args;
#[cfg(feature = "telemetry")]
pub use unset_args::COUNTERS as UNSET_ARGS_COUNTERS;
#[cfg(feature = "diagnostics")]
mod traced_work;
#[cfg(feature = "diagnostics")]
pub use traced_work::structure_built;
#[cfg(feature = "shader-capture")]
mod captured;
mod pass_time;
mod trail;
mod events;
pub use pass_time::Other as TimeOther;

/// Non-dispatch GPU work about to be recorded on `this` by a ray-tracing
/// seam: named in the hang report's trail (`crate::measure::gpu_trail`) and timed by
/// the measuring build.
pub fn time_other(this: This, list: &windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList, what: TimeOther) {
    if matches!(what, TimeOther::AccelBuild(_) | TimeOther::AccelCopy) {
        trail::accel(this);
    }
    pass_time::other(this, list, what);
}
mod cut;
pub use cut::COUNTERS as CUT_COUNTERS;
pub use cut::MAX_PARTS;
mod handed;
pub use handed::COUNTERS as HANDED_COUNTERS;
mod timestamps;
pub use timestamps::{register_timestamp_block, TimestampBlock, TIMESTAMP_BLOCKS};
use timestamps::*;
pub mod quad_mask;
use quad_mask::*;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_slots;
#[cfg(test)]
mod tests_trail;
#[cfg(test)]
mod tests_events;
#[cfg(test)]
mod tests_barrier_groups;
#[cfg(test)]
mod tests_barrier_common;
#[cfg(all(test, feature = "telemetry"))]
mod tests_cull_sample;
#[cfg(test)]
mod tests_barrier_table;
#[cfg(test)]
mod tests_readback;
#[cfg(test)]
mod tests_shading_rate;
#[cfg(test)]
pub(crate) mod tests_quad_mask;
#[cfg(test)]
mod tests_mask_early;
#[cfg(test)]
mod tests_mask_late;
#[cfg(test)]
mod tests_mesh_limit;
#[cfg(test)]
mod tests_depth_copy;
#[cfg(test)]
mod tests_companion_keep;
#[cfg(test)]
mod tests_mesh_limit_late;
#[cfg(test)]
mod tests_copy_texture;
#[cfg(test)]
mod tests_carry;
#[cfg(test)]
mod tests_own_compute;
#[cfg(test)]
mod tests_commands;
#[cfg(test)]
mod tests_chunk_view;
#[cfg(test)]
mod tests_wide_dispatch;
#[cfg(test)]
mod tests_bench_work;
