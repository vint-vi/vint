// VINT, 2026-12-30. Generate paced FSR 2x pictures on the native direct queue.
//! Fences: signal a value on a queue, wait until that queue has reached it.
//!
//! A [`Fence`] belongs to one queue. [`Fence::create`] stores that queue, and
//! [`Fence::signal`] raises values on the stored queue only, so a waiter that
//! observes a value has observed that queue's work submitted before the
//! signal. The kind is also in the type: [`DirectFence`] is created by a
//! [`DirectQueue`](crate::queue::DirectQueue) and [`CopyFence`] by a
//! [`CopyQueue`](crate::queue::CopyQueue), so a copy's completion can never be
//! waited on as a draw's.
//!
//! Signalling and waiting both answer named errors. A signal that fails, an
//! event that cannot be armed and a wait that does not reach its value are
//! each reported by name; the wait never reports success for a value the queue
//! did not reach.
//!
//! # Waiting is always bounded
//!
//! [`Fence::wait_for`] takes a timeout. There is no unbounded wait: a caller
//! that wants to poll calls [`Fence::completed`] in its own loop with its own
//! deadline. A wait that times out answers [`Error::WaitUnsatisfied`] at
//! [`Step::FenceWait`]; it never returns as if the work had finished.
//!
//! # A removed device
//!
//! D3D12 answers `UINT64_MAX` from a fence whose device was removed. That value
//! is larger than every value a caller can signal, so reading it as a completed
//! value would make every wait pass. It is [`Error::WaitUnsatisfied`] at
//! [`Step::DeviceLost`] instead, from both the completed read and the wait.
//!
//! # One fence domain per direct queue
//!
//! One direct queue has one fence and one value order. A [`FenceTimeline`] is
//! that domain as callers use it: [`FenceTimeline::submit`] gives the work its
//! place and its value, and the value is the proof of that work. In the
//! product it is the queues' one timeline
//! ([`EngineTimeline`](crate::console::queue::EngineTimeline)), which may keep
//! the work on the CPU until the labels it waits for are written.
//!
//! # Fence domains that are not this one
//!
//! A copy queue's fence is a separate declared domain and is never adopted as a
//! direct timeline.

use std::marker::PhantomData;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::PoisonError;

