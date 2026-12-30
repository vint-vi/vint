//! The asynchronous uploader: a copy route and a direct one
//! ([`super::upload_queues`]) that count the same values, each on a fence of
//! its own, and one recording list per **lane** and engine.
//!
//! A record takes a lane ([`super::upload_lanes`]: the first free one) and
//! records into that lane's open list; no global lock is taken to
//! record. Its value is the **open value**, read inside the order section of
//! the resources it names ([`super::upload_order`]); every list recorded at
//! that value executes before the value is signalled, so a returned value
//! never completes before its copy. A submit ([`UploadTimeline::submit`])
//! raises the open value, closes every lane's lists of the old one and
//! executes them in one `ExecuteCommandLists` per route, in ticket order (each
//! resource's records in record order), then signals the value there. Who asks
//! for one: an engine queue in its `ExecuteCommandLists2X`, when a record its
//! lists may read is not submitted ([`Class::Visible`],
//! [`UploadTimeline::visible`]), right before its GPU waits for them
//! (`console::queue::engine_timeline`); whoever asks for the proof of a
//! [`Class::Streamed`] one; and the backend before it reads the copy clock
//! (the frame's `collect`), so a recorded copy is never left unsubmitted
//! across a frame. A lane whose lists
//! staged [`BATCH_BYTES`] tries a submit at once (never waiting for one), so
//! a long load with no engine submission never grows its lists without bound.
//!
//! The bytes a copy reads live in the persistently mapped staging ring
//! ([`super::stage`]): a lease's slices are tagged with the record's value
//! and return when `completed() >= value`. Scratch the recorded work writes
//! ([`Scratch`], placed by the allocator) stays in its lane's retired record
//! until both routes passed it. A lane has at most two command allocators per
//! engine, shared by value after value ([`super::upload_allocators`]).
//! Nothing waits on
//! the CPU except a full staging ring ("Back-pressure").
//!
//! **Overwrites.** A copy into a resource that already holds content (a
//! streamed mip upgrade into a live texture, a CPU-written texture's next
//! frame, a re-upload into a GPU-only buffer) is the PC form of the engine's
//! CPU write at its decision: the copy is ordered before every engine
//! submission issued after that decision (each one GPU-waits the newest
//! visible upload value before its lists, `console::queue::timeline_host`), and
//! waits for no engine queue; what the direct route records runs after the work
//! the direct queue was handed before. That is the console's order too: a CPU
//! write is visible to every list that executes after it,
//! including lists submitted earlier and still pending, so the engine never
//! relies on such a list reading the old content. An upload must not wait for a
//! submission: one made before it can depend, through a label
//! (`console::labels`), on one made after it, which waits on the upload: a
//! circle of three (seen live as [`STAGE_STALLED`]). Work a D3D12 queue already
//! has is no such submission: the timeline hands it only when nothing it waits
//! for is still to be submitted.
//! [`Uploader::record_overwrite`] / [`Uploader::record_live`] still mark the
//! copy (counted `upload/overwrite`). The one
//! PC-only hazard left is a texture layout move: a texture resting in
//! `COMMON` is overwritten in `COMMON` (`texture::layout::copy_layout`).
//!
//! **Faults.** The recording closure does every fallible check before its
//! first list call; a refusal from it, or a close/execute/signal/wait that
//! fails, leaves a list (or a queue) the uploader cannot prove: the named
//! STRICT STOP `upload-faulted`, never a value left unsignalled for the
//! engine queues to wait on.
//!
//! **Back-pressure.** The staging ring is bounded ([`super::stage`]). A slice
//! that does not fit submits every recorded value and, while submitted values
//! are still in flight, waits on the CPU for the oldest one (as long as the
//! card works, [`STALL_MS`]), reclaims and asks again. Only a full ring reaches the wait:
//! a loading burst that outruns the GPU, never the steady frame (whose CPU
//! writes use their own staging, `texture::cpu`). A GPU that stands
//! still for that bound is `upload-ring-stalled`. With nothing
//! in flight, only leases not recorded yet hold the ring and no wait can free
//! them: the request gets a dedicated segment of exactly its size
//! (`super::stage`, "Bound"). A full ring never refuses an upload.
//!
//! **Queues.** A record names its [`Engine`] at the lease (by the resting
//! layout of the resource it names): buffers and textures resting in
//! `COMMON` record on the copy queue (copy lists take only
//! `COMMON`/`COPY_SOURCE`/`COPY_DEST` barriers); a layout move out of another
//! resting layout, the first-use discard and a detile record on the direct
//! route, which goes before the copy route inside one value. The answer says
//! which route proves it (`DIRECT_ROUTE`), and who needs nothing of a route
//! never waits for it.
//!
//! **Loads** ([`super::loads`]): a DirectStorage load takes no upload value. A
//! record that meets one not proven yet is **held**: recorded into the held
//! lane at a value of its own and sent once the disk is done, by the next
//! submit whoever asks for it (`upload_held.rs`). No queue waits for a disk.

use crate::fence::STALL_MS;
use crate::measure::gpu_events;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, Weak};

use enginehook_contract::refusal::Refusal;
use enginehook_telemetry::{count, counters, timed};
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D12::{
    ID3D12CommandAllocator, ID3D12CommandList, ID3D12Device, ID3D12Fence, ID3D12GraphicsCommandList,
    ID3D12Resource,
};

use super::alloc::{Allocator, PlacedResource};
use super::buffer::buffer_desc;
use super::loads::{Held, Loads, Names};
pub use super::stage::Class;
use super::stage::{STAGE_FULL, SharedStaging, Slice, StageLease, drain_until_fits};
use super::upload_allocators::MakeAllocator;
use super::upload_lanes::{LANES, Lane, LaneList, Make, Taken};
use super::upload_order::Order;
pub use super::upload_region::Region;
use super::upload_queues::{self, BORN, UploadQueues};
pub use super::upload_queues::{Engine, UploadList};
use super::upload_stall::{self, EngineStall, PendingBatch};
use crate::command::{AllocatorRef, CopyList, DirectList};
use crate::error::Error;
use crate::heap::HeapKind;
use crate::queue::{DirectQueue, QueueKind};

