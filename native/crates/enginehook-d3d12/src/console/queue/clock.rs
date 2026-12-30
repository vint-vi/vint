//! One clock per D3D12 queue the backend submits to: the direct queue's frame
//! order, each compute queue's order and the uploader's two routes.
//! Every `Signal` of a clock is one
//! issue of the [`super::ledger`].

use std::sync::Arc;

use enginehook_core::point::QueueId;
use windows::Win32::Graphics::Direct3D12::{ID3D12CommandQueue, ID3D12Fence};

use super::ledger::Tracked;
use crate::error::Result;
use crate::fence::Fence;
use crate::queue::QueueKindTag;

/// A queue's clock: its one fence, whose last value handed in a `Signal` is
/// [`QueueClock::issued`]. The value order and its refusals are the fence's
/// ([`Fence`]).
pub struct QueueClock<K: QueueKindTag> {
    fence: Fence<K>,
    tracked: Arc<Tracked>,
}

impl<K: QueueKindTag> QueueClock<K> {
    pub(crate) fn new(fence: Fence<K>, queue: QueueId) -> Self {
        let tracked = Tracked::new(queue, fence.raw().clone());
        Self { fence, tracked }
    }

    #[cfg(test)]
    pub(crate) fn tracked(&self) -> &Arc<Tracked> {
        &self.tracked
    }

    /// The queue this clock is of.
    pub fn queue(&self) -> QueueId {
        self.tracked.queue()
    }

    /// The host fence.
    pub fn fence(&self) -> &ID3D12Fence {
        self.fence.raw()
    }

    /// The queue that raises the fence.
    pub fn owner(&self) -> &ID3D12CommandQueue {
        self.fence.owner()
    }

    /// The last value handed to the queue in a `Signal`.
    pub fn issued(&self) -> u64 {
        self.fence.signalled()
    }

    /// The completed value, read from the host; a removed device is the named
    /// device loss.
    pub fn completed(&self) -> Result<u64> {
        self.fence.completed()
    }

    /// The bounded CPU wait for `value` ([`Fence::wait_for`]).
    pub fn wait_for(&self, value: u64, timeout_ms: u32) -> Result<()> {
        self.fence.wait_for(value, timeout_ms)
    }

    /// Hands the queue a `Signal` of `value`, above every value before it.
    pub(crate) fn signal(&self, value: u64) -> Result<()> {
        self.fence.signal_shared(value)?;
        self.tracked.issue(self.fence.owner(), value);
        Ok(())
    }
}
