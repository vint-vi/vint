//! The console command queue: the object the title's direct queue is, with the
//! console table in front of the one native
//! [`DirectQueue`](crate::queue::DirectQueue) and the one frame host's fence
//! order. The same object answers the four async compute queues the console
//! device makes (device slot `0x180`): each is a real native
//! [`ComputeQueue`](crate::queue::ComputeQueue) with its own fence order
//! ([`ComputeOrder`]), which proves the lists it executes.
//!
//! The submit thread executes through slot `0x118` with `rcx=queue`, `edx=count`, `r8=&lists`, `r9` = the value (the
//! per-submit/frame token), the flags word on the stack (`3` for the batch). The display record follows the token at `+0x8`; this
//! object never reads it.
//!
//! # The contract
//!
//! - **Result**: the title's queue object executes the native console lists the
//!   device made, and the host fence the one [`FrameHost`] owns proves the
//!   submission. Observation: a submitted batch is closed, executed and its
//!   value handed to the frame host, which checks that it is a real one.
//! - **Decision**: queue slot `0x118` `ExecuteCommandLists2X`. The token is the
//!   engine's current frame token (the documented `r9`), the flags word must be
//!   one of the two documented values (`0`, `3`), the list count and array are
//!   the call's own, and each list's kind is read from the console list
//!   object's documented `Type` field.
//! - **Object**: one console queue: a `#[repr(C)]` [`ConsoleQueue`] whose head
//!   is the [`Object`] base, carrying the native queue (the app's one direct
//!   queue, or one of the four async compute queues), the one frame host's
//!   order for the direct queue, the compute queue's own [`ComputeOrder`] for a
//!   compute queue, and the bounded registry of live lists the device created.
//!   No wait event and no second list state machine. A compute queue never uses
//!   the direct queue's frame order.
//! - **Allocation**: the box [`create`] makes, held by the one console device
//!   (see [`crate::console::device`]) with one reference; every hand-out adds
//!   one. Slot `0x10` is [`object::release_boxed`], which frees the box on its
//!   final release and drops its queue and order handles there.
//! - **Completion**: the wrapper closes each submitted native list exactly once
//!   (the title's creation-time `Close` is only the console flag), submits the
//!   uploader's open batch, and puts the closed batch on the queues' timeline
//!   ([`EngineTimeline`]). A **direct** batch hands the value it got to
//!   [`FrameHost::submitted_token`]; a **compute** batch records the value of
//!   the compute queue's own fence ([`ComputeOrder::submit`]), and the lists
//!   adopt that queue's order. A batch whose proof fails after the execute is
//!   the census `unproven_submissions` and a named `STRICT STOP`; nothing is
//!   silent. The compute `token` argument is the console call's own and is not
//!   a frame-host generation token.
//! - **Retirement**: the queue records each pool list's submission value on
//!   the list itself ([`ConsoleList::mark_submitted`]); the title's own
//!   `ResetX` (list slot `0x458`, onto an allocator from its own pool, idle by
//!   its own fence rotation) clears it. A pool list submitted again without
//!   that reset is `console-list-not-reopened`. The five frame lists are
//!   sealed by their creation `Close` and re-executed every frame as they are
//!   (no close, no value, no reopen). The present hands its copy's value to
//!   [`FrameOrder::presented`] with the plane's frame token. No counter is cleared, decremented or timed out here.
//! - **Failure**: every unported shape is a named `STRICT STOP`, never an
//!   HRESULT the title ignores: `console-fence`, `fence-signal`, the present
//!   refusals of [`present`],
//!   the suspend refusals of [`suspend`], `queue-kind`, `queue-priority`, `queue-flags`,
//!   `queue-node-mask`, `queue-iid`, `submit-token`, `empty-execute`,
//!   `submit-lists`, `execute-flags`, `null-list`, `foreign-list`,
//!   `duplicate-list`, `list-kind`, `console-list-faulted`,
//!   `console-list-native-missing`, `list-close`,
//!   `console-list-not-reopened`, the two of [`ahead`], and the frame host's own name after a failed proof. The process stops; it
//!   never continues into a half-built queue.

use std::sync::Arc;

use enginehook_core::point::QueueId;
use windows::Win32::Graphics::Direct3D12::ID3D12CommandQueue;