counters! {
    pub UPLOAD_RECORD = "upload/record";
    // Of those, the ones no engine queue waits for ([`Class::Streamed`]).
    pub UPLOAD_STREAMED = "upload/streamed";
    // Time a recording waits for its home lane when every lane is busy
    // (recording, or visited by a submit).
    pub UPLOAD_LANE_WAIT = "upload/lane-wait";
    pub UPLOAD_SUBMIT = "upload/submit";
    // A submit's raise, lane visits, execute and signal (the engine
    // submit thread's upload cost when a record is pending).
    pub UPLOAD_MERGE = "upload/merge";
    // Lists executed by submits (units: lists; per submit = this / merges).
    pub UPLOAD_LISTS_MERGED = "upload/lists-merged";
    pub UPLOAD_MARKER = "d3d12/upload-marker";
    pub UPLOAD_REAPED = "d3d12/upload-reaped";
    // Uploads recorded over content an engine list may have read; none
    // waits on an engine queue (module doc, "Overwrites").
    pub UPLOAD_OVERWRITE = "upload/overwrite";
    pub UPLOAD_RING_WAIT = "upload/ring-wait";
    // DirectStorage loads noted (`resource::loads`).
    pub UPLOAD_LOADS = "upload/loads";
    // Records kept on the CPU behind a load they meet, and those sent since:
    // the two end up equal.
    pub UPLOAD_HELD = "upload/held";
    pub UPLOAD_HELD_SENT = "upload/held-sent";
    // From the record to the submit that sent it: the disk, and how long it
    // took until somebody asked after that.
    pub UPLOAD_HELD_TIME = "upload/held-time";
    // Engine submissions that waited on the CPU for a disk, because a held
    // record was one their lists may read. Expected 0.
    pub UPLOAD_VISIBLE_BEHIND_LOAD = "upload/visible-behind-load";
    // Staged uploads recorded; units are the staged bytes.
    pub UPLOAD_BYTES = "upload/bytes";
}

pub const SUBMIT_FAILED: Refusal = Refusal::new("upload-submit");
pub const DEVICE_LOST: Refusal = Refusal::new("device-lost");
/// The STRICT STOP of a recording refused mid-list or lists that could not
/// be closed, executed, signalled or ordered: the process stops at once.
pub const UPLOAD_FAULTED: Refusal = Refusal::new("upload-faulted");
/// A second engine binding.
pub const ENGINE_BOUND: Refusal = Refusal::new("upload-engine-queues-bound");
pub const SCRATCH_CREATE: Refusal = Refusal::new("upload-scratch-create");
/// The staging ring stayed full: the oldest in-flight batch did not complete
/// and the card stood still for [`STALL_MS`].
pub const STAGE_STALLED: Refusal = Refusal::new("upload-ring-stalled");
const DEVICE_REMOVED_VALUE: u64 = u64::MAX;

/// Staged bytes on one lane's lists of one value after which the recorder
/// tries a submit without waiting for an engine submission.
pub const BATCH_BYTES: u64 = 64 << 20;

/// The engine queues as the upload stall report reads them (the console
/// queue clocks implement it). The uploader never waits on them (module doc,
/// "Overwrites").
pub trait EngineQueues: Send + Sync {
    /// The [`STAGE_STALLED`] report's engine side
    /// ([`upload_stall`]): each queue's completed, issued and upload-waited
    /// value, and the work held on the CPU.
    /// Failure path only; a queue set with no clocks to show answers none.
    fn stall_report(&self) -> EngineStall {
        EngineStall::default()
    }
}

/// The uploader's STRICT STOP: a list or queue it cannot prove.
#[cold]
#[inline(never)]
fn fault(why: Refusal, what: &'static str) -> ! {
    enginehook_contract::refusal::stop_with(
        "d3d12/upload",
        UPLOAD_FAULTED,
        &[("why", why.name().into()), ("what", what.into())],
    )
}

/// A DEFAULT-heap buffer the recorded work writes, placed by the allocator
/// and returned to it when the fence passed its value.
pub struct Scratch {
    placed: Option<PlacedResource>,
    allocator: Arc<Allocator>,
}

impl Scratch {
    /// A `COMMON` default-heap buffer of `size` bytes with unordered access.
    pub fn uav_buffer(allocator: &Arc<Allocator>, size: u64) -> Result<Self, Refusal> {
        use windows::Win32::Graphics::Direct3D12::{
            D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COMMON,
        };
        let desc = buffer_desc(size, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
        let placed = allocator
            .create_placed_resource(HeapKind::Default, &desc, D3D12_RESOURCE_STATE_COMMON, None)
            .map_err(|why| {
                tracing::error!(why = why.name(), size, "upload scratch not placed");
                SCRATCH_CREATE
            })?;
        Ok(Self { placed: Some(placed), allocator: Arc::clone(allocator) })
    }

    pub fn resource(&self) -> &ID3D12Resource {
        &self.placed.as_ref().expect("a live scratch holds its resource").resource
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        // Dropped by a lane's reap, on a recording thread under the lane's
        // lock: the resource's release and an emptied block's heap release
        // belong to the reserve thread.
        if let Some(placed) = self.placed.take() {
            self.allocator.free_later([placed]);
        }
    }
}

/// One recording list, owned by one lane until the fence passes its value.
enum BatchList {
    Copy(CopyList),
    Direct(DirectList),
    /// The copy role's list where it runs on a direct queue.
    CopyOnDirect(DirectList),
}

impl BatchList {
    fn raw(&self) -> &ID3D12GraphicsCommandList {
        match self {
            BatchList::Copy(l) => l.raw(),
            BatchList::Direct(l) | BatchList::CopyOnDirect(l) => l.raw(),
        }
    }

    fn engine(&self) -> Engine {
        match self {
            BatchList::Copy(_) | BatchList::CopyOnDirect(_) => Engine::Copy,
            BatchList::Direct(_) => Engine::Direct,
        }
    }

    /// The batch's name in a profiler, open from the list's reset to its
    /// close.
    fn open_event(&self) {
        if gpu_events::on() {
            let name = match self {
                BatchList::Copy(_) => &gpu_events::own::UPLOADS_COPY,
                BatchList::Direct(_) | BatchList::CopyOnDirect(_) => &gpu_events::own::UPLOADS_DIRECT,
            };
            gpu_events::begin(self.raw(), name);
        }
    }

    fn close_event(&self) {
        if gpu_events::on() {
            gpu_events::end(self.raw());
        }
    }
}

// SAFETY: the list is created, reset, recorded and closed only under its
// lane's lock (by the recorder or the submit visiting the lane), and
// executed through a cloned interface; its `Rc` marker is never cloned, so
// moving it shares no reference count.
unsafe impl Send for BatchList {}

impl LaneList for BatchList {
    type Handle = Option<ID3D12CommandList>;

