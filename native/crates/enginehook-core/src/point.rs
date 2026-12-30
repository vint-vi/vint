//! What a queue's progress is told in: the queues the backend submits to, and
//! the point on a clock that something can wait for.

use enginehook_contract::plan::LoadLane;

/// A D3D12 queue the backend submits to, each with one clock (one fence,
/// values only rising).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum QueueId {
    /// The frame's direct queue.
    Direct,
    /// An async compute queue, by its clock slot (0..4).
    Compute(u8),
    /// The uploader's copy queue.
    Copy,
    /// The uploader's second direct queue.
    UploadDirect,
}

impl core::fmt::Display for QueueId {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            QueueId::Direct => f.write_str("direct"),
            QueueId::Compute(slot) => write!(f, "compute{slot}"),
            QueueId::Copy => f.write_str("copy"),
            QueueId::UploadDirect => f.write_str("upload-direct"),
        }
    }
}

/// A value on a clock: what a GPU `Wait` or a CPU wait names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Point {
    /// A queue's clock reaching a value.
    Queue(QueueId, u64),
    /// A DirectStorage lane's fence reaching a value.
    Storage(LoadLane, u64),
}