use crate::error::{Error, Result, Step};
use crate::fence::Submit;
use crate::frame::{FrameHost, FrameRefusal};
use crate::object::{self, Iid, Object, This};
use crate::queue::{ComputeQueue, DirectQueue};

mod ahead;
mod clocks;
mod direct_lists;
mod key_slots;
mod open_lists;
pub use ahead::{bind_look_ahead, Look, LookAhead, NextGroup, AHEAD_LISTS, COUNTERS as AHEAD_COUNTERS};
pub(crate) use open_lists::{compute_list_opened, direct_list_opened, list_gone};
pub use direct_lists::{DirectLists, DIRECT_LISTS, DIRECT_LISTS_FULL};
pub use open_lists::{OpenLists, OPEN_LISTS, OPEN_LISTS_FULL};
pub use clocks::{ComputeOrder, EngineClocks, RetireClocks, QueueOrder, COMPUTE_CLOCKS};

pub const QUEUE_IID: Iid = object::guid(
    0x0ec870a6,
    0x5d7e,
    0x4c22,
    [0x8c, 0xfc, 0x5b, 0xaa, 0xe0, 0x76, 0x16, 0xed],
);

/// The interfaces this object serves: the console queue only. The IID gate is
/// [`object::is`], which serves `IUnknown` above these.
pub const QUEUE_IIDS: [Iid; 1] = [QUEUE_IID];

/// The submit thread's batch flags word.
pub const EXECUTE_FLAGS_BATCH: u32 = 3;
/// The engine's flags word.
pub const EXECUTE_FLAGS_SINGLE: u32 = 0;

/// The submission's named refusals, as the census prints them.
pub const REFUSALS: [&str; 14] = [
    "console-fence",
    "fence-signal",
    "submit-token",
    "empty-execute",
    "submit-lists",
    "submit-count",
    "execute-flags",
    "null-list",
    "foreign-list",
    "duplicate-list",
    "list-kind",
    "console-list-faulted",
    "console-list-native-missing",
    "console-list-not-reopened",
];

/// The object's table length: the console queue's own table inside the object
/// base's 160-entry table.
const QUEUE_SLOTS: usize = object::console_slots::QUEUE;

/// The queue's byte offsets.
pub mod slot {
    /// `IUnknown::Release`.
    pub const RELEASE: usize = 0x10;
    /// `Signal(fence, value)`.
    pub const SIGNAL: usize = 0x80;
    /// `GetTimestampFrequency(out)`.
    pub const TIMESTAMP_FREQUENCY: usize = 0x90;
    /// `SuspendX(flags)`.
    pub const SUSPEND_X: usize = 0xb8;
    /// `ResumeX()`.
    pub const RESUME_X: usize = 0xc0;
    /// `PresentX(planes, plane_parameters, parameters)`.
    pub const PRESENT_X: usize = 0x100;
    /// `ExecuteCommandLists2X(count, lists, token, flags)`.
    pub const EXECUTE_X: usize = 0x118;
}

// Every constant has the expected offset and fits the table.
const _: () = assert!(slot::RELEASE == 0x10);
const _: () = assert!(slot::SIGNAL == 0x80);
const _: () = assert!(slot::TIMESTAMP_FREQUENCY == 0x90);
const _: () = assert!(slot::SUSPEND_X == 0xb8);
const _: () = assert!(slot::RESUME_X == 0xc0);
const _: () = assert!(slot::PRESENT_X == 0x100);
const _: () = assert!(slot::EXECUTE_X == 0x118);
const _: () = assert!(slot::EXECUTE_X / 8 < QUEUE_SLOTS);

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
        "console/queue",
        enginehook_contract::refusal::Refusal::new(shape),
        fields,
    )
}


/// The frame host's fence order, as the queue wrapper needs it: one value
/// allocation per submission, and the check that a batch's and the present
/// copy's values are real ones.
///
/// The one implementer is [`FrameHost`]: the values are its own timeline's;
/// it keeps nothing per frame. A device-free test may
/// supply its own order to prove the wrapper's ordering and retirement.
pub trait FrameOrder: Send + Sync {
    /// Submits `work` in the direct queue's order and answers its value, the
    /// submission's proof ([`FenceTimeline::submit`](crate::fence::FenceTimeline::submit)).
    fn submit(&self, work: &Submit<'_, '_>, booked: &mut dyn FnMut(u64)) -> Result<u64>;