    fn close(&mut self) -> Result<(), Refusal> {
        let _doing = enginehook_telemetry::doing::enter(enginehook_telemetry::doing::Doing::CommandUpload);
        self.close_event();
        if matches!(self, BatchList::Direct(_)) && upload_queues::rides_on() {
            upload_queues::close_order(self.raw()).map_err(|e| log_err("close-order", &e))?;
        }
        match self {
            BatchList::Copy(l) => l.close(),
            BatchList::Direct(l) | BatchList::CopyOnDirect(l) => l.close(),
        }
        .map_err(|e| log_err("close", &e))
    }

    fn handle(&self) -> Self::Handle {
        let raw: &ID3D12CommandList = self.raw().into();
        Some(raw.clone())
    }
}

/// Native allocators and lists for the lanes.
struct Native<'a>(&'a ID3D12Device, bool);

impl Native<'_> {
    /// The queue kind an engine's lists and allocators are made for (`.1`:
    /// the copy role runs on a direct queue).
    fn kind(&self, engine: Engine) -> QueueKind {
        match engine {
            Engine::Copy if !self.1 => QueueKind::Copy,
            _ => QueueKind::Direct,
        }
    }
}

impl MakeAllocator<ID3D12CommandAllocator> for Native<'_> {
    fn allocator(&self, engine: Engine) -> Result<ID3D12CommandAllocator, Refusal> {
        let _doing = enginehook_telemetry::doing::enter(enginehook_telemetry::doing::Doing::CommandUpload);
        use crate::machine::memory::shared_ledger::{Item, measured, object};
        let item = if engine == Engine::Copy { Item::UploadCopy } else { Item::UploadDirect };
        // SAFETY: a live device.
        let made: ID3D12CommandAllocator = measured(item, || unsafe { self.0.CreateCommandAllocator(self.kind(engine).command_list_type()) })
            .map_err(|_| SUBMIT_FAILED)?;
        object(item, &made, 0);
        Ok(made)
    }

    fn reset(&self, allocator: &ID3D12CommandAllocator) -> Result<(), Refusal> {
        let _doing = enginehook_telemetry::doing::enter(enginehook_telemetry::doing::Doing::CommandUpload);
        // SAFETY: the fence proved the GPU finished every list recorded on
        // it (`Allocators::open`).
        unsafe { allocator.Reset() }.map_err(|_| SUBMIT_FAILED)
    }
}

impl Make<BatchList, ID3D12CommandAllocator> for Native<'_> {
    fn list(&self, engine: Engine, on: &ID3D12CommandAllocator, spare: Option<BatchList>) -> Result<BatchList, Refusal> {
        let _doing = enginehook_telemetry::doing::enter(enginehook_telemetry::doing::Doing::CommandUpload);
        // SAFETY: the lane keeps `on` for as long as it lives, outliving
        // every recording into it.
        let borrow = unsafe { AllocatorRef::from_raw(on.as_raw()) };
        let mut list = match spare {
            Some(list) => list,
            None => match engine {
                Engine::Copy if self.1 => BatchList::CopyOnDirect(DirectList::create_on(self.0, &borrow).map_err(|e| log_err("list", &e))?),
                Engine::Copy => BatchList::Copy(CopyList::create_on(self.0, &borrow).map_err(|e| log_err("list", &e))?),
                Engine::Direct => BatchList::Direct(DirectList::create_on(self.0, &borrow).map_err(|e| log_err("list", &e))?),
            },
        };
        debug_assert_eq!(list.engine(), engine, "a lane recycles a list on its own engine");
        match &mut list {
            BatchList::Copy(l) => l.reset_on(&borrow),
            BatchList::Direct(l) | BatchList::CopyOnDirect(l) => l.reset_on(&borrow),
        }
        .map_err(|e| log_err("reset", &e))?;
        list.open_event();
        Ok(list)
    }
}

type NativeLane = Lane<BatchList, ID3D12CommandAllocator>;

/// A submitted value the upload queues have not completed (back-pressure and
/// the stall report).
struct Submitted {
    value: u64,
    /// Lists of the direct and of the copy route (stall report).
    lists: [u32; 2],
}

impl Submitted {
    fn pending(&self) -> PendingBatch {
        PendingBatch { value: self.value, direct: self.lists[0], copy: self.lists[1] }
    }
}

/// The newest visible upload of each route (0: none): what an engine queue
/// waits for before lists that may read uploaded content.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Visible {
    pub copy: u64,
    pub direct: u64,
}

/// The clocks as [`UploadTimeline::clocks`] reads them.
#[cfg(feature = "diagnostics")]
pub(crate) struct Clocks {
    pub line: String,
    /// The oldest submitted values not completed.
    pub stuck: Vec<u64>,
    /// Per engine queue, the value completed.
    pub engine: Vec<u64>,
}

thread_local! {
    /// The calling thread's home lane (`usize::MAX`: not assigned yet).
    static HOME: std::cell::Cell<usize> = const { std::cell::Cell::new(usize::MAX) };
}
static NEXT_HOME: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn home() -> usize {
    HOME.with(|h| {
        if h.get() == usize::MAX {
            h.set(NEXT_HOME.fetch_add(1, Ordering::Relaxed) % LANES);
        }
        h.get()
    })
}

/// The uploader's queue, fence and recording lanes: what an engine queue's
/// GPU wait reads. One per uploader, shared with the engine queues.
pub struct UploadTimeline {
    device: ID3D12Device,
    /// The two routes' queues and fences (signalled only under the submit
    /// lock, value order; read and CPU-waited without it).
    queues: UploadQueues,
    /// The recording lanes ([`upload_lanes`](super::upload_lanes)).
    lanes: Box<[crate::locks::NativeMutex<NativeLane>]>,
    /// The per-resource order of records on different lanes.
    order: Order,
    /// Raise, merge, execute and signal: one submit at a time, so values
    /// are signalled in order. It owns the held lane: the records kept on the
    /// CPU behind a load ([`super::loads`]).
    submit: crate::locks::NativeMutex<NativeLane>,
    /// Submitted values in flight, in value order.
    submitted: crate::locks::TimedMutex<VecDeque<Submitted>>,
    /// The value a record takes now; raised only under the submit lock: by a
    /// submit, before it visits the lanes, and by a record that is held.
    open: AtomicU64,
    /// The newest value a record took (set before its first list call).
    recorded: AtomicU64,
    /// Per route ([`Engine::index`]) the newest value a [`Class::Visible`]
    /// record took (set with `recorded`); 0: none yet.
    visible: [AtomicU64; 2],
    /// The newest value a submit in progress (or done) will signal.
    closed: AtomicU64,
    /// The open value the last look at the clocks found (`asked`).
    looked: AtomicU64,
    /// The newest value submitted, every list at or below it signalled.
    signalled: AtomicU64,
    /// Per route the highest completed value seen; the answer when the device
    /// is removed.
    observed: [AtomicU64; 2],
    /// The engine queues, bound once by the queue clocks (weak: the clocks
    /// hold this timeline).
    engine: OnceLock<Weak<dyn EngineQueues>>,
    /// The loads on their way and the records held behind them.
    loads: Loads,
    /// The staging slices of a held record are tagged when it is sent.
    staging: Arc<SharedStaging>,
}

