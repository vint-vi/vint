//! The measured locks of the backend: one [`LockStats`] per lock kind, named
//! for the `[perf] locks` line and `locks.tsv` (`enginehook_telemetry::lock`).
//! Zero-sized and free when telemetry is off. Per-object locks of one kind
//! (every console allocator, every list) share one row.

use enginehook_telemetry::lock::LockStats;

pub use enginehook_telemetry::lock::{NativeCondvar, NativeGuard, NativeMutex, TimedMutex};

/// Per mesh `ExecuteIndirect` (argument record) and per placed constant.
pub static CONSOLE_ALLOCATOR_DATA: LockStats = LockStats::new("console/allocator-data");
/// Per label wait/write on a list, per submit part.
pub static LIST_LABELS: LockStats = LockStats::new("console/list-labels");
/// Per read of a compute queue's clock.
pub static QUEUE_FENCE: LockStats = LockStats::new("console/queue-fence");
/// Per signal and wait of a title fence: its values on the queue's clock.
pub static TITLE_FENCE: LockStats = LockStats::new("console/title-fence");
/// Per submit, signal and present on the engine queues: their one order,
/// held over the native calls.
pub static TIMELINE: LockStats = LockStats::new("console/timeline");
/// Per submit: the queue's live list registry.
pub static QUEUE_LIVE: LockStats = LockStats::new("console/queue-live");
/// Per signal on a native fence that orders its values.
pub static FENCE_ORDER: LockStats = LockStats::new("fence/order");
/// Per upload: its recording lane (one record; the submit visits each).
pub static UPLOAD_LANE: LockStats = LockStats::new("upload/lane");
/// Per upload naming a resource: the resource's order shard.
pub static UPLOAD_ORDER: LockStats = LockStats::new("upload/order");
/// Per upload submit (merge, execute, signal).
pub static UPLOAD_SUBMIT: LockStats = LockStats::new("upload/submit");
/// Per execute on the direct queue with direct upload lists aboard.
pub static UPLOAD_RIDERS: LockStats = LockStats::new("upload/riders");
/// Per upload submit: the submitted values in flight.
pub static UPLOAD_SUBMITTED: LockStats = LockStats::new("upload/submitted");
/// Per staged upload: the staging ring.
pub static UPLOAD_STAGING: LockStats = LockStats::new("upload/staging");
/// Per placed resource create/release: a heap pool.
pub static HEAP_POOL: LockStats = LockStats::new("alloc/heap-pool");
/// Per CPU write of a CPU-written resource.
pub static CPU_WRITE_SLOTS: LockStats = LockStats::new("resource/cpu-write-slots");
/// Per load, and per record while one is on its way.
pub static RESOURCE_LOADS: LockStats = LockStats::new("resource/loads");
/// Per small buffer create and retirement: the shelf of retired buffers.
pub static BUFFER_RECYCLE: LockStats = LockStats::new("resource/buffer-recycle");