    /// Signals the order's next value with no work.
    fn signal_next(&self) -> Result<u64> {
        self.submit(&Submit::Signal, &mut |_| {})
    }

    /// A batch of the frame `token` names was submitted at `value`: refused
    /// by the frame host's own name when the token or the value is none.
    fn submitted(&self, token: u64, value: u64) -> Result<()>;

    /// The present copy of the frame `token` names (the plane's `+0x00` frame
    /// token) was submitted at `value`, its own order value: refused by the
    /// frame host's own name when the token or the value is none.
    fn presented(&self, token: u64, value: u64) -> Result<()>;

    /// Signals the order's next value with no work and waits, bounded by
    /// [`suspend::SUSPEND_DRAIN_MS`], until the fence reaches it: every
    /// submission this order proved before is complete (`SuspendX`). An order
    /// with no fence to wait on refuses by name.
    fn drain(&self) -> Result<()> {
        suspend::drain_unported()
    }
}

impl FrameOrder for FrameHost {
    fn submit(&self, work: &Submit<'_, '_>, booked: &mut dyn FnMut(u64)) -> Result<u64> {
        FrameHost::submit(self, work, booked)
    }

    fn submitted(&self, token: u64, value: u64) -> Result<()> {
        FrameHost::submitted_token(self, token, value).map_err(|why| Error::Unsupported {
            step: Step::Execute,
            shape: proof_shape(why),
        })
    }

    fn presented(&self, token: u64, value: u64) -> Result<()> {
        FrameHost::presented(self, token, value).map_err(|why| Error::Unsupported {
            step: Step::Present,
            shape: proof_shape(why),
        })
    }

    fn drain(&self) -> Result<()> {
        let value = FrameHost::signal_next(self)?;
        self.timeline().wait_for(value, suspend::SUSPEND_DRAIN_MS)
    }
}

/// The named shape of a frame-host refusal, kept as its own name.
fn proof_shape(why: FrameRefusal) -> &'static str {
    why.name()
}

impl ConsoleQueue {
    /// The queue as the timeline names it.
    fn id(&self) -> QueueId {
        self.compute.as_ref().map_or(QueueId::Direct, |order| order.queue())
    }

    /// Whether the compute queue's own fence reached `value`, bounded, for a
    /// device test's completion check.
    #[cfg(test)]
    pub(crate) fn compute_reached_for_test(&self, value: u64) -> bool {
        self.compute
            .as_ref()
            .is_some_and(|order| order.wait_for_test(value))
    }
}

/// The native queue behind a console queue object.
///
/// The direct queue is the app's one frame queue and carries the frame host's
/// order. The four async compute queues the console device makes are real host
/// compute queues but have no frame order: their submission contract is not
/// ported yet, so their submit slot is a named stop.
pub(crate) enum NativeQueue {
    /// The app's one direct queue (the frame queue).
    Direct(Arc<DirectQueue>),
    /// One of the console device's four async compute queues.
    Compute(Arc<ComputeQueue>),
}

impl NativeQueue {
    /// The host queue, for the slots that answer from the queue itself.
    fn raw(&self) -> &ID3D12CommandQueue {
        match self {
            Self::Direct(queue) => queue.raw(),
            Self::Compute(queue) => queue.raw(),
        }
    }
}

/// The console queue object the title holds.
///
/// The head is the [`Object`] base; everything after it is native state the
/// title never sees.
#[repr(C)]
pub struct ConsoleQueue {
    object: Object,
    /// The native queue this object answers for: the app's one direct queue,
    /// or one of the device's four async compute queues.
    queue: NativeQueue,
    /// The one frame host's order for the direct queue; `None` for a compute
    /// queue.
    order: Option<Arc<dyn FrameOrder>>,
    /// The compute queue's own fence order: the completion proof for the lists
    /// it executes. `None` for the direct queue.
    compute: Option<Arc<ComputeOrder>>,
    /// The device's engine clocks, over the timeline of its queues.
    clocks: Arc<EngineClocks>,
    /// The live frame lists this queue's device created, bounded. The queue
    /// adds one reference per entry and drops it with the registry. No entry
    /// is added per frame.
    live: crate::locks::TimedMutex<LiveLists>,
    /// Set between `SuspendX` and `ResumeX`: a submission then is refused.
    suspension: suspend::Suspension,
    /// The title's group that went with the one before it, until the title's
    /// own call for it.
    ahead: ahead::Ahead,
}