fn log_err(what: &'static str, e: &Error) -> Refusal {
    tracing::error!(why = SUBMIT_FAILED.name(), what, step = e.step().name(), "upload failed");
    SUBMIT_FAILED
}

impl UploadTimeline {
    fn new(device: &ID3D12Device, direct: Arc<DirectQueue>, staging: Arc<SharedStaging>) -> crate::Result<Self> {
        let queues = UploadQueues::new(device, direct)?;
        let lanes = (0..LANES)
            .map(|_| crate::locks::NativeMutex::new(&crate::locks::UPLOAD_LANE, NativeLane::default()))
            .collect();
        Ok(Self {
            device: device.clone(),
            queues,
            lanes,
            order: Order::default(),
            submit: crate::locks::NativeMutex::new(&crate::locks::UPLOAD_SUBMIT, NativeLane::default()),
            submitted: crate::locks::TimedMutex::new(&crate::locks::UPLOAD_SUBMITTED, VecDeque::new()),
            open: AtomicU64::new(BORN + 1),
            recorded: AtomicU64::new(BORN),
            visible: Default::default(),
            closed: AtomicU64::new(BORN),
            looked: AtomicU64::new(BORN),
            signalled: AtomicU64::new(BORN),
            observed: [const { AtomicU64::new(BORN) }; 2],
            engine: OnceLock::new(),
            loads: Loads::default(),
            staging,
        })
    }

    /// Binds the engine queues the stall report reads; a second binding is
    /// `upload-engine-queues-bound`.
    pub fn bind_engine(&self, engine: Weak<dyn EngineQueues>) -> Result<(), Refusal> {
        self.engine.set(engine).map_err(|_| ENGINE_BOUND)
    }

    /// Holds the queue of `engine`'s route until `fence` reaches `value` (a test's
    /// stand-in for a GPU that does not progress).
    #[cfg(test)]
    pub(crate) fn hold_for_test(&self, engine: Engine, fence: &ID3D12Fence, value: u64) {
        // SAFETY: a live queue and fence; the GPU waits, the CPU does not.
        unsafe { self.queues.raw(engine).Wait(fence, value) }.unwrap();
    }

    /// The queue of `engine`'s route, for a test's [`crate::test_gpu_release::GpuWaitRelease`].
    #[cfg(test)]
    pub(crate) fn queue_for_test(&self, engine: Engine) -> &windows::Win32::Graphics::Direct3D12::ID3D12CommandQueue {
        self.queues.raw(engine)
    }

    /// The engine queue `engine`'s route runs on, if it is one: whatever that
    /// queue is handed later runs after the uploads signalled on it.
    pub(crate) fn on(&self, engine: Engine) -> Option<enginehook_core::point::QueueId> {
        self.queues.on(engine)
    }

    /// The fence of `engine`'s route.
    pub fn fence(&self, engine: Engine) -> &ID3D12Fence {
        self.queues.fence(engine)
    }

    /// The highest value whose every list of `engine`'s route ran. A route
    /// signals only what it ran, so one that ran all it was handed stands at
    /// the newest value submitted.
    fn reached(&self, engine: Engine) -> Option<u64> {
        // In this order: a list below `signalled` is below `issued`.
        let signalled = self.signalled.load(Ordering::Acquire);
        let issued = self.queues.issued(engine);
        let raw = self.queues.passed(engine);
        if raw == DEVICE_REMOVED_VALUE {
            let reason = crate::removal::report(&self.device, "upload-fence");
            crate::removal::read_again(DEVICE_LOST.name(), reason);
            return None;
        }
        Some(if raw >= issued { raw.max(signalled) } else { raw })
    }

    /// What the route of `engine` itself ran.
    pub fn ran(&self, engine: Engine) -> u64 {
        self.reached(engine).unwrap_or_else(|| self.observed[engine.index()].load(Ordering::Acquire))
    }

    /// What both routes ran: reclaims allocators, staging and scratch, which
    /// retire by the value their lists ran at.
    pub fn queue_completed(&self) -> u64 {
        self.ran(Engine::Copy).min(self.ran(Engine::Direct))
    }

    /// The clock of `engine`'s route: the highest value whose every record of
    /// it ran. It stands below a held record that has not, though the fence
    /// passed the value it was given ([`super::loads`]); the answer never
    /// decreases. With none held: one fence read and a few atomic loads.
    pub fn completed(&self, engine: Engine) -> u64 {
        let observed = &self.observed[engine.index()];
        let Some(raw) = self.reached(engine) else {
            return observed.load(Ordering::Acquire);
        };
        // A record is held before a value at or above its own is signalled:
        // read the table after the raw value.
        std::sync::atomic::fence(Ordering::SeqCst);
        let logical = self.loads.bound(engine, raw);
        // A locked read-modify-write only when the clock advanced.
        let seen = observed.load(Ordering::Acquire);
        if logical > seen {
            observed.fetch_max(logical, Ordering::AcqRel).max(logical)
        } else {
            seen
        }
    }

    /// The newest value submitted.
    pub fn signalled(&self) -> u64 {
        self.signalled.load(Ordering::Acquire)
    }

    /// The clock of `engine`'s route as last observed by [`Self::completed`]:
    /// one atomic load, no fence read, no lock. For a stop or crash report,
    /// which may run on a thread holding a lane or the submit lock.
    pub fn completed_seen(&self, engine: Engine) -> u64 {
        self.observed[engine.index()].load(Ordering::Acquire)
    }

    /// The newest value handed to the copy route, the one it finished
    /// (`u64::MAX`: device removed) and its clock as last observed. For
    /// the figures a loss leaves ([`crate::machine::memory::last_seconds`]): no lock, no log.
    pub(super) fn progress(&self) -> [u64; 3] {
        let there = self.completed_seen(Engine::Copy);
        let handed = self.queues.issued(Engine::Copy);
        [handed, self.queues.passed(Engine::Copy), there]
    }

