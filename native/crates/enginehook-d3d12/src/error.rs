//! The backend's one failure type.
//!
//! A host operation that cannot run answers the variant whose name says what
//! was missing. There is no soft error, no retry with a different device, no
//! fallback adapter and no "original if unavailable" branch: the caller either
//! receives the host object or the named reason it does not exist.
//!
//! The [`windows`] error code is kept as a field so a reader can match the
//! host's own answer, but the variant name is what the product reports. An
//! HRESULT is shown as hex and its symbolic name from a fixed table
//! (`0x80070057:E_INVALIDARG`), never as the host's message-table text, which
//! would differ between machines.

use std::fmt;

/// Where a failure happened: which host operation was being performed.
///
/// The step is carried by [`Error::Hr`], [`Error::Unsupported`] and
/// [`Error::WaitUnsatisfied`] so a report names the operation that failed, not
/// only the host's code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Step {
    /// Loading the Direct3D 12 entry point.
    D3d12EntryPoint,
    /// Creating the DXGI factory.
    DxgiFactory,
    /// Creating or attaching to the D3D12 debug layer.
    DebugLayer,
    /// The debug layer was configured but its message queue could not be
    /// obtained, so the configured layer would emit messages unread.
    DebugMessageQueue,
    /// Enumerating adapters from the factory.
    AdapterEnumeration,
    /// Choosing the adapter the caller named.
    AdapterSelection,
    /// Querying an adapter's description.
    AdapterDescription,
    /// Creating the D3D12 device on the selected adapter.
    DeviceCreation,
    /// The device reports a feature level below the one required.
    FeatureLevel,
    /// Querying the device's D3D12 options.
    DeviceOptions,
    /// Reading the card's budget or the host's own memory readings.
    MemoryBudget,
    /// Reading the host's physical and commit memory.
    HostMemory,
    /// A residency decision: make resident, evict, or a queued request and the
    /// wait that proves it finished.
    Residency,
    /// Setting a residency priority on a pageable object.
    ResidencyPriority,
    /// Creating a command queue.
    QueueCreation,
    /// Submitting command lists to a queue.
    Execute,
    /// Creating a command allocator.
    AllocatorCreation,
    /// Resetting a command allocator for its next list.
    AllocatorReset,
    /// Creating a command list.
    CommandListCreation,
    /// Resetting a command list onto an allocator.
    CommandListReset,
    /// Closing a command list so a queue can execute it.
    CommandListClose,
    /// Recording a command on a command list: binding state, drawing,
    /// dispatching, setting targets, barriers and copies.
    CommandListRecording,
    /// Creating a fence.
    FenceCreation,
    /// Signalling a fence from a queue.
    FenceSignal,
    /// Reading a fence's completed value.
    FenceValue,
    /// Asking a fence to raise the wait event.
    FenceEvent,
    /// Waiting for the fence's wait event.
    FenceWait,
    /// A fence read answered the device-lost value: the device that owned the
    /// fence was removed, so no value it reports proves that work finished.
    DeviceLost,
    /// Creating the wait event.
    WaitEventCreation,
    /// Creating a heap.
    Heap,
    /// Creating a descriptor heap.
    DescriptorHeap,
    /// Creating a root signature from its serialized blob.
    RootSignature,
    /// Creating a pipeline state object.
    Pipeline,
    /// Creating or building a ray-tracing acceleration structure.
    AccelerationStructure,
    /// Creating a committed resource.
    CommittedResource,
    /// Mapping a CPU-readable resource.
    Map,
    /// Creating a swap chain for a window, or taking one of its images.
    SwapChain,
    /// Showing a presented image.
    Present,
    /// Resizing a swap chain's images.
    Resize,
    /// A host object a plan named is null: there is nothing to perform the work
    /// on, and the backend does not stand in an empty object for it.
    NullResource,
}

