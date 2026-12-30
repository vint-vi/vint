//! Seams `create/buffer` and `lock/buffer`: the pure decode half.
//!
//! The create funnel decodes the engine's buffer record and request once
//! into a [`BufferPlan`](enginehook_contract::plan::BufferPlan) ([`decode`]);
//! the lock seam answers a CPU lock from the booked purpose ([`lock`]).
//! Nothing here touches D3D12, patches code or reads an address: the record
//! is read by its field offsets ([`record`]) and the outputs are described as
//! a value ([`record::Writeback`]) that the seam stores later.
//!
//! An unknown or unported shape is a named refusal; there is no default arm.

#[cfg(windows)]
pub mod cpu_copy;
pub mod cpu_write;
pub mod decode;
#[cfg(windows)]
mod fill_end;
#[cfg(windows)]
pub mod first_word;
#[cfg(windows)]
mod holder;
#[cfg(windows)]
mod hooks;
#[cfg(windows)]
mod install;
pub mod lock;
#[cfg(windows)]
mod lock_stop;
#[cfg(windows)]
pub mod native;
#[cfg(windows)]
pub mod readback;
pub mod record;
#[cfg(windows)]
mod streamed;
#[cfg(test)]
mod tests;
#[cfg(all(test, windows))]
pub(crate) mod tests_cpu_copy;
#[cfg(all(test, windows))]
mod tests_first_word;
#[cfg(all(test, windows))]
mod tests_holder;
#[cfg(all(test, windows))]
mod tests_install;
#[cfg(all(test, windows))]
pub(crate) mod tests_native;
#[cfg(all(test, windows))]
mod tests_streamed;

#[cfg(windows)]
pub use install::{audit, install, install_table};

use enginehook_contract::refusal::Refusal;

/// Seam of the create funnel.
pub const SEAM_CREATE: &str = "create/buffer";
/// Seam of the CPU lock.
pub const SEAM_LOCK: &str = "lock/buffer";
/// Seam of the final release.
pub const SEAM_RELEASE: &str = "release/buffer";

enginehook_telemetry::counters! {
    pub DECODE_REQUESTS = "create/buffer/decode-requests";
    pub DECODE_APPLIED = "create/buffer/decode-applied";
    pub DECODE_REFUSED = "create/buffer/decode-refused";
    pub CREATE_REQUESTS = "create/buffer/requests";
    pub CREATE_APPLIED = "create/buffer/applied";
    pub CREATE_REFUSED = "create/buffer/refused";
    // Triangle-batch vertex buffers: content uploaded once when the filler returns.
    pub FILL_END_UPLOADS = "create/buffer/fill-end-uploads";
    pub FILL_END_SKIPPED = "create/buffer/fill-end-skipped";
    // Buffers of at most SMALL_BUFFER bytes: each costs a 64 KiB placement;
    // measured before any sub-allocation is considered.
    pub CREATED_SMALL = "buffer/created-small";
    // Constant buffers copied out of a GPU chunk (offset not CBV-aligned).
    pub CHUNK_CBV_COPIES = "buffer/chunk-cbv-copies";
    pub LOCK_REQUESTS = "lock/buffer/requests";
    pub LOCK_APPLIED = "lock/buffer/applied";
    pub LOCK_REFUSED = "lock/buffer/refused";
    pub LOCK_DECLINED = "lock/buffer/declined";
    pub RELEASE_REQUESTS = "release/buffer/requests";
    pub RELEASE_APPLIED = "release/buffer/applied";
    // A release record with no resource: nothing of ours to retire.
    pub RELEASE_SKIPPED = "release/buffer/skipped";
    pub RELEASE_REFUSED = "release/buffer/refused";
    // GPU-written slot buffers read by the CPU (`readback`).
    pub READBACK_CHILDREN = "buffer/readback-children";
    pub READBACK_READS = "lock/buffer/readback-reads";
    // Read locks of a readback buffer the title copies into (BVH compacted size).
    pub READBACK_COPY_READS = "lock/buffer/readback-copy-reads";
    pub READBACK_COPY_PENDING = "lock/buffer/readback-copy-pending";
    pub READBACK_COPY_NEVER = "lock/buffer/readback-copy-never-recorded";
    pub WRITE_END_REQUESTS = "lock/buffer/write-end-requests";
    pub WRITE_END_APPLIED = "lock/buffer/write-end-applied";
    pub WRITE_END_REFUSED = "lock/buffer/write-end-refused";
    // Write ends after the context's submit: the engine's own open of its next list.
    pub WRITE_END_LIST_OPENS = "lock/buffer/write-end-list-opens";
}

/// Buffers up to this size are counted by `buffer/created-small`.
pub const SMALL_BUFFER: u64 = 64 * 1024;

