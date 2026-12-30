//! The [`STAGE_STALLED`](super::upload::STAGE_STALLED) report: what every
//! queue completed, what it was handed and what is held on
//! the CPU when the card stood still for [`crate::fence::STALL_MS`] under a wait
//! for an upload batch.
//!
//! Built only on that failure path (one lock-free read per queue, the slot
//! locks the retirement also takes, the submitted values with `try_lock`), never on
//! a frame. The upload queues GPU-wait nothing but each other
//! ([`super::upload_queues`]), so a batch that stands is a hung GPU:
//! the engine side of the report shows whether the engine queues are stuck
//! too.

use std::fmt::Write as _;

use enginehook_core::resources::QUEUE_CLOCKS;

/// One engine queue's clock as the stall report reads it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QueueState {
    /// The queue exists (the direct queue always; a compute slot when held).
    pub held: bool,
    pub completed: u64,
    /// The newest value allocated to a submission (signalled after its lists).
    pub issued: u64,
    /// The newest upload value the queue GPU-waited before its lists.
    pub upload_fence_waited: u64,
}

/// The engine queues' side of the report ([`super::upload::EngineQueues`]).
#[derive(Debug, Default)]
pub struct EngineStall {
    /// Index 0 the direct queue, 1.. the compute slots ([`QUEUE_CLOCKS`]).
    pub queues: [QueueState; QUEUE_CLOCKS],
    /// The work held on the CPU, formatted.
    pub detail: String,
}

/// A submitted upload batch the queue has not completed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PendingBatch {
    pub value: u64,
    /// Lists it executed on the direct queue, before its copies.
    pub direct: u32,
    /// Lists it executed on the copy queue.
    pub copy: u32,
}

/// Appends the queues of `engine` as `name=completed/issued up=..`.
pub fn write_queues(out: &mut String, engine: &EngineStall) {
    for (index, q) in engine.queues.iter().enumerate().filter(|(_, q)| q.held) {
        let name = if index == 0 { "direct".to_string() } else { format!("compute{}", index - 1) };
        let _ = write!(out, "{name}={}/{} up={}; ", q.completed, q.issued, q.upload_fence_waited);
    }
}

/// Appends the pending batches as `value(direct lists+copy lists)`.
pub fn write_pending(out: &mut String, pending: &[PendingBatch]) {
    for batch in pending {
        let _ = write!(out, "{}({}+{}) ", batch.value, batch.direct, batch.copy);
    }
}

#[cfg(test)]
#[path = "tests_upload_stall.rs"]
mod tests;
