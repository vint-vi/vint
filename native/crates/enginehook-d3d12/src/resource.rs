//! Host resources: what a book plan becomes on the PC.
//!
//! [`D3d12Backend`] is the book's backend. It performs the host operations a
//! [`Plan`](enginehook_contract::plan::Plan) names and never reads an engine
//! record: the heap is chosen by the plan's
//! [`Purpose`](enginehook_contract::plan::Purpose) alone (GPU-only: default
//! heap; upload and readback: their mapped heaps; CPU-only: plain host RAM,
//! no D3D12 object). Content is copied asynchronously by the
//! [`upload::Uploader`] and proven by a fence value; no upload waits for the
//! GPU.

pub mod alloc;
pub mod backend;
pub mod buffer;
pub mod buffer_copy;
pub mod buffer_readback;
pub mod buffer_view;
pub mod cpu;
pub mod cpu_write;
pub mod loads;
pub mod readback_copy;
pub mod proven;
pub(crate) mod queue_layout;
pub use queue_layout::{ask_copy_queue, CopyQueueAsked};
pub mod recycle;
pub mod release;
pub mod ring;
pub mod stage;
mod stage_ahead;
pub mod upload;
mod upload_allocators;
pub use upload_allocators::COUNTERS as UPLOAD_ALLOCATOR_COUNTERS;
mod upload_lanes;
pub use upload_lanes::COUNTERS as UPLOAD_LANE_COUNTERS;
mod upload_order;
pub use upload_order::COUNTERS as UPLOAD_ORDER_COUNTERS;
pub mod upload_queues;
mod upload_region;
pub mod upload_stall;
#[cfg(feature = "diagnostics")]
pub(crate) mod upload_trace;

#[cfg(test)]
pub(crate) mod tests;
#[cfg(test)]
pub(crate) mod tests_buffer_view;
#[cfg(test)]
mod tests_cpu_write;
#[cfg(test)]
mod tests_held;
#[cfg(test)]
mod tests_readback_copy;
#[cfg(test)]
mod tests_release;
#[cfg(test)]
mod tests_recycle;
#[cfg(test)]
mod tests_upload_class;

pub use backend::{D3d12Backend, HostResource};
pub use buffer::HostBuffer;
pub use cpu::CpuBlock;
pub use upload::Uploader;