impl Step {
    /// The step's stable product name, lowercase with hyphens.
    pub const fn name(self) -> &'static str {
        match self {
            Step::D3d12EntryPoint => "d3d12-entry-point",
            Step::DxgiFactory => "dxgi-factory",
            Step::DebugLayer => "debug-layer",
            Step::DebugMessageQueue => "debug-message-queue",
            Step::AdapterEnumeration => "adapter-enumeration",
            Step::AdapterSelection => "adapter-selection",
            Step::AdapterDescription => "adapter-description",
            Step::DeviceCreation => "device-creation",
            Step::FeatureLevel => "feature-level",
            Step::DeviceOptions => "device-options",
            Step::MemoryBudget => "memory-budget",
            Step::HostMemory => "host-memory",
            Step::Residency => "residency",
            Step::ResidencyPriority => "residency-priority",
            Step::QueueCreation => "queue-creation",
            Step::Execute => "execute",
            Step::AllocatorCreation => "allocator-creation",
            Step::AllocatorReset => "allocator-reset",
            Step::CommandListCreation => "command-list-creation",
            Step::CommandListReset => "command-list-reset",
            Step::CommandListClose => "command-list-close",
            Step::CommandListRecording => "command-list-recording",
            Step::FenceCreation => "fence-creation",
            Step::FenceSignal => "fence-signal",
            Step::FenceValue => "fence-value",
            Step::FenceEvent => "fence-event",
            Step::FenceWait => "fence-wait",
            Step::DeviceLost => "device-lost",
            Step::WaitEventCreation => "wait-event-creation",
            Step::Heap => "heap",
            Step::DescriptorHeap => "descriptor-heap",
            Step::RootSignature => "root-signature",
            Step::Pipeline => "pipeline",
            Step::AccelerationStructure => "acceleration-structure",
            Step::CommittedResource => "committed-resource",
            Step::Map => "map",
            Step::SwapChain => "swap-chain",
            Step::Present => "present",
            Step::Resize => "resize",
            Step::NullResource => "null-resource",
        }
    }
}

impl fmt::Display for Step {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// A named host failure.
#[derive(Clone, Debug)]
pub enum Error {
    /// The host operation answered a failing HRESULT.
    Hr {
        /// Which operation failed.
        step: Step,
        /// The host's own status code, for a reader matching the host answer.
        code: windows::core::HRESULT,
    },
    /// The host has no adapter for the requested kind.
    NoAdapter {
        /// Which kind was requested.
        kind: &'static str,
    },
    /// The device reports a feature level below the one the caller required.
    FeatureLevelBelow {
        /// The feature level the caller required, as its D3D name.
        required: &'static str,
        /// The feature level the device reported, as its D3D name.
        reported: &'static str,
    },
    /// A wait was asked to prove a value no one has signalled. A fence only
    /// completes values its queue raised, so this value would wait forever.
    ValueBeyondSignalled {
        /// The value the wait was asked to prove.
        requested: u64,
        /// The highest value signalled on the fence.
        signalled: u64,
    },
    /// The host did not confirm the wait event as satisfied: the timeout
    /// elapsed, the wait failed, or the fence reported a value that proves
    /// nothing.
    WaitUnsatisfied {
        /// Which wait step could not confirm.
        step: Step,
        /// The value the wait was asked to prove.
        value: u64,
    },
    /// A plan names a host object that is null: there is no image, buffer or
    /// target to perform the work on.
    NullResource {
        /// The operation that was asked for.
        step: Step,
        /// What was asked for, as a stable name.
        shape: &'static str,
    },
    /// A host operation would need a shape this backend does not implement.
    /// The name is the refusal: nothing is created, nothing is stood in for.
    Unsupported {
        /// The operation that was asked for.
        step: Step,
        /// What was asked for, as a stable name.
        shape: &'static str,
    },
}

impl Error {
    /// The step this error belongs to.
    ///
    /// A value beyond what was signalled is raised by the wait that asked for
    /// it, not by a signal, so it reports [`Step::FenceWait`].
    pub fn step(&self) -> Step {
        match *self {
            Error::Hr { step, .. } | Error::Unsupported { step, .. } => step,
            Error::NoAdapter { .. } => Step::AdapterSelection,
            Error::FeatureLevelBelow { .. } => Step::FeatureLevel,
            Error::ValueBeyondSignalled { .. } => Step::FenceWait,
            Error::WaitUnsatisfied { step, .. } => step,
            Error::NullResource { step, .. } => step,
        }
    }

    /// A bounded wait whose time ran out: the value was not proven yet.
    pub fn is_timeout(&self) -> bool {
        matches!(self, Error::WaitUnsatisfied { step: Step::FenceWait, .. })
    }

