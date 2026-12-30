//! Direct lists of uploads that leave in the title's own next execute call.
//!
//! A submit made for a batch of the direct queue may leave its direct lists
//! **aboard** instead of handing them. They go in one of two ways, whichever
//! comes first:
//! - in front of the next lists the timeline executes on the direct queue, in
//!   that call ([`Boarded`]);
//! - in a call of their own ([`UploadQueues::send_alone`]), before anything
//!   else that needs them: another native call of the timeline, a wait of the
//!   copy route or of the CPU, the next direct lists of an upload.
//!
//! So nobody is handed a wait for a value whose signal was not handed, and
//! nothing is aboard when the thread that boarded it leaves the timeline.
//! [`UploadQueues::issued`] counts what is aboard: a route with lists aboard
//! did not run all it was given.
//!
//! The lock is the last one taken (after the uploader's submit lock, after the
//! timeline's) and is held over the native calls: values are signalled in order.

use std::sync::PoisonError;
use std::sync::atomic::{AtomicU64, Ordering};

use enginehook_telemetry::{count, counters};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_ACCESS_COMMON, D3D12_BARRIER_SYNC_ALL, D3D12_GLOBAL_BARRIER, ID3D12CommandList, ID3D12GraphicsCommandList, ID3D12GraphicsCommandList7,
};
use windows::core::Interface as _;

use super::UploadQueues;
use crate::error::{Error, Step};
use crate::locks::{NativeGuard, NativeMutex};

counters! {
    // Upload submits whose direct lists left in an execute call of the title
    // (units: lists): so many calls less on the direct queue.
    pub UPLOAD_RIDES = "upload/rides";
    // Those that were aboard and left in a call of their own after all.
    pub UPLOAD_RIDES_ALONE = "upload/rides-alone";
    // GPU waits of a compute queue for a value that rode and had not run yet:
    // that queue now stands behind the title's lists of the call too.
    pub UPLOAD_RIDES_WAITED = "upload/rides-waited";
}

/// Whether the direct lists of uploads ride: a switch of the trial, off until
/// the runs of the contract decided.
pub(crate) fn on() -> bool {
    enginehook_telemetry::ab_on!("upload-ride", false)
}

/// The last call of a direct upload list that may ride. The end of an execute
/// call orders and flushes everything for the next one; the title's lists in
/// the same call get that from here.
pub(in crate::resource) fn close_order(list: &ID3D12GraphicsCommandList) -> crate::Result<()> {
    let all = D3D12_GLOBAL_BARRIER {
        SyncBefore: D3D12_BARRIER_SYNC_ALL,
        SyncAfter: D3D12_BARRIER_SYNC_ALL,
        AccessBefore: D3D12_BARRIER_ACCESS_COMMON,
        AccessAfter: D3D12_BARRIER_ACCESS_COMMON,
    };
    let list: ID3D12GraphicsCommandList7 = list.cast().map_err(|e| Error::Hr { step: Step::CommandListRecording, code: e.code() })?;
    crate::texture::layout::record_global(&list, &all);
    Ok(())
}

#[derive(Default)]
struct Aboard {
    lists: Vec<Option<ID3D12CommandList>>,
    /// The value the direct route is signalled at behind them.
    value: u64,
}

pub(super) struct Riders {
    aboard: NativeMutex<Aboard>,
    /// The value aboard; 0: nothing is.
    newest: AtomicU64,
    /// The last value that rode.
    #[cfg(feature = "telemetry")]
    rode: AtomicU64,
}

impl Riders {
    pub fn new() -> Self {
        Self {
            aboard: NativeMutex::new(&crate::locks::UPLOAD_RIDERS, Aboard::default()),
            newest: AtomicU64::new(0),
            #[cfg(feature = "telemetry")]
            rode: AtomicU64::new(0),
        }
    }

    /// The value aboard; 0: nothing is. Read before the fence's own newest
    /// value: a value leaves here after it was signalled.
    pub fn newest(&self) -> u64 {
        self.newest.load(Ordering::Acquire)
    }
}

/// What is aboard, taken by the timeline for the call it makes now. Nobody
/// else hands direct lists of uploads until it is dropped.
pub(crate) struct Boarded<'a> {
    queues: &'a UploadQueues,
    aboard: NativeGuard<'a, Aboard>,
}

impl Boarded<'_> {
    /// Moves the lists to the end of `call`.
    pub fn move_into(&mut self, call: &mut Vec<Option<ID3D12CommandList>>) {
        count!(UPLOAD_RIDES, self.aboard.lists.len());
        call.append(&mut self.aboard.lists);
    }

    /// The call was made: signals the route's fence behind it.
    pub fn executed(self) -> crate::Result<()> {
        #[cfg(feature = "telemetry")]
        self.queues.riders.rode.store(self.aboard.value, Ordering::Relaxed);
        self.queues.signal_aboard(self.aboard.value)
    }
}

impl UploadQueues {
    /// Leaves `lists`, to be signalled at `value`, for the next execute call of
    /// the direct queue, behind what is aboard already.
    pub(super) fn board(&self, lists: &[Option<ID3D12CommandList>], value: u64) {
        let mut aboard = self.riders.aboard.lock().unwrap_or_else(PoisonError::into_inner);
        aboard.lists.extend_from_slice(lists);
        aboard.value = value;
        self.riders.newest.store(value, Ordering::Release);
    }

    /// What is aboard, for an execute call of the direct queue made now.
    pub(in crate::resource) fn boarded(&self) -> Option<Boarded<'_>> {
        if self.riders.newest() == 0 {
            return None;
        }
        let aboard = self.riders.aboard.lock().unwrap_or_else(PoisonError::into_inner);
        (!aboard.lists.is_empty()).then_some(Boarded { queues: self, aboard })
    }

    /// Hands what is aboard in a call of its own; nothing aboard: one atomic
    /// load.
    pub(in crate::resource) fn send_alone(&self) -> crate::Result<()> {
        let Some(mut boarded) = self.boarded() else {
            return Ok(());
        };
        count!(UPLOAD_RIDES_ALONE, boarded.aboard.lists.len());
        #[cfg(feature = "telemetry")]
        crate::measure::sync_trace::call(Some(self.direct.raw()), format_args!("Execute(upload-direct, lists={})", boarded.aboard.lists.len()));
        self.direct.execute(&boarded.aboard.lists)?;
        boarded.aboard.lists.clear();
        self.signal_aboard(boarded.aboard.value)
    }

    /// Under the riders' lock, behind the call that ran them.
    fn signal_aboard(&self, value: u64) -> crate::Result<()> {
        enginehook_telemetry::timed!(crate::queue::SIGNAL_UPLOAD_DIRECT, self.direct_fence.signal(value))?;
        #[cfg(feature = "telemetry")]
        crate::measure::sync_trace::call(Some(self.direct.raw()), format_args!("Signal(upload-direct, {value})"));
        self.riders.newest.store(0, Ordering::Release);
        Ok(())
    }

    /// A compute queue is handed a wait for `value` of the direct route.
    #[cfg(feature = "telemetry")]
    pub(in crate::resource) fn waited(&self, value: u64) {
        if self.riders.rode.load(Ordering::Relaxed) == value && self.passed(super::Engine::Direct) < value {
            count!(UPLOAD_RIDES_WAITED);
        }
    }
}

#[cfg(test)]
#[path = "../tests/upload_ride.rs"]
mod tests;
