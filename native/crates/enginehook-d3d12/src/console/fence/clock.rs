//! The title's fence without a fence of its own: each value the title signals
//! stands for the end of what its queue was given, which the queue's clock
//! reaches ([`crate::console::queue::EngineTimeline::end_of`]). Whoever asks
//! the title's fence is answered from that clock, so the queue is handed one
//! `Signal` an execute, not two.
//!
//! A CPU wait may come before the title's own `Signal` (its submit thread is
//! behind): it first waits here until the value is signalled, then on the
//! clock.

use std::collections::VecDeque;
use std::sync::PoisonError;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use windows::Win32::Graphics::Direct3D12::{ID3D12Device, ID3D12Fence};
use windows::core::Interface as _;

use super::{VALUE_BITS, WaitStop, Waited};
use crate::error::{Error, Result, Step};
use crate::locks::{NativeCondvar, NativeGuard, NativeMutex};

/// A signalled value that does not raise the fence, or does not fit the
/// title's 56 bits.
pub const VALUE: &str = "title-fence-value";
/// A second queue, or the same slot's next queue, signals the fence: its
/// values would be read off the wrong clock.
pub const QUEUE: &str = "title-fence-queue";

enginehook_telemetry::counters! {
    // Title signals that became a value of the queue's clock: no host call.
    pub ANSWERED = "sync/signal-title-answered";
    // CPU waits that came before the title's own signal of the value.
    pub WAITED_SIGNAL = "sync/title-wait-before-signal";
}

/// Signals kept. A value older than all of them stands for the oldest kept,
/// which ends later: a wait for it is longer, never short. The title signals
/// about 25 a frame, with at most three frames on the card.
const KEPT: usize = 256;
/// How often a wait for the title's own signal looks for a lost device.
const LOOK: Duration = Duration::from_secs(1);
const REMOVED: u64 = u64::MAX;

/// The end of all a queue was given: `value` on its clock's `fence`.
pub(crate) struct ClockEnd {
    pub fence: ID3D12Fence,
    pub value: u64,
}

/// The signalled values and where the clock reaches each, both rising.
#[derive(Default)]
struct Points {
    kept: VecDeque<(u64, u64)>,
}

impl Points {
    /// Keeps `value`, reached at `at`; false when it does not rise or fit.
    fn signal(&mut self, value: u64, at: u64) -> bool {
        let (last, last_at) = self.kept.back().copied().unwrap_or((0, 0));
        if value <= last || value >> VALUE_BITS != 0 || at < last_at {
            return false;
        }
        if self.kept.len() == KEPT {
            self.kept.pop_front();
        }
        self.kept.push_back((value, at));
        true
    }

    /// The clock value that proves `value`; `None`: not signalled yet.
    fn at(&self, value: u64) -> Option<u64> {
        self.kept.get(self.kept.partition_point(|&(kept, _)| kept < value)).map(|&(_, at)| at)
    }

    /// The highest value kept that a clock at `completed` has reached.
    fn reached(&self, completed: u64) -> Option<u64> {
        let reached = self.kept.partition_point(|&(_, at)| at <= completed);
        self.kept.get(reached.checked_sub(1)?).map(|&(value, _)| value)
    }
}

struct State {
    points: Points,
    /// The clock of the queue that signals this fence, from its first signal.
    clock: Option<ID3D12Fence>,
    /// Threads in [`Clocked::signalled`]'s wait.
    waiting: u32,
}

/// See the module text.
pub(super) struct Clocked {
    device: ID3D12Device,
    state: NativeMutex<State>,
    signalled: NativeCondvar,
    /// The highest value known reached.
    done: AtomicU64,
}

impl Clocked {
    pub fn new(device: &ID3D12Device) -> Self {
        let points = Points { kept: VecDeque::with_capacity(KEPT) };
        Self {
            device: device.clone(),
            state: NativeMutex::new(&crate::locks::TITLE_FENCE, State { points, clock: None, waiting: 0 }),
            signalled: NativeCondvar::new(),
            done: AtomicU64::new(0),
        }
    }