use windows::Win32::Foundation::{HANDLE, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::core::Interface as _;
use windows::Win32::Graphics::Direct3D12::{
    ID3D12CommandList, ID3D12CommandQueue, ID3D12Device, ID3D12Fence, D3D12_FENCE_FLAG_NONE,
};
use windows::Win32::System::Threading::{CreateEventW, ResetEvent, WaitForSingleObject};

use crate::console::queue::submission::Batch;
use crate::error::{hr, Error, Result, Step};
use crate::present::{PresentAnswer, PresentCall};

/// Reads a native fence's completed value from its raw interface pointer:
/// the stall report's probe for a listed wait
/// (`enginehook_contract::progress::waiting`). Called only while the waiting
/// thread is blocked on that fence, which keeps it alive.
pub fn completed_of_raw(raw: usize) -> u64 {
    let raw = raw as *mut core::ffi::c_void;
    // SAFETY: by this function's contract, a live `ID3D12Fence`; borrowed
    // without a reference, read only.
    match unsafe { ID3D12Fence::from_raw_borrowed(&raw) } {
        Some(fence) => unsafe { fence.GetCompletedValue() },
        None => 0,
    }
}
use crate::queue::{Copy, Direct, QueueKind, QueueKindTag};

/// A fence a direct queue raises.
pub type DirectFence = Fence<Direct>;
/// A fence a copy queue raises.
pub type CopyFence = Fence<Copy>;

/// The value D3D12 reports for a fence whose device was removed: one above
/// every value a caller can signal.
const DEVICE_REMOVED_VALUE: u64 = u64::MAX;

/// A fence of one queue kind, owned by one queue.
///
/// The value is the caller's: it starts at zero and every [`Fence::signal`]
/// must raise it. A value that does not increase is refused, and a wait for a
/// value beyond the highest signalled one is refused, so a wait can never
/// complete on a later submission than the one it was told about.
pub struct Fence<K: QueueKindTag> {
    fence: ID3D12Fence,
    owner: ID3D12CommandQueue,
    /// The highest value signalled. Written only under `order`; read without
    /// it, so a completed read or a wait inside a submission's work never
    /// takes the order's lock.
    last: AtomicU64,
    /// The value order: allocation, work and signal are one critical section.
    /// Never held across a CPU wait.
    order: crate::locks::TimedMutex<()>,
    _kind: PhantomData<K>,
}

impl<K: QueueKindTag> Fence<K> {
    /// Creates the fence on `device`, `born` completed, owned by `owner`.
    ///
    /// The owner is kept for the fence's whole life; the fence holds its own
    /// reference to it. Only this queue can raise the fence's values.
    ///
    /// The kind parameter is checked, not claimed: `owner` must really be a
    /// queue of kind `K`, read from the queue's own description. A direct
    /// fence on a copy queue would prove the wrong work's completion, so the
    /// mismatch is [`Error::Unsupported`] named `fence-owner-kind` before any
    /// fence exists.
    pub(crate) fn create(device: &ID3D12Device, owner: &ID3D12CommandQueue, born: u64) -> Result<Self> {
        Self::create_on_route(device, owner, born, K::KIND)
    }

    /// As [`Fence::create`], for a role that runs on a queue of `route`'s
    /// kind (`resource::queue_layout`): the fence is still this role's proof.
    pub(crate) fn create_on_route(device: &ID3D12Device, owner: &ID3D12CommandQueue, born: u64, route: QueueKind) -> Result<Self> {
        let owner_kind = unsafe { owner.GetDesc() }.Type;
        if owner_kind != route.command_list_type() {
            return Err(Error::Unsupported {
                step: Step::FenceCreation,
                shape: "fence-owner-kind",
            });
        }
        let fence: ID3D12Fence = hr(Step::FenceCreation, unsafe {
            device.CreateFence(born, D3D12_FENCE_FLAG_NONE)
        })?;
        Ok(Fence {
            fence,
            owner: owner.clone(),
            last: AtomicU64::new(born),
            order: crate::locks::TimedMutex::new(&crate::locks::FENCE_ORDER, ()),
            _kind: PhantomData,
        })
    }

    /// Adopts an existing fence raised by the queue that owns it.
    ///
    /// The fence already exists and its owner raises it; this keeps that same
    /// fence with `owner` for its life instead of creating a second one on the
    /// queue. `last` is the highest value the owner's value order has handed
    /// out, read from the owner at adoption: the fence's next signal must be
    /// above it, so an adopted path can never raise a value the owner already
    /// used or is about to use.
    ///
    /// The owner's kind is checked exactly as in [`Fence::create`], and `last`
    /// must be a real order value (not the device-removed sentinel); both are
    /// refused by name before the fence is adopted.
    pub fn adopt(
        owner: &ID3D12CommandQueue,
        fence: ID3D12Fence,
        last: u64,
    ) -> Result<Self> {
        let owner_kind = unsafe { owner.GetDesc() }.Type;
        if owner_kind != K::KIND.command_list_type() {
            return Err(Error::Unsupported {
                step: Step::FenceCreation,
                shape: "fence-owner-kind",
            });
        }
        if last == DEVICE_REMOVED_VALUE {
            return Err(Error::Unsupported {
                step: Step::FenceCreation,
                shape: "adopted-order-value",
            });
        }
        Ok(Fence {
            fence,
            owner: owner.clone(),
            last: AtomicU64::new(last),
            order: crate::locks::TimedMutex::new(&crate::locks::FENCE_ORDER, ()),
            _kind: PhantomData,
        })
    }

    /// The fence's kind.
    pub const fn kind(&self) -> QueueKind {
        K::KIND
    }

    /// The host fence handle.
    pub fn raw(&self) -> &ID3D12Fence {
        &self.fence
    }

    /// The queue that raises this fence.
    pub fn owner(&self) -> &ID3D12CommandQueue {
        &self.owner
    }

    /// The highest value signalled through this fence.
    pub fn signalled(&self) -> u64 {
        self.last.load(Ordering::Acquire)
    }

    /// Raises `value` on the fence's owning queue.
    ///
    /// `value` must be greater than every value signalled so far, and lower
    /// than the device-removed value; a value that is equal or lower would
    /// leave an earlier wait believing work that is still running has
    /// finished. Both are refused by name.
    pub fn signal(&mut self, value: u64) -> Result<()> {
        self.signal_shared(value)
    }

    /// [`Fence::signal`] through a shared reference, for an owner that
    /// serialises its signals under its own lock and waits on the fence
    /// outside it (the uploader). Same contract and refusals.
    pub(crate) fn signal_shared(&self, value: u64) -> Result<()> {
        let _order = self.order.lock().unwrap_or_else(PoisonError::into_inner);
        self.signal_above(value)
    }

    /// Raises `value` above the last-signalled value. The caller holds
    /// `order`, so one value and its signal cannot interleave with another
    /// caller's.
    fn signal_above(&self, value: u64) -> Result<()> {
        if value <= self.signalled() || value == DEVICE_REMOVED_VALUE {
            return Err(Error::Unsupported {
                step: Step::FenceSignal,
                shape: "non-increasing-fence-value",
            });
        }
        #[cfg(feature = "diagnostics")]
        crate::measure::gpu_waits::signal(&self.owner, &self.fence, value);
        enginehook_telemetry::hitch::fence_signal("", self.fence.as_raw() as usize, value);
        hr(Step::FenceSignal, enginehook_telemetry::timed!(crate::queue::SIGNAL_TIME, unsafe {
            self.owner.Signal(&self.fence, value)
        }))?;
        self.last.store(value, Ordering::Release);
        Ok(())
    }

    /// The queue's completed value, read from the host.
    ///
    /// A removed device answers [`Step::DeviceLost`], never a value that would
    /// make a wait pass.
    pub fn completed(&self) -> Result<u64> {
        let value = unsafe { self.fence.GetCompletedValue() };
        if value == DEVICE_REMOVED_VALUE {
            return Err(Error::WaitUnsatisfied {
                step: Step::DeviceLost,
                value: self.signalled(),
            });
        }
        Ok(value)
    }

    /// Waits up to `timeout_ms` for the owning queue to reach `value`.
    ///
    /// The wait blocks on a manual-reset event armed on the fence, bounded by
    /// `timeout_ms` milliseconds. A `value` beyond the highest one signalled
    /// through this fence can never complete and is refused before arming.
    ///
    /// `WAIT_TIMEOUT` means "not yet", never "will never": the work may still
    /// complete, and the caller may wait again. A zero timeout is refused as
    /// `zero-wait` instead, because between the completed-value read and the
    /// event arming a signal can land, and a zero timeout would then report a
    /// finished value as unsatisfied. Polling is [`Fence::completed`], not a
    /// zero wait.
    pub fn wait_for(&self, value: u64, timeout_ms: u32) -> Result<()> {
        if timeout_ms == 0 {
            return Err(Error::Unsupported {
                step: Step::FenceWait,
                shape: "zero-wait",
            });
        }
        let last = self.signalled();
        if value > last {
            return Err(Error::ValueBeyondSignalled {
                requested: value,
                signalled: last,
            });
        }
        if self.completed()? >= value {
            return Ok(());
        }
        // The CPU blocks on the GPU: counted and timed (a frame-path wait).
        enginehook_telemetry::count!(FENCE_CPU_BLOCKS);
        enginehook_telemetry::timed!(FENCE_CPU_BLOCK_TIME);
        WAITER.with(|waiter| {
            let event = waiter.handle()?;
            self.wait_armed(event, value, timeout_ms)
        })
    }

    /// The armed part of [`Fence::wait_for`] on this thread's reusable event.
    ///
    /// The event may still be armed by an earlier wait of this thread that
    /// timed out (D3D12 has no disarm), so a wake is only a hint: the
    /// completed value is re-read after every wake, and a wake from an older
    /// arming resets the event, re-arms it and waits the rest of the bound.
    fn wait_armed(&self, event: HANDLE, value: u64, timeout_ms: u32) -> Result<()> {
        wait_armed_raw(&self.fence, self.signalled(), event, value, timeout_ms)
    }
}

/// The armed wait of [`Fence::wait_armed`] over a borrowed host fence whose
/// highest signalled value is `signalled` (the device-lost answer's value).
fn wait_armed_raw(fence: &ID3D12Fence, signalled: u64, event: HANDLE, value: u64, timeout_ms: u32) -> Result<()> {
    let completed = || {
        // SAFETY: a live fence.
        let done = unsafe { fence.GetCompletedValue() };
        if done == DEVICE_REMOVED_VALUE {
            return Err(Error::WaitUnsatisfied { step: Step::DeviceLost, value: signalled });
        }
        Ok(done)
    };
    // Awake time, as the wait below counts it: a sleep of the PC between two
    // wakes is not time the GPU had.
    let start = enginehook_contract::awake::Awake::now();
    loop {
        // SAFETY: this thread's live manual-reset event.
        hr(Step::FenceEvent, unsafe { ResetEvent(event) })?;
        // Re-read after the reset: a signal between the earlier read and
        // the reset would otherwise leave the arming below the only wake.
        if completed()? >= value {
            return Ok(());
        }
        hr(Step::FenceEvent, unsafe { fence.SetEventOnCompletion(value, event) })?;
        let spent = u32::try_from(start.elapsed().as_millis()).unwrap_or(u32::MAX);
        let left = timeout_ms.saturating_sub(spent);
        let answer = if left == 0 {
            WAIT_TIMEOUT
        } else {
            let _waiting =
                enginehook_contract::progress::waiting("host-fence", value, fence.as_raw() as usize, Some(completed_of_raw));
            let _kept = enginehook_telemetry::hitch::fence_waiting("host-fence", fence.as_raw() as usize, value);
            unsafe { WaitForSingleObject(event, left) }
        };
        if answer == WAIT_OBJECT_0 {
            // A device removed while the wait was armed answers the
            // device-lost error here.
            if completed()? >= value {
                return Ok(());
            }
            // A stale arming woke us: wait again for the rest.
            continue;
        }
        if answer == WAIT_TIMEOUT {
            // The event stays armed; it is this thread's for its whole
            // life and never closed, so the late signal lands on it.
            return Err(Error::WaitUnsatisfied { step: Step::FenceWait, value });
        }
        // `WAIT_FAILED` and any other answer mean the wait itself did not
        // complete; no value was proven.
        return Err(Error::Hr {
            step: Step::FenceWait,
            // The thread's last error as an HRESULT (`HRESULT_FROM_WIN32`),
            // never the raw Win32 code, which would read as a success code.
            code: windows::core::Error::from_thread().code(),
        });
    }
}

/// Waits up to `timeout_ms` for the borrowed host `fence` to reach `value`
/// (at most `signalled`, its highest signalled value), on this thread's
/// reusable event: [`Fence::wait_for`] for a fence another owner holds (an
/// async compute queue's, `console::queue::EngineClocks::wait_compute`).
pub(crate) fn wait_raw(fence: &ID3D12Fence, signalled: u64, value: u64, timeout_ms: u32) -> Result<()> {
    if timeout_ms == 0 {
        return Err(Error::Unsupported { step: Step::FenceWait, shape: "zero-wait" });
    }
    if value > signalled {
        return Err(Error::ValueBeyondSignalled { requested: value, signalled });
    }
    // SAFETY: a live fence.
    let done = unsafe { fence.GetCompletedValue() };
    // A removed device (`u64::MAX`) proves nothing: the armed wait names it.
    if done != DEVICE_REMOVED_VALUE && done >= value {
        return Ok(());
    }
    enginehook_telemetry::count!(FENCE_CPU_BLOCKS);
    enginehook_telemetry::timed!(FENCE_CPU_BLOCK_TIME);
    WAITER.with(|waiter| {
        let event = waiter.handle()?;
        wait_armed_raw(fence, signalled, event, value, timeout_ms)
    })
}

/// How long a fence may stand still under a CPU wait of ours before that is a
/// stop: the watchdog's own limit, for its reason. A card that is only slow (its
/// memory over the budget, another program on it) is never stopped.
pub const STALL_MS: u32 = enginehook_contract::watchdog::STALL_SECONDS as u32 * 1_000;
/// How often [`wait_while_moving`] looks whether the clocks moved.
const LOOK_MS: u32 = 1_000;

/// One wait of any length, for work that may be slow but must not hang:
/// `wait` (a wait bounded by the milliseconds it is given) goes on as long as
/// `clock` changes, and answers its own "not reached" only once it stood
/// still for `still_ms` of awake time. It passes only when `wait` does; a lost
/// device and every other error end it at once.
///
/// The time counts from the look that first saw the clock where it is, so
/// a stop comes up to [`LOOK_MS`] late and never early.
pub(crate) fn wait_while_moving(still_ms: u32, clock: impl Fn() -> u64, mut wait: impl FnMut(u32) -> Result<()>) -> Result<()> {
    let mut seen = clock();
    let mut since = enginehook_contract::awake::Awake::now();
    loop {
        let still = u32::try_from(since.elapsed().as_millis()).unwrap_or(u32::MAX);
        let answer = wait(still_ms.saturating_sub(still).clamp(1, LOOK_MS));
        if !matches!(answer, Err(Error::WaitUnsatisfied { step: Step::FenceWait, .. })) {
            return answer;
        }
        let now = clock();
        if now != seen {
            seen = now;
            since = enginehook_contract::awake::Awake::now();
        } else if since.elapsed().as_millis() >= u128::from(still_ms) {
            return answer;
        }
    }
}

/// What a caller submits on an engine queue.
pub enum Submit<'s, 'l> {
    /// Nothing: only the queue's next value.
    Signal,
    /// Closed lists that wait for no label and read no upload.
    Lists(&'s [Option<ID3D12CommandList>]),
    /// A batch of the title.
    Batch(&'s Batch<'s, 'l>),
}

/// The direct queue's fence domain as the callers that submit on it see it.
///
/// One timeline is one direct queue's fence and one value order. The value
/// [`FenceTimeline::submit`] returns is the proof of the work; every path on
/// the queue takes its values from the same order, so the values rise in the
/// order the queue executes.
pub trait FenceTimeline: Send + Sync {
    /// Gives `work` its place on the queue and answers the value the fence
    /// reaches when it is complete. `booked` gets the value before any of the
    /// work can run. The work may still be on the CPU when this returns.
    fn submit(&self, work: &Submit<'_, '_>, booked: &mut dyn FnMut(u64)) -> Result<u64>;

    /// The highest value the fence has completed.
    fn completed(&self) -> Result<u64>;

    /// Waits up to `timeout_ms` for the fence to reach `value`.
    fn wait_for(&self, value: u64, timeout_ms: u32) -> Result<()>;

    /// The completed value as a clock for [`wait_while_moving`]: a removed
    /// device is one more move, and the wait itself names it.
    fn passed(&self) -> u64 {
        self.completed().unwrap_or(DEVICE_REMOVED_VALUE)
    }

    /// Waits for the fence to reach `value` as long as it moves: not reached
    /// only when it stood still for `still_ms`.
    fn wait_while_moving(&self, value: u64, still_ms: u32) -> Result<()> {
        wait_while_moving(still_ms, || self.passed(), |ms| self.wait_for(value, ms))
    }

    /// An extra flip needs another swapchain image in the same title
    /// call. Avoid that dependency when a label still holds a prior
    /// direct submission. Ordinary immediate timelines never defer work.
    fn ready_for_extra_present(&self) -> bool {
        true
    }

    /// Makes the present call behind all that was submitted. `None`: the work
    /// before it is still on the CPU, and whoever frees it makes the call.
    fn present(&self, call: PresentCall) -> Result<Option<PresentAnswer>> {
        call.make().map(Some)
    }

    /// Waits until no present is left to make: only then may the swap chain be
    /// used. A fence that stands still for `still_ms` meanwhile ends the wait.
    /// A present made meanwhile that failed answers here.
    fn presented(&self, _still_ms: u32) -> Result<Option<PresentAnswer>> {
        Ok(None)
    }
}

enginehook_telemetry::counters! {
    // `wait_for` calls that found the value not complete and blocked.
    pub FENCE_CPU_BLOCKS = "fence/cpu-blocks";
    pub FENCE_CPU_BLOCK_TIME = "fence/cpu-block-time";
}

/// One manual-reset event per waiting thread, created on the thread's first
/// wait and reused by every later one. It is never closed: a timed-out wait
/// leaves it armed on a fence (D3D12 cannot disarm), and closing an armed
/// handle would let the late signal hit whatever object reuses the handle
/// value. One handle per thread that ever waits is the whole cost.
struct Waiter {
    handle: std::cell::Cell<Option<HANDLE>>,
}

impl Waiter {
    fn handle(&self) -> Result<HANDLE> {
        if let Some(handle) = self.handle.get() {
            return Ok(handle);
        }
        let handle = hr(Step::WaitEventCreation, unsafe {
            CreateEventW(None, true, false, None)
        })?;
        self.handle.set(Some(handle));
        Ok(handle)
    }
}

thread_local! {
    static WAITER: Waiter = const { Waiter { handle: std::cell::Cell::new(None) } };
}

/// Blocks this thread until `fence` completes `value`, unbounded: what
/// `SetEventOnCompletion(value, NULL)` does, on this thread's reusable event
/// instead of an event the runtime creates and closes per call. A removed
/// device completes every fence (`u64::MAX`), so the wait ends then too. A
/// wake from an older arming of the event re-reads, re-arms and waits again.
pub(crate) fn block_until(fence: &ID3D12Fence, value: u64) -> windows::core::Result<()> {
    WAITER.with(|waiter| {
        let event = waiter.handle().map_err(|_| windows::core::Error::from_thread())?;
        loop {
            // SAFETY: this thread's live manual-reset event and a live fence.
            unsafe { ResetEvent(event) }?;
            if unsafe { fence.GetCompletedValue() } >= value {
                return Ok(());
            }
            unsafe { fence.SetEventOnCompletion(value, event) }?;
            let kept = enginehook_telemetry::hitch::fence_waiting("fence", fence.as_raw() as usize, value);
            let answer = unsafe { WaitForSingleObject(event, windows::Win32::System::Threading::INFINITE) };
            drop(kept);
            if answer != WAIT_OBJECT_0 {
                return Err(windows::core::Error::from_thread());
            }
        }
    })
}

#[cfg(test)]
#[path = "fence_tests.rs"]
mod tests;