    /// A wait the removal of the device ended.
    pub fn is_device_lost(&self) -> bool {
        matches!(self, Error::WaitUnsatisfied { step: Step::DeviceLost, .. })
    }

    /// The refusal of a caller whose bounded wait failed with this error:
    /// the removed device by its own name, anything else as `stalled`.
    pub fn wait_refusal(&self, stalled: enginehook_contract::refusal::Refusal) -> enginehook_contract::refusal::Refusal {
        if self.is_device_lost() { crate::resource::upload::DEVICE_LOST } else { stalled }
    }

    /// The error's stable product name, lowercase with hyphens.
    pub fn name(&self) -> &'static str {
        match self {
            Error::Hr { .. } => "host-call",
            Error::NoAdapter { .. } => "no-adapter",
            Error::FeatureLevelBelow { .. } => "feature-level-below",
            Error::ValueBeyondSignalled { .. } => "value-beyond-signalled",
            Error::WaitUnsatisfied { .. } => "wait-unsatisfied",
            Error::NullResource { .. } => "null-resource",
            Error::Unsupported { .. } => "unsupported-shape",
        }
    }
}

impl Error {
    /// The named refusal the book and the adapter carry for this error: the
    /// shape for an unsupported plan, otherwise the step that failed.
    pub fn refusal(&self) -> enginehook_contract::refusal::Refusal {
        use enginehook_contract::refusal::Refusal;
        match self {
            Error::Unsupported { shape, .. } | Error::NullResource { shape, .. } => {
                Refusal::new(shape)
            }
            other => Refusal::new(other.step().name()),
        }
    }
}

impl Error {
    /// Stops at `seam` with this error's refusal and its whole context: the
    /// error's name, the step, and the host's `HRESULT` (hex and name) or the
    /// error's own text. The backend's failure detail (the debug layer's
    /// messages, in a diagnostics build) follows the line.
    #[cold]
    #[inline(never)]
    #[track_caller]
    pub fn stop_at(&self, seam: &str) -> ! {
        use enginehook_contract::refusal::{hresult, stop_with, Value};
        let name = Value::Name(self.name());
        let step = Value::Name(self.step().name());
        match self {
            Error::Hr { code, .. } => {
                stop_with(seam, self.refusal(), &[("error", name), ("step", step), ("hr", hresult(code.0))])
            }
            other => {
                let shown: &dyn fmt::Display = other;
                stop_with(seam, self.refusal(), &[("error", name), ("step", step), ("detail", shown.into())])
            }
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Hr { step, code } => {
                write!(
                    f,
                    "{step}: host call failed (hr={})",
                    enginehook_contract::refusal::hresult(code.0)
                )
            }
            Error::NoAdapter { kind } => {
                write!(f, "{}: the host has no {kind} adapter", Step::AdapterSelection)
            }
            Error::FeatureLevelBelow { required, reported } => write!(
                f,
                "{}: the device reports {reported}, below the required {required}",
                Step::FeatureLevel
            ),
            Error::ValueBeyondSignalled {
                requested,
                signalled,
            } => write!(
                f,
                "{}: value {requested} was never signalled (highest {signalled})",
                Step::FenceWait
            ),
            Error::WaitUnsatisfied { step, value } => {
                write!(f, "{step}: the wait for value {value} was not satisfied")
            }
            Error::NullResource { step, shape } => {
                write!(f, "{step}: {shape} is null")
            }
            Error::Unsupported { step, shape } => {
                write!(f, "{step}: unsupported shape {shape}")
            }
        }
    }
}

impl std::error::Error for Error {}

/// The backend's result.
pub type Result<T> = std::result::Result<T, Error>;

/// Wraps a host call's answer with the step that made it.
///
/// A failure is reported at the moment it happens: the step, the `HRESULT`
/// and, when the debug layer is on, the messages it queued for this call
/// ([`crate::device::note_host_failure`]). The success path is the `Ok`
/// branch only.
pub(crate) fn hr<T>(step: Step, result: windows::core::Result<T>) -> Result<T> {
    result.map_err(|e| failed(step, e.code()))
}

/// The cold half of [`hr`]: notes the failure, then names it.
#[cold]
#[inline(never)]
fn failed(step: Step, code: windows::core::HRESULT) -> Error {
    crate::device::note_host_failure(step, code);
    Error::Hr { step, code }
}