    fn lock(&self) -> NativeGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The title signals `value` on the queue that was given all up to `end`.
    pub fn signal(&self, value: u64, end: ClockEnd) -> Result<()> {
        let named = |shape| Err(Error::Unsupported { step: Step::FenceSignal, shape });
        let mut state = self.lock();
        if state.clock.as_ref().is_some_and(|clock| clock.as_raw() != end.fence.as_raw()) {
            return named(QUEUE);
        }
        if !state.points.signal(value, end.value) {
            return named(VALUE);
        }
        state.clock.get_or_insert(end.fence);
        let waiting = state.waiting != 0;
        drop(state);
        if waiting {
            self.signalled.notify_all();
        }
        enginehook_telemetry::count!(ANSWERED);
        Ok(())
    }

    /// The highest value reached, or `UINT64_MAX` on a removed device, as the
    /// host's own fence answers. With more than [`KEPT`] values on the way it
    /// can be behind, never ahead.
    pub fn completed(&self) -> u64 {
        let state = self.lock();
        let Some(clock) = state.clock.as_ref() else {
            return 0;
        };
        // SAFETY: a live fence.
        let completed = unsafe { clock.GetCompletedValue() };
        if completed == REMOVED {
            return REMOVED;
        }
        let reached = state.points.reached(completed).unwrap_or(0);
        self.done.fetch_max(reached, Ordering::AcqRel).max(reached)
    }

    /// Waits on the CPU until the title signalled `value`; the answer is
    /// where its queue's clock proves it, and whether this thread waited.
    fn signalled(&self, value: u64) -> std::result::Result<(ClockEnd, bool), WaitStop> {
        let mut state = self.lock();
        let mut listed = None;
        loop {
            if let (Some(at), Some(clock)) = (state.points.at(value), state.clock.as_ref()) {
                return Ok((ClockEnd { fence: clock.clone(), value: at }, listed.is_some()));
            }
            if listed.is_none() {
                enginehook_telemetry::count!(WAITED_SIGNAL);
                listed = Some(enginehook_contract::progress::waiting("title-signal", value, 0, None));
            }
            state.waiting += 1;
            let (back, late) = self.signalled.wait_timeout(state, LOOK);
            state = back;
            state.waiting -= 1;
            // SAFETY: a live device.
            if late && unsafe { self.device.GetDeviceRemovedReason() }.is_err() {
                return Err(WaitStop::Removed { reason: 0 });
            }
        }
    }

    /// Blocks until `value` is reached, however long that takes; what stands
    /// still is the stall watchdog's, with this wait in its list.
    pub fn wait(&self, value: u64) -> std::result::Result<Waited, WaitStop> {
        if self.done.load(Ordering::Acquire) >= value {
            return Ok(Waited::Complete);
        }
        let (ClockEnd { fence, value: at }, waited) = self.signalled(value)?;
        let passed = || {
            // SAFETY: a live fence.
            match unsafe { fence.GetCompletedValue() } {
                REMOVED => Err(WaitStop::Removed { reason: 0 }),
                completed => Ok((completed, completed >= at)),
            }
        };
        let mut blocked = waited;
        if !passed()?.1 {
            blocked = true;
            let listed = enginehook_contract::progress::waiting(
                "console-fence",
                at,
                fence.as_raw() as usize,
                Some(crate::fence::completed_of_raw),
            );
            let began = std::time::Instant::now();
            crate::fence::block_until(&fence, at).map_err(|error| WaitStop::Event { hr: error.code().0 })?;
            drop(listed);
            // What the frame's line tells a late frame by (`present/late.rs`).
            crate::present::late::waited_for_gpu(began.elapsed().as_micros() as u64);
            if let (completed, false) = passed()? {
                return Err(WaitStop::Early { completed });
            }
        }
        self.done.fetch_max(value, Ordering::AcqRel);
        Ok(if blocked { Waited::Blocked } else { Waited::Complete })
    }

    /// The removed device's reason, reported once.
    #[cold]
    pub fn removal(&self) -> i32 {
        crate::removal::report(&self.device, "console-fence-wait")
    }
}

#[cfg(test)]
#[path = "tests/clock.rs"]
mod tests;