// The object base must be the box's first field: `release_boxed` forms the box
// from the header's address.
const _: () = assert!(std::mem::offset_of!(ConsoleQueue, object) == 0);

/// Creates one console queue box around `queue` and `order`, with one
/// reference. The one console device owns that reference.
pub(crate) fn create(
    queue: Arc<DirectQueue>,
    order: Arc<dyn FrameOrder>,
    clocks: Arc<EngineClocks>,
) -> *mut ConsoleQueue {
    let console = ConsoleQueue {
        object: Object::new(&TABLE),
        queue: NativeQueue::Direct(queue),
        order: Some(order),
        compute: None,
        clocks,
        live: crate::locks::TimedMutex::new(&crate::locks::QUEUE_LIVE, LiveLists::default()),
        suspension: suspend::Suspension::default(),
        ahead: ahead::Ahead::default(),
    };
    let handle: This = object::boxed(console);
    object::add_ref(handle);
    handle.cast_mut().cast::<ConsoleQueue>()
}

/// Creates one console queue box around one async compute queue, with one
/// reference the console device owns.
///
/// A compute queue is a real host `ID3D12CommandQueue` of type COMPUTE. It
/// answers `Signal`, `GetTimestampFrequency`, `ExecuteCommandLists2X` and
/// `Release`; its submission is proven by [`ComputeOrder`], the queue's own
/// fence, never by the direct queue's frame order.
pub(crate) fn create_compute(
    queue: Arc<ComputeQueue>,
    order: Arc<ComputeOrder>,
) -> *mut ConsoleQueue {
    let console = ConsoleQueue {
        object: Object::new(&TABLE),
        queue: NativeQueue::Compute(queue),
        order: None,
        clocks: Arc::clone(order.clocks()),
        compute: Some(order),
        live: crate::locks::TimedMutex::new(&crate::locks::QUEUE_LIVE, LiveLists::default()),
        suspension: suspend::Suspension::default(),
        ahead: ahead::Ahead::default(),
    };
    let handle: This = object::boxed(console);
    object::add_ref(handle);
    handle.cast_mut().cast::<ConsoleQueue>()
}

mod clock;
pub use clock::QueueClock;
mod engine_timeline;
pub use engine_timeline::EngineTimeline;
pub use engine_timeline::COUNTERS as CLOCK_COUNTERS;
pub(crate) mod ledger;
#[cfg(any(test, feature = "telemetry"))]
mod inner_signals;
mod timeline_host;
pub(crate) use timeline_host::EngineQueue;
mod timeline_report;
mod present;
mod registry;
mod slots;
pub(crate) mod submission;
mod suspend;
pub use suspend::{SUSPEND_DRAIN_MS, SUSPEND_FLAGS, SUSPEND_REFUSALS};
pub use registry::{LiveLists, LIVE_LISTS};
use slots::stop_for;
pub use slots::TABLE;
pub use submission::{submit_shape, unproven_submissions};
#[cfg(test)]
pub(crate) use submission::Submitted;
#[cfg(test)]
use slots::{
    execute_command_lists_2x, present_x, resume_x, signal, suspend_x,
    timestamp_frequency,
};
#[cfg(test)]
use crate::object::{Table, HRESULT};
#[cfg(test)]
use submission::{named, close_all, gate_all, mark_all, run_submission, submit_batch};
pub use present::{decode_planes, PlaneSource, PLANE_STRIDE};

#[cfg(test)]
mod tests;
#[cfg(test)]
#[path = "queue/tests_suspend.rs"]
mod tests_suspend;
#[cfg(test)]
#[path = "queue/tests_upload_cycle.rs"]
mod tests_upload_cycle;
#[cfg(test)]
#[path = "queue/tests_empty.rs"]
mod tests_empty;
#[cfg(test)]
#[path = "queue/tests_labels.rs"]
mod tests_labels;
#[cfg(test)]
#[path = "queue/tests_bench_submit.rs"]
mod tests_bench_submit;
