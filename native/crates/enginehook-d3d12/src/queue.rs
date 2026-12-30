//! The command queues the backend owns: one direct queue for graphics and
//! compute work, one copy queue for transfers. The console device also makes
//! four async compute queues of its own through this same [`Queue`] type.
//!
//! The kind is in the type. A transfer never reaches the direct queue and a
//! draw never reaches the copy queue; the constructor reads the kind from the
//! type, not from a caller argument. Both are plain D3D12 queues
//! (`D3D12_COMMAND_LIST_TYPE_DIRECT` and `D3D12_COMMAND_LIST_TYPE_COPY`).
//!
//! A queue submits command lists the caller has already closed. It does not
//! build lists, reset allocators or decide what a list contains: those are the
//! plan's work. [`Queue::execute`] is the only submission path, and it refuses
//! an empty call by name rather than silently accepting it.
//!
//! [`Queue::create_fence`] makes a [`Fence`] owned by this queue and bound to
//! its kind: only the queue that created it raises its values, and the fences
//! a direct queue raises can never be waited on as a copy's completion.

use std::marker::PhantomData;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE, D3D12_COMMAND_LIST_TYPE_COMPUTE, D3D12_COMMAND_LIST_TYPE_COPY,
    D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_QUEUE_DESC, D3D12_COMMAND_QUEUE_PRIORITY_NORMAL,
    ID3D12CommandList, ID3D12CommandQueue, ID3D12Device,
};

use crate::error::{hr, Error, Result, Step};

enginehook_telemetry::counters! {
    // `ExecuteCommandLists` calls; units are the lists they submit.
    pub SUBMITS = "queue/execute";
    // Time inside the host `ExecuteCommandLists` (all queues).
    pub EXECUTE_TIME = "queue/execute-time";
    // Time inside the host queue and fence `Signal` calls.
    pub SIGNAL_TIME = "queue/signal-time";
    // The title's own `Signal`, the whole slot.
    pub TITLE_SIGNAL_TIME = "queue/title-signal-time";
    // Time inside the host queue `Wait` calls (a GPU wait: the CPU part is
    // the driver's bookkeeping).
    pub GPU_WAIT_TIME = "queue/gpu-wait-time";
    // `Signal` calls by source, each timed. The direct queue's clock, a compute queue's clock, the two upload fences, and the
    // DirectStorage `EnqueueSignal`. `idle`: values a compute queue signalled
    // with no work to move its clock (untimed, also in the queue's own).
    pub SIGNAL_ORDER_DIRECT = "sync/signal-order-direct";
    pub SIGNAL_ORDER_COMPUTE = "sync/signal-order-compute";
    pub SIGNAL_ORDER_IDLE = "sync/signal-order-idle";
    pub SIGNAL_UPLOAD_COPY = "sync/signal-upload-copy";
    pub SIGNAL_UPLOAD_DIRECT = "sync/signal-upload-direct";
    pub SIGNAL_STORAGE = "sync/signal-storage";
    // Queue `Wait`s by source: an engine queue on another (a label), an
    // engine queue on the uploads of the copy and of the direct route, the
    // two routes on each other.
    pub WAIT_QUEUE = "sync/wait-queue";
    pub WAIT_UPLOAD = "sync/wait-upload";
    pub WAIT_UPLOAD_DIRECT = "sync/wait-upload-direct";
    pub WAIT_UPLOAD_DIRECT_ON_COPY = "sync/wait-upload-direct-on-copy";
    pub WAIT_UPLOAD_COPY_ON_DIRECT = "sync/wait-upload-copy-on-direct";
    // Label waits lists named, issued or already met by the queue.
    pub LABEL_WAITS_NAMED = "sync/label-waits-named";
    // Label writes (units: those of a label no list had named a wait on).
    pub LABEL_SIGNALS_UNWAITED = "sync/label-signals-unwaited";
    // Clock signals inside a submission, by what followed (see
    // `console::queue::inner_signals`); units: those of the direct queue.
    pub INNER_JOIN_UNWAITED = "sync/inner-signal-join-unwaited";
    pub INNER_JOIN_WAITED = "sync/inner-signal-join-waited";
    pub INNER_ALONE = "sync/inner-signal-alone";
}
use crate::fence::Fence;

/// What a queue accepts. The direct queue also runs compute work, as every
/// console direct queue did; the copy queue runs transfers only.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum QueueKind {
    /// Graphics and compute work.
    Direct,
    /// Async compute work.
    Compute,
    /// Transfers and fence signals only.
    Copy,
}