/// The record or request slice is shorter than the fields read from it.
pub const RECORD_TRUNCATED: Refusal = Refusal::new("buffer-record-truncated");
pub const ZERO_SIZE: Refusal = Refusal::new("buffer-zero-size");
/// The request carries a `+0x10` block at an entry that does not state it is content.
pub const ROUTE_NOT_DIRECT: Refusal = Refusal::new("buffer-route-not-direct");
/// The caller-content entry with a shape other than its table: no `+0x10` block,
/// a source beside it, a device-arm or UAV buffer.
pub const CALLER_CONTENT_SHAPE: Refusal = Refusal::new("buffer-caller-content-shape");
/// The resource-content entry with a shape other than loaded content read by
/// the GPU: no `+0x10` block, a source beside it, a device-arm or UAV buffer.
pub const RESOURCE_CONTENT_SHAPE: Refusal = Refusal::new("buffer-resource-content-shape");
/// The streamed-content entry with a shape other than one content arm on the
/// device arm: neither or both of the `+0x10` block and the source, or a
/// record without its slot.
pub const STREAMED_CONTENT_SHAPE: Refusal = Refusal::new("buffer-streamed-content-shape");
/// The streamed-content request's block is not the asset buffer record's
/// `+0x18` (`super::streamed`).
pub const STREAMED_SOURCE_MISMATCH: Refusal = Refusal::new("buffer-streamed-source-mismatch");
/// The asset's buffer record names no buffer of ours (`+0x20`).
pub const STREAMED_SOURCE_UNKNOWN: Refusal = Refusal::new("buffer-streamed-source-unknown");
/// The streamed-content view is longer than the asset's buffer.
pub const STREAMED_SOURCE_RANGE: Refusal = Refusal::new("buffer-streamed-source-range");
/// The filled-content entry with a shape other than its own: a source, or a
/// block on a device-arm or UAV record.
pub const FILLED_CONTENT_SHAPE: Refusal = Refusal::new("buffer-filled-content-shape");
/// A fill end (the batch fillers' return) whose record is not a booked
/// GPU-only filled-content buffer with its engine block at `+0x18`.
pub const FILL_END_SHAPE: Refusal = Refusal::new("buffer-fill-end-shape");
/// The CPU-written entry (the light-grid index list's factory call) with a
/// shape other than its own: not the device arm of class 1, a render/depth
/// bind, or content at create.
pub const CPU_WRITTEN_SHAPE: Refusal = Refusal::new("buffer-cpu-written-shape");
/// Bind bit 4: the engine's descriptor-record pool returned no record (the
/// engine itself would write through a null pointer).
pub const VA_RECORD_POOL_EMPTY: Refusal = Refusal::new("buffer-va-record-pool-empty");
/// The readback-slots entry with another shape than the device arm with
/// CPU-access class and a UAV.
pub const READBACK_SLOTS_SHAPE: Refusal = Refusal::new("buffer-readback-slots-shape");
/// Device arm via test (b) with alloc class 2.
pub const READBACK_UNPORTED: Refusal = Refusal::new("buffer-readback-unported");
/// A lock of a GPU-only buffer.
pub const LOCK_ON_GPU_ONLY: Refusal = Refusal::new("lock-on-gpu-only");
/// A CPU read of a write-combined GPU-upload buffer.
pub const CPU_READ_OF_GPU_UPLOAD: Refusal = Refusal::new("cpu-read-of-gpu-upload");
/// The lock byte is not 1..=5.
pub const LOCK_UNKNOWN_MODE: Refusal = Refusal::new("lock-unknown-mode");
/// The booked purpose has no lock answer in the contract (readback, CPU-only,
/// or an upload with no persistent mapping).
pub const LOCK_PURPOSE_UNPORTED: Refusal = Refusal::new("lock-purpose-unported");
/// `mapped + offset` overflows the address space.
pub const LOCK_RANGE_OVERFLOW: Refusal = Refusal::new("lock-range-overflow");
/// A null record or lock record pointer.
pub const RECORD_NULL: Refusal = Refusal::new("buffer-record-null");
/// A hook ran before the device seam published the owner.
pub const DEVICE_MISSING: Refusal = Refusal::new("buffer-device-missing");
/// The install did not run (or did not record the slot-capacity address).
pub const NOT_INSTALLED: Refusal = Refusal::new("buffer-sites-not-installed");
/// The request's source is larger than the buffer.
pub const SOURCE_TOO_LARGE: Refusal = Refusal::new("buffer-source-too-large");
/// The acceleration-structure allocator's funnel call with a shape other
/// than the engine's readback arm (device, bind 0x100/0x200, class 2).
pub const BVH_SHAPE: Refusal = Refusal::new("buffer-bvh-shape");
/// A `+0x20` that is not one of the resources EngineHook published.
pub const UNKNOWN_KEY: Refusal = Refusal::new("buffer-unknown-key");
/// A generic-arm lock with a non-zero subresource: a buffer has only 0.
pub const LOCK_SUBRESOURCE: Refusal = Refusal::new("lock-buffer-subresource");
/// The release record carries engine-owned backing: native buffers have none.
pub const RECORD_UNRELEASED_OWNED: Refusal = Refusal::new("buffer-record-unreleased-owned");
/// The booked host object is not a buffer.
pub const HOST_NOT_BUFFER: Refusal = Refusal::new("buffer-host-not-buffer");