    /// The values an engine queue must GPU-wait before it executes lists that
    /// may read uploaded content: the newest a [`Class::Visible`] record took
    /// on each route, submitted first if one is not yet (every other record
    /// goes with it). A record that returned before this call is
    /// covered. Nothing visible recorded since the last submit: a few atomic
    /// loads, and no `Wait` that a streamed copy would make longer.
    ///
    /// Such a record held behind a load is waited for on the CPU, disk and
    /// all, before the engine's lists go (`upload/visible-behind-load`): they
    /// may read it, and nothing on the GPU would hold them back.
    ///
    /// `ride`: the caller executes on the direct queue next, and the direct
    /// lists may leave in that call (`upload_queues`, "ride").
    #[track_caller]
    pub fn visible_for(&self, ride: bool) -> Result<Visible, Refusal> {
        if self.loads.visible_waiting() {
            self.land_visible()?;
        }
        let [copy, direct] = self.visible.each_ref().map(|value| value.load(Ordering::Acquire));
        if copy.max(direct) > self.signalled.load(Ordering::Acquire) {
            timed!(UPLOAD_SUBMIT);
            self.advance(&mut self.submit_lock(), ride);
        }
        Ok(Visible { copy, direct })
    }

    /// Submits every recorded value (if any); answers the newest signalled
    /// one. For who reads the copy clock or waits for a proof: the held records
    /// whose loads are proven by now go too. With nothing recorded since the
    /// last submit and nothing held this is four atomic loads.
    pub fn submit_pending(&self) -> Result<u64, Refusal> {
        let signalled = self.signalled.load(Ordering::Acquire);
        // A record stores its value before its first list call; a submit
        // stores `closed` before it raises the value. Either above the
        // signalled value: a submit is owed or in progress.
        let sent = self.recorded.load(Ordering::Acquire) <= signalled && self.closed.load(Ordering::Acquire) <= signalled;
        if sent && self.loads.ready().is_empty() {
            return Ok(signalled);
        }
        self.submit()
    }

    fn submit_lock(&self) -> crate::locks::NativeGuard<'_, NativeLane> {
        self.submit.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Submits every recorded value; answers the newest signalled value.
    /// Nothing recorded: the current newest value, once every submit in
    /// progress signalled.
    pub fn submit(&self) -> Result<u64, Refusal> {
        timed!(UPLOAD_SUBMIT);
        Ok(self.advance(&mut self.submit_lock(), false))
    }

    /// The 64 MiB bound: submits
    /// unless a submit is running (that one, or the lane's next record,
    /// takes the lists). Never waits.
    fn try_submit(&self) {
        if let Ok(mut held) = self.submit.try_lock() {
            timed!(UPLOAD_SUBMIT);
            self.advance(&mut held, false);
        }
    }