impl QueueKind {
    /// The queue's stable name, lowercase with hyphens.
    pub const fn name(self) -> &'static str {
        match self {
            QueueKind::Direct => "direct",
            QueueKind::Compute => "compute",
            QueueKind::Copy => "copy",
        }
    }

    /// The D3D12 command list type the queue executes.
    pub const fn command_list_type(self) -> D3D12_COMMAND_LIST_TYPE {
        match self {
            QueueKind::Direct => D3D12_COMMAND_LIST_TYPE_DIRECT,
            QueueKind::Compute => D3D12_COMMAND_LIST_TYPE_COMPUTE,
            QueueKind::Copy => D3D12_COMMAND_LIST_TYPE_COPY,
        }
    }
}

/// A type-level [`QueueKind`].
pub trait QueueKindTag: sealed::Sealed {
    /// The runtime kind this tag stands for.
    const KIND: QueueKind;
}

/// The tag for [`QueueKind::Direct`].
pub struct Direct;
/// The tag for [`QueueKind::Compute`].
pub struct Compute;
/// The tag for [`QueueKind::Copy`].
pub struct Copy;

mod sealed {
    /// Closed, so only the backend's own tags implement [`super::QueueKindTag`].
    pub trait Sealed {}
}

impl sealed::Sealed for Direct {}
impl sealed::Sealed for Compute {}
impl sealed::Sealed for Copy {}

impl QueueKindTag for Direct {
    const KIND: QueueKind = QueueKind::Direct;
}

impl QueueKindTag for Compute {
    const KIND: QueueKind = QueueKind::Compute;
}

impl QueueKindTag for Copy {
    const KIND: QueueKind = QueueKind::Copy;
}

/// The direct queue.
pub type DirectQueue = Queue<Direct>;
/// An async compute queue.
pub type ComputeQueue = Queue<Compute>;
/// The copy queue.
pub type CopyQueue = Queue<Copy>;

/// A command queue of a fixed kind.
pub struct Queue<K: QueueKindTag> {
    queue: ID3D12CommandQueue,
    /// The measuring build's timestamp brackets (`gpu_time`), set once.
    #[cfg(feature = "telemetry")]
    timer: std::sync::OnceLock<crate::measure::gpu_time::QueueTimer>,
    _kind: PhantomData<K>,
}

impl<K: QueueKindTag> Queue<K> {
    /// Creates the queue on `device` with normal priority and no flags.
    pub fn create(device: &ID3D12Device) -> Result<Self> {
        let desc = D3D12_COMMAND_QUEUE_DESC {
            Type: K::KIND.command_list_type(),
            Priority: D3D12_COMMAND_QUEUE_PRIORITY_NORMAL.0,
            Flags: Default::default(),
            NodeMask: 0,
        };
        let _doing = enginehook_telemetry::doing::enter(enginehook_telemetry::doing::Doing::Queue);
        let queue: ID3D12CommandQueue =
            hr(Step::QueueCreation, unsafe { device.CreateCommandQueue(&desc) })?;
        #[cfg(feature = "diagnostics")]
        crate::measure::debug_name::set(&queue, format_args!("{} queue", K::KIND.name()));
        Ok(Queue {
            queue,
            #[cfg(feature = "telemetry")]
            timer: std::sync::OnceLock::new(),
            _kind: PhantomData,
        })
    }

    /// Times every later execute on the GPU as `lane` (`gpu_time`): only in
    /// the measuring build; otherwise nothing. A copy queue stays untimed
    /// (its timestamps need their own heap type). A second call is ignored.
    #[inline]
    pub fn time_gpu(&self, device: &ID3D12Device, lane: crate::measure::gpu_time::Lane) {
        #[cfg(feature = "telemetry")]
        if K::KIND != QueueKind::Copy && self.timer.get().is_none() {
            if let Some(timer) = crate::measure::gpu_time::QueueTimer::create(device, &self.queue, K::KIND.command_list_type(), lane) {
                let _ = self.timer.set(timer);
            }
        }
        #[cfg(not(feature = "telemetry"))]
        let _ = (device, lane);
    }

    /// Adopts an existing queue of kind `K` instead of creating a second one.
    ///
    /// The kind is checked against the queue's own description; a queue of
    /// another kind is refused [`Error::Unsupported`] at
    /// [`Step::QueueCreation`] named `queue-kind`.
    pub fn from_raw(queue: ID3D12CommandQueue) -> Result<Self> {
        let desc = unsafe { queue.GetDesc() };
        check_queue_kind(K::KIND, desc.Type)?;
        Ok(Queue {
            queue,
            #[cfg(feature = "telemetry")]
            timer: std::sync::OnceLock::new(),
            _kind: PhantomData,
        })
    }

    /// The queue's kind.
    pub const fn kind(&self) -> QueueKind {
        K::KIND
    }

    /// The host queue handle, for a host API that takes a queue.
    pub fn raw(&self) -> &ID3D12CommandQueue {
        &self.queue
    }

    /// Submits closed command lists in order.
    ///
    /// The caller passes the slice the host call takes, so no list is cloned,
    /// added to or released per submission. The backend does not close a list
    /// and does not check that one is closed: closing is the plan's work, and a
    /// list that is still open is a plan fault, not something the backend
    /// repairs. An empty submission has no host meaning and is refused by name.
    pub fn execute(&self, lists: &[Option<ID3D12CommandList>]) -> Result<()> {
        if lists.is_empty() {
            return Err(Error::Unsupported {
                step: Step::Execute,
                shape: "empty-execute",
            });
        }
        crate::console::queue::ledger::executed(&self.queue, lists);
        enginehook_telemetry::count!(SUBMITS, lists.len());
        #[cfg(feature = "telemetry")]
        lists.iter().flatten().for_each(|list| crate::descriptor::shared_census::executed(windows::core::Interface::as_raw(list) as usize));
        enginehook_telemetry::executed(lists.len());
        crate::removal::submitted(&self.queue, K::KIND.command_list_type().0, lists);
        #[cfg(feature = "diagnostics")]
        crate::measure::gpu_waits::execute(&self.queue, lists.len());
        #[cfg(feature = "telemetry")]
        if let Some(timer) = self.timer.get() {
            let _doing = enginehook_telemetry::doing::enter(enginehook_telemetry::doing::Doing::Submit);
            enginehook_telemetry::timed!(EXECUTE_TIME, timer.execute(&self.queue, lists));
            return Ok(());
        }
        let _doing = enginehook_telemetry::doing::enter(enginehook_telemetry::doing::Doing::Submit);
        enginehook_telemetry::timed!(EXECUTE_TIME, unsafe { self.queue.ExecuteCommandLists(lists) });
        Ok(())
    }

    /// Creates, on `device`, a fence owned by this queue. Its kind is the
    /// queue's kind and only this queue raises its values.
    pub fn create_fence(&self, device: &ID3D12Device) -> Result<Fence<K>> {
        Fence::create(device, &self.queue, 0)
    }

    /// [`Self::create_fence`] with `value` already completed; the first signal
    /// is above it.
    pub fn create_fence_at(&self, device: &ID3D12Device, value: u64) -> Result<Fence<K>> {
        Fence::create(device, &self.queue, value)
    }
}

/// Checks that an adopted queue's description has the requested kind.
fn check_queue_kind(kind: QueueKind, actual: D3D12_COMMAND_LIST_TYPE) -> Result<()> {
    if actual != kind.command_list_type() {
        return Err(Error::Unsupported {
            step: Step::QueueCreation,
            shape: "queue-kind",
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_COMMAND_LIST_TYPE_BUNDLE, D3D12_COMMAND_LIST_TYPE_COMPUTE,
        D3D12_COMMAND_LIST_TYPE_VIDEO_DECODE,
    };

    #[test]
    fn check_queue_kind_accepts_only_the_matching_kind() {
        assert!(check_queue_kind(QueueKind::Direct, D3D12_COMMAND_LIST_TYPE_DIRECT).is_ok());
        assert!(check_queue_kind(QueueKind::Copy, D3D12_COMMAND_LIST_TYPE_COPY).is_ok());
        for wrong in [D3D12_COMMAND_LIST_TYPE_COMPUTE, D3D12_COMMAND_LIST_TYPE_VIDEO_DECODE] {
            for kind in [QueueKind::Direct, QueueKind::Copy] {
                let Err(Error::Unsupported {
                    step: Step::QueueCreation,
                    shape: "queue-kind",
                }) = check_queue_kind(kind, wrong)
                else {
                    panic!("wrong queue kind was not refused by name");
                };
            }
        }
        let Err(Error::Unsupported {
            step: Step::QueueCreation,
            shape: "queue-kind",
        }) = check_queue_kind(QueueKind::Direct, D3D12_COMMAND_LIST_TYPE_COPY)
        else {
            panic!("copy queue adopted as direct was not refused by name");
        };
        let Err(Error::Unsupported {
            step: Step::QueueCreation,
            shape: "queue-kind",
        }) = check_queue_kind(QueueKind::Copy, D3D12_COMMAND_LIST_TYPE_DIRECT)
        else {
            panic!("direct queue adopted as copy was not refused by name");
        };
        assert_eq!(
            check_queue_kind(QueueKind::Direct, D3D12_COMMAND_LIST_TYPE_BUNDLE).unwrap_err().name(),
            "unsupported-shape"
        );
    }
}