    /// The lane a record takes: the first free one, so that only as many
    /// lanes hold lists and allocators as threads ever recorded at once;
    /// with none free the thread's home lane once free.
    fn lane(&self) -> crate::locks::NativeGuard<'_, NativeLane> {
        for lane in &self.lanes {
            match lane.try_lock() {
                Ok(lane) => return lane,
                Err(std::sync::TryLockError::Poisoned(p)) => return p.into_inner(),
                Err(std::sync::TryLockError::WouldBlock) => {}
            }
        }
        timed!(UPLOAD_LANE_WAIT, self.lanes[home()].lock().unwrap_or_else(|p| p.into_inner()))
    }

    /// One submit, under the submit lock (its guard is the `held` lane):
    /// raises the open value past `w`, takes every lane's lists up to `w`,
    /// executes them per route in ticket order (the direct one first,
    /// [`super::upload_queues`]) and signals `w` on each that ran some. The held
    /// records whose loads are proven follow, in the order they were held,
    /// each at a value of its own above `w`. Answers the newest signalled
    /// value. No list anywhere: nothing is sent.
    fn advance(&self, held: &mut NativeLane, ride: bool) -> u64 {
        let ready = self.loads.ready();
        let before = self.signalled.load(Ordering::Acquire);
        if ready.is_empty() && self.recorded.load(Ordering::Acquire) <= before {
            return before;
        }
        timed!(UPLOAD_MERGE);
        let w = self.open.load(Ordering::SeqCst);
        let last = w + ready.len() as u64;
        self.closed.store(last, Ordering::Release);
        self.open.store(last + 1, Ordering::SeqCst);
        let mut parts: Taken<Option<ID3D12CommandList>> = [Vec::new(), Vec::new()];
        for lane in self.lanes.iter() {
            let mut lane = lane.lock().unwrap_or_else(|p| p.into_inner());
            if let Err(why) = lane.take(w, None, &mut parts) {
                fault(why, "close");
            }
        }
        for (&given, sent) in ready.iter().zip(w + 1..) {
            if let Err(why) = held.take(given, Some(sent), &mut parts) {
                fault(why, "close-held");
            }
        }
        // Every lane was visited: no record is still at a value below, and
        // whoever finds a held record gone finds where it runs.
        self.order.completed([self.ran(Engine::Copy), self.ran(Engine::Direct)]);
        if !ready.is_empty() {
            for (names, sent) in self.loads.leaving(ready.len()).iter().zip(w + 1..) {
                self.order.sent(names.resources, names.reads, names.regions, names.engine(), sent);
            }
        }
        let mut groups = upload_queues::by_value(parts);
        let mut newest = before;
        let mut lists = [0u32; 2];
        for group in &mut groups {
            group.behind = self.order.take_behind(group.value);
            lists[0] += group.direct.len() as u32;
            lists[1] += group.copy.len() as u32;
            count!(UPLOAD_LISTS_MERGED, (group.copy.len() + group.direct.len()) as u64);
            // The lists and scratch stay in their lanes' retired records: a
            // failed submit stops the process before anything reclaims them.
            if let Err(what) = self.queues.submit(group, ride) {
                fault(SUBMIT_FAILED, what);
            }
            newest = group.value;
        }
        // Every value a record took has a list, so it is one of the groups'.
        let w = newest;
        crate::removal::upload_batch(w);
        self.signalled.store(w, Ordering::Release);
        self.closed.store(w, Ordering::Release);
        if !ready.is_empty() {
            self.held_sent(ready.len(), last + 1 - ready.len() as u64);
        }
        let completed = self.queue_completed();
        let mut submitted = self.submitted.lock().unwrap_or_else(|p| p.into_inner());
        while submitted.front().is_some_and(|s| s.value <= completed) {
            submitted.pop_front();
            count!(UPLOAD_REAPED);
        }
        submitted.push_back(Submitted { value: w, lists });
        w
    }

    /// Diagnostics builds only: the upload and engine clocks as one line,
    /// the oldest submitted values not completed and the engine queues'
    /// completed values ([`crate::measure::gpu_waits`]). Raw fence reads: a removed
    /// device shows as `u64::MAX`, which the caller discards.
    #[cfg(feature = "diagnostics")]
    pub(crate) fn clocks(&self) -> Clocks {
        let [raw, direct] = Engine::ALL.map(|engine| self.queues.passed(engine));
        let done = Engine::ALL.map(|engine| if self.queues.passed(engine) >= self.queues.issued(engine) { u64::MAX } else { self.queues.passed(engine) });
        let pending: Vec<PendingBatch> = self.submitted.try_lock().map_or_else(|_| Vec::new(), |s| s.iter().filter(|s| s.value > done[0].min(done[1])).take(16).map(Submitted::pending).collect());
        let engine = self.engine.get().and_then(Weak::upgrade).map(|e| e.stall_report()).unwrap_or_default();
        let (mut batches, mut queues) = (String::new(), String::new());
        upload_stall::write_pending(&mut batches, &pending);
        upload_stall::write_queues(&mut queues, &engine);
        let line = format!(
            "uploads upload_completed={raw} upload_direct_completed={direct} upload_signalled={} upload_open={} copy_clock={} held={:?} (records, value, sent, loads) pending={batches}| engine {queues}| {}",
            self.signalled(),
            self.open.load(Ordering::Acquire),
            self.completed_seen(Engine::Copy),
            self.loads.oldest(),
            engine.detail
        );
        Clocks { line, stuck: pending.iter().map(|p| p.value).collect(), engine: engine.queues.iter().map(|q| q.completed).collect() }
    }

    /// Waits until every submit in progress signalled.
    fn settle(&self) {
        if self.closed.load(Ordering::Acquire) > self.signalled.load(Ordering::Acquire) {
            drop(self.submit_lock());
        }
    }

    /// The oldest submitted value the GPU has not completed, if any.
    fn oldest_pending(&self) -> Option<u64> {
        let completed = self.queue_completed();
        let mut submitted = self.submitted.lock().unwrap_or_else(|p| p.into_inner());
        while submitted.front().is_some_and(|s| s.value <= completed) {
            submitted.pop_front();
            count!(UPLOAD_REAPED);
        }
        submitted.front().map(|s| s.value)
    }

    /// Waits on the CPU until the route of `engine` ran its lists up to
    /// `value` (a submitted value): back-pressure on a full staging ring and
    /// copy gates only. A card that stands still for `stall_ms` meanwhile is
    /// `upload-ring-stalled`. The bound times the GPU alone: nothing on the queue waits for a disk.
    fn wait_completed(&self, engine: Engine, value: u64, stall_ms: u32) -> Result<(), Refusal> {
        // A submit in progress signals at the end of its section.
        self.settle();
        self.queues.wait_while_moving(engine, value, stall_ms).map_err(|e| match e {
            Error::WaitUnsatisfied { step: crate::error::Step::DeviceLost, .. } => DEVICE_LOST,
            other => {
                tracing::error!(why = STAGE_STALLED.name(), step = other.step().name(), value, ?engine, "upload batch did not complete");
                self.report_stall(value);
                STAGE_STALLED
            }
        })
    }

    /// The [`STAGE_STALLED`] report ([`upload_stall`]): one error line
    /// with the upload clock, the pending submits and their GPU waits, every
    /// engine queue's clock and the open label/update waits.
    /// Cold: the failure path only.
    #[cold]
    #[inline(never)]
    fn report_stall(&self, value: u64) {
        let completed = self.queue_completed();
        let removed = self.queues.passed(Engine::Copy) == DEVICE_REMOVED_VALUE;
        let pending: Option<Vec<PendingBatch>> = self.submitted.try_lock().ok().map(|submitted| {
            submitted
                .iter()
                .filter(|s| s.value > completed)
                .take(16)
                .map(Submitted::pending)
                .collect()
        });
        let engine = self.engine.get().and_then(Weak::upgrade).map(|e| e.stall_report());
        let mut batches = String::new();
        match &pending {
            Some(p) => upload_stall::write_pending(&mut batches, p),
            None => batches.push_str("submitted-lock-busy"),
        }
        let mut queues = String::new();
        if let Some(e) = &engine {
            upload_stall::write_queues(&mut queues, e);
        }
        tracing::error!(
            why = STAGE_STALLED.name(),
            value,
            upload_completed = self.queues.passed(Engine::Copy),
            device_removed = removed,
            upload_direct_completed = self.queues.passed(Engine::Direct),
            upload_signalled = self.signalled.load(Ordering::Acquire),
            upload_open = self.open.load(Ordering::Acquire),
            upload_recorded = self.recorded.load(Ordering::Acquire),
            held = ?self.loads.oldest(),
            pending = %batches,
            queues = %queues,
            labels = %engine.as_ref().map_or("", |e| e.detail.as_str()),
            "upload stall report"
        );
        #[cfg(feature = "diagnostics")]
        if let Some(p) = &pending {
            super::upload_trace::print(&p.iter().take(2).map(|b| b.value).collect::<Vec<_>>());
        }
        if !removed {
            // A removal logs its own trail (`removal`).
            crate::measure::gpu_trail::log("upload-stall");
        }
    }
}

pub struct Uploader {
    device: ID3D12Device,
    timeline: Arc<UploadTimeline>,
    staging: Arc<SharedStaging>,
}

impl Uploader {
    /// An uploader whose direct route runs on `direct`, the title's queue.
    pub fn new(device: &ID3D12Device, direct: &Arc<DirectQueue>) -> crate::Result<Self> {
        let staging = SharedStaging::new(device).map_err(|_| crate::Error::Unsupported {
            step: crate::error::Step::CommittedResource,
            shape: "upload-ring",
        })?;
        let staging = Arc::new(staging);
        let timeline = Arc::new(UploadTimeline::new(device, Arc::clone(direct), Arc::clone(&staging))?);
        #[cfg(feature = "diagnostics")]
        crate::measure::gpu_waits::uploads(Arc::downgrade(&timeline));
        Ok(Self { device: device.clone(), timeline, staging })
    }

    pub fn device(&self) -> &ID3D12Device {
        &self.device
    }

    /// The staging ring's round on the heap reserve thread behind `wake`
    /// ([`SharedStaging::tend`]): spares made and segments destroyed there,
    /// not by the threads that upload.
    pub(super) fn staging_tender(&self, wake: Arc<super::alloc::reserve_thread::ReserveWake>) -> impl FnMut() + Send + 'static {
        self.staging.tended_by(wake);
        let (device, staging, timeline) = (self.device.clone(), Arc::clone(&self.staging), Arc::clone(&self.timeline));
        move || staging.tend(&device, || timeline.queue_completed())
    }

    /// The queues, fences and lanes the engine queues wait on.
    pub fn timeline(&self) -> &Arc<UploadTimeline> {
        &self.timeline
    }

    /// The fence that proves the upload `value`, and the value it reaches then.
    #[cfg(test)]
    pub(crate) fn proof_of(&self, value: u64) -> (&ID3D12Fence, u64) {
        let (engine, value) = Engine::of(value);
        (self.timeline.fence(engine), value)
    }

    /// The clocks of the two routes ([`UploadTimeline::completed`]): a proof is
    /// reached, and a resource free, when they passed its values.
    pub fn completed(&self) -> Visible {
        Visible { copy: self.timeline.completed(Engine::Copy), direct: self.timeline.completed(Engine::Direct) }
    }

    /// Whether the upload `value` ran, and every one below it on its route.
    pub fn reached(&self, value: u64) -> bool {
        let (engine, value) = Engine::of(value);
        value == 0 || self.timeline.completed(engine) >= value
    }

    /// The clock of the route `value` ran on, in the form of the values that
    /// route answers ([`UploadTimeline::ran`]). For the staging slots of the
    /// resources the CPU writes: no load goes into one, so their copies are
    /// never held, and [`Self::completed`] would make them wait for somebody
    /// else's disk. Not a proof of any other value.
    pub fn executed(&self, value: u64) -> u64 {
        let (engine, _) = Engine::of(value);
        engine.answer(self.timeline.ran(engine))
    }

    /// The clocks as last observed ([`UploadTimeline::completed_seen`]):
    /// never submits, locks or waits.
    pub fn completed_seen(&self) -> Visible {
        Visible { copy: self.timeline.completed_seen(Engine::Copy), direct: self.timeline.completed_seen(Engine::Direct) }
    }

    /// The newest value submitted.
    pub fn signalled(&self) -> u64 {
        self.timeline.signalled()
    }

    /// The newest value a record took and no submit signalled yet; 0 when
    /// none, nor for a held record. For diagnostics: a copy at this value has
    /// not executed.
    pub fn open_value(&self) -> u64 {
        let recorded = self.timeline.recorded.load(Ordering::Acquire);
        if recorded > self.timeline.signalled() { recorded } else { 0 }
    }

    /// Submits every recorded value now; answers the newest signalled value.
    pub fn flush(&self) -> Result<u64, Refusal> {
        self.timeline.submit()
    }

    /// Submits the recorded values if there are any (nothing otherwise);
    /// answers the newest signalled value.
    pub fn submit_open(&self) -> Result<u64, Refusal> {
        self.timeline.submit_pending()
    }

    /// Waits on the CPU until the copies recorded at `value` ran, unless the
    /// route's fence stands still for `stall_ms`; submits first when it is not signalled yet.
    /// For an engine decision that needs that copy done: its CPU writer gets the
    /// memory back (a CPU-written texture or buffer, the Bink decode gate), or its CPU
    /// reader the bytes. No other record's disk is waited for. Not reached is
    /// `STAGE_STALLED`.
    #[track_caller]
    pub fn wait_executed(&self, value: u64, stall_ms: u32) -> Result<(), Refusal> {
        let (engine, at) = Engine::of(value);
        if self.timeline.loads.holds(at) {
            return self.wait_copy(value, stall_ms);
        }
        if at == 0 || self.timeline.ran(engine) >= at {
            return Ok(());
        }
        if self.timeline.signalled() < at {
            self.timeline.submit_pending()?;
        }
        self.timeline.wait_completed(engine, at, stall_ms)
    }

    /// Waits on the CPU until every record at or below `value` on its route ran
    /// ([`Self::completed`]): the loads the held ones are behind first, as long
    /// as the disk takes, then the copies, as [`Self::wait_executed`] does.
    #[track_caller]
    pub fn wait_copy(&self, value: u64, stall_ms: u32) -> Result<(), Refusal> {
        let (engine, at) = Engine::of(value);
        if self.reached(value) {
            return Ok(());
        }
        self.timeline.land_upto(at)?;
        self.timeline.submit_pending()?;
        self.timeline.wait_completed(engine, at.max(self.timeline.loads.sent_upto(at)), stall_ms)?;
        // The clock as last observed says so too (the reports read that one).
        self.timeline.completed(engine);
        Ok(())
    }

    /// A staging lease that names no resource, for a test's own copies: the
    /// product names what it touches ([`Self::lease_for`]).
    #[cfg(test)]
    pub(crate) fn lease(&self, class: Class) -> StageLease<'_> {
        StageLease { uploader: self, class, keys: Vec::new(), bytes: 0, touches: 0, reads: false, orders: 0, regions: [Region::WHOLE; 2], engine: Engine::Direct }
    }

    /// Starts a submission's staging lease: reserve slices from it, then
    /// record the copies that read them with [`Self::record`]. For copies that
    /// write or read `region` of `resource` (the arguments of the copy calls
    /// the record makes), read by whom `class` says: the record
    /// waits on the CPU behind a load into it that is not proven yet (module
    /// doc, "Loads"), and is ordered with every other record naming
    /// `resource` (`upload_order`).
    pub fn lease_for(&self, resource: &ID3D12Resource, region: Region, class: Class) -> StageLease<'_> {
        StageLease { uploader: self, class, keys: Vec::new(), bytes: 0, touches: resource.as_raw() as usize, reads: false, orders: 0, regions: [region, Region::WHOLE], engine: Engine::Direct }
    }

    /// A staging slice. At the ring's bound (`upload-ring-full`) the
    /// recorded values are submitted and, while values are in flight, the oldest is
    /// waited (bounded, module doc "Back-pressure"), reclaimed and the
    /// request asked again. Full with nothing in flight gets a dedicated
    /// segment; a GPU that stands still for [`STALL_MS`] is
    /// `upload-ring-stalled`.
    pub(super) fn stage_alloc(&self, size: u64, align: u64) -> Result<Slice, Refusal> {
        self.stage_alloc_within(size, align, STALL_MS).inspect_err(|e| {
            tracing::error!(why = e.name(), size, "staging ring allocation failed");
        })
    }

    pub(super) fn stage_alloc_within(&self, size: u64, align: u64, stall_ms: u32) -> Result<Slice, Refusal> {
        match self.stage_try(size, align) {
            Err(why) if why == STAGE_FULL => {}
            other => return other,
        }
        // The lease's own earlier slices are untagged and stay held, as those
        // of a record behind a load; only submitted values can free space.
        self.timeline.submit()?;
        let drained = drain_until_fits(
            || self.stage_try(size, align),
            || self.timeline.oldest_pending(),
            |oldest| {
                count!(UPLOAD_RING_WAIT);
                Engine::ALL.into_iter().try_for_each(|engine| self.timeline.wait_completed(engine, oldest, stall_ms))
            },
        )?;
        match drained {
            Some(slice) => Ok(slice),
            None => self.stage_drained(size, align),
        }
    }

    fn stage_try(&self, size: u64, align: u64) -> Result<Slice, Refusal> {
        self.staging.alloc(&self.device, size, align, || self.timeline.queue_completed())
    }

    fn stage_drained(&self, size: u64, align: u64) -> Result<Slice, Refusal> {
        self.staging.alloc_drained(&self.device, size, align, self.timeline.queue_completed())
    }

    pub(super) fn stage_tag(&self, keys: &[(u64, u64)], value: u64) {
        self.staging.tag(keys, value);
    }

    /// Ring segments alive (for tests and telemetry).
    pub fn ring_segments(&self) -> usize {
        self.staging.segments()
    }

    /// A fence value for content the CPU already wrote into a mapped upload
    /// allocation (visible to every later submission): the newest submitted
    /// value, which needs no GPU work. The fence is born completed at a value
    /// ([`BORN`]), so there always is one and nothing is submitted for it.
    pub fn marker(&self) -> u64 {
        count!(UPLOAD_MARKER);
        self.timeline.signalled()
    }

    /// Records through `record` into this thread's lane and returns the
    /// record's value, which names its route (`DIRECT_ROUTE`): the proof the
    /// work completed once it is submitted.
    /// The slices of `lease` are tagged with it; a refusal before recording
    /// frees them at once. `record` returns the scratch the work writes,
    /// kept until the fence. Never waits for another recording thread.
    ///
    /// For a destination no engine list can have read yet (first content).
    /// A destination that already holds content is [`Self::record_overwrite`].
    ///
    /// `record` runs under the order section of the resources the lease
    /// names (`lease_for`, `StageLease::orders`) and its lane, never under a
    /// submit: two records naming one resource run one at a time and execute
    /// in that order (the texture state `record` reads and sets is ordered
    /// with the lists). `record` does every fallible check before its first
    /// list call: a refusal from it is the STRICT STOP `upload-faulted`.
    pub fn record(
        &self,
        lease: StageLease<'_>,
        record: impl FnOnce(&UploadList<'_>) -> Result<Option<Scratch>, Refusal>,
    ) -> Result<u64, Refusal> {
        self.record_inner(lease, || false, record)
    }

    /// [`Self::record`] for a destination that already holds content (module
    /// doc, "Overwrites"): ordered before every later engine submission,
    /// never behind an engine queue. Counted `upload/overwrite`.
    pub fn record_overwrite(
        &self,
        lease: StageLease<'_>,
        record: impl FnOnce(&UploadList<'_>) -> Result<Option<Scratch>, Refusal>,
    ) -> Result<u64, Refusal> {
        self.record_inner(lease, || true, record)
    }

    /// [`Self::record`] or [`Self::record_overwrite`], decided by `live`
    /// inside the order section of the lease's resources, right before
    /// `record` runs: whether the destination already holds content is read
    /// in the same critical section that gives it content, so two concurrent
    /// first uploads cannot both record as first content.
    pub fn record_live(
        &self,
        lease: StageLease<'_>,
        live: impl FnOnce() -> bool,
        record: impl FnOnce(&UploadList<'_>) -> Result<Option<Scratch>, Refusal>,
    ) -> Result<u64, Refusal> {
        self.record_inner(lease, live, record)
    }

    fn record_inner(
        &self,
        mut lease: StageLease<'_>,
        live: impl FnOnce() -> bool,
        record: impl FnOnce(&UploadList<'_>) -> Result<Option<Scratch>, Refusal>,
    ) -> Result<u64, Refusal> {
        timed!(UPLOAD_RECORD);
        count!(UPLOAD_BYTES, lease.bytes);
        if lease.class == Class::Streamed {
            count!(UPLOAD_STREAMED);
        }
        let timeline = &*self.timeline;
        let engine = lease.engine;
        let names = Names {
            resources: [lease.touches, lease.orders],
            regions: lease.regions,
            reads: [lease.reads, false],
            copies: engine == Engine::Copy,
        };
        let held::Place { mut lane, mut section, value, behind } = timeline.enter(&names);
        let made = Native(&self.device, timeline.queues.copy_on_direct());
        let (list, ticket) = match lane.list_for(&made, &timeline.order, &mut section, value, engine, || timeline.queue_completed()) {
            Ok(at) => at,
            Err(why) => {
                // The stop's report must find no lock of ours held.
                drop(section);
                drop(lane);
                fault(why, "lane")
            }
        };
        // A held record is owed at the value it will be sent at, not at this.
        if behind.is_none() {
            timeline.recorded.fetch_max(value, Ordering::AcqRel);
            if lease.class == Class::Visible {
                timeline.visible[engine.index()].fetch_max(value, Ordering::AcqRel);
            }
        }
        if live() {
            count!(UPLOAD_OVERWRITE);
        }
        let scratch = match record(&UploadList::new(list.raw(), engine)) {
            Ok(scratch) => scratch,
            Err(why) => {
                drop(section);
                drop(lane);
                fault(why, "record")
            }
        };
        section.mark(value, ticket, engine);
        if behind.is_none() {
            // A held one books it when it is sent (`Order::sent`).
            timeline.order.behind(value, engine, section.after(value, engine));
        }
        // SAFETY: the caller's resources, live while it records.
        #[cfg(feature = "diagnostics")]
        unsafe {
            super::upload_trace::note(value, ticket, engine, lease.reads, lease.touches, lease.orders, lease.bytes);
        }
        let due = lane.note(lease.bytes, scratch);
        if let Some(behind) = behind {
            count!(UPLOAD_HELD);
            // Before the shards and the submit lock go: a later record of the
            // resource finds it, and no value at or above its own is
            // signalled before the clock knows it.
            timeline.loads.hold(Held::new(value, behind, &names, lease.class == Class::Visible, std::mem::take(&mut lease.keys)));
            return Ok(engine.answer(value));
        }
        drop(section);
        drop(lane);
        // A lease without slices (a copy between resources) takes no
        // staging lock.
        if !lease.keys.is_empty() {
            self.stage_tag(&lease.keys, value);
            lease.keys.clear();
        }
        if due {
            timeline.try_submit();
        }
        Ok(engine.answer(value))
    }

    /// Submitted values in flight (for tests and telemetry).
    pub fn in_flight(&self) -> usize {
        self.timeline.submitted.lock().unwrap_or_else(|p| p.into_inner()).len()
    }
}

mod asked;
pub use asked::COUNTERS as LOOK_COUNTERS;
#[path = "upload_held.rs"]
mod held;
