//! GPU memory allocator: placed resources in large heaps. What a PC title
//! does instead of one committed resource per object.
//!
//! There is no sub-allocator for small buffers. The engine's buffer record needs one
//! `ID3D12Resource` per record: the engine returns `GetGPUVirtualAddress` of `+0x20`
//! (the resource base, never base + offset), `update_b` barriers `+0x20`, and the
//! release keys and `Release`s `+0x20`. A range of a shared buffer would hand the
//! engine a wrong address and one resource for many records.
//!
//! # Why our own, not `gpu-allocator`
//!
//! `gpu-allocator` 0.28 does accept the workspace's `windows` 0.62, so types
//! would match. It is still the wrong tool here:
//!
//! - it has no `D3D12_HEAP_TYPE_GPU_UPLOAD` memory location (CPU writes
//!   straight into VRAM, the product's per-frame data class); only default,
//!   upload and readback exist;
//! - its heap-tier handling and block choice are its own (a walk over a
//!   memory type's blocks), and its allocator is a single `&mut` object, so
//!   per-class locking would have to wrap it from outside;
//! - it keeps its own bookkeeping alongside ours (names, leak reports) that
//!   the hot path pays for.
//!
//! Ours is a few hundred lines: a TLSF range allocator ([`range`]), a pool of
//! blocks found by bitmaps on each block's O(1) free bound ([`pool`]),
//! and one `Mutex` per (class, category, size class) pool.
//!
//! # Keeping heaps close to what is allocated in them
//!
//! - GPU-written memory and sampled textures never share a heap
//!   ([`HeapCategory`]): the streaming churn of sampled textures does not pin
//!   long-lived render targets' blocks, and the written heaps carry a high
//!   residency priority.
//! - Ray-tracing memory has two categories of its own: written by the GPU
//!   like the render targets, but made and freed by streaming. Structures are
//!   256-byte ranges of one buffer over the whole block, with no resource of
//!   their own: DXR names them by address. Their scratch and decode outputs
//!   are in other states and live about a second: placed buffers, apart.
//! - Two size classes per category: requests up to 1/32 of an 8 MiB block in
//!   small blocks, up to 4 MiB (sampled textures: 16 MiB, ray-tracing
//!   memory: 32 MiB) in 64 MiB blocks, anything bigger in a heap of its own released
//!   with it. Like-sized ranges reuse each other's holes, and a small block
//!   empties (and goes back) far sooner than a big one.
//! - Sampled textures the device grants it are placed at 4 KiB
//!   (`D3D12_SMALL_RESOURCE_PLACEMENT_ALIGNMENT`) instead of 64 KiB.
//! - Buffers of the buffer pools are placed tight (256 B) when the device
//!   grants `D3D12_TIGHT_ALIGNMENT_TIER_1`: still one `ID3D12Resource` per
//!   buffer, so the engine's one-resource-per-record ABI holds.
//! - Heaps are made ahead of demand by the heap reserve thread
//!   ([`reserve`], [`reserve_thread`]): each pool keeps a reserve of empty
//!   blocks sized from its recent demand and the memory budget, so a create
//!   does not call `CreateHeap` on the title's thread in steady state. An
//!   emptied block stays in the pool and the same thread gives surplus back
//!   with hysteresis; without the thread (tests) a pool keeps one spare.
//! - A request makes a block itself only when no block, reserve included,
//!   can hold it (`alloc/reserve-miss`): after the near candidates, the best
//!   block past the request's TLSF bucket is tried
//!   ([`range::guaranteed_bound`]).
//! - Pool blocks and written-once dedicated heaps skip the creation zero
//!   fill ([`heaps::not_zeroed`]).
//!
//! # Contract
//!
//! - The class is the plan's purpose: GPU-only is [`HeapKind::Default`],
//!   CPU-write/GPU-read is [`HeapKind::Upload`] or [`HeapKind::GpuUpload`]
//!   (a distinct class; a device without it refuses by name, never receives
//!   upload memory instead), readback is [`HeapKind::Readback`].
//! - Upload, GPU-upload and readback memory holds buffers only.
//! - The caller (the ResourceBook) frees only after the GPU is done: the
//!   allocator tracks no fences. [`Allocator::free_placed`] releases the
//!   resource first and then returns the range.
//! - Every failure is a named [`Refusal`]; there is no other heap type and no
//!   committed-resource path behind it.

mod build_blocks;
mod castable;
pub mod heaps;
mod info_cache;
mod made_log;
pub mod pool;
pub mod range;
pub mod reserve;
pub mod reserve_thread;
mod rooms;
mod structure_block;
pub mod trace;

#[cfg(test)]
pub(crate) mod tests;
#[cfg(test)]
mod tests_fit;
#[cfg(test)]
mod tests_info;
#[cfg(test)]
mod tests_uav;
#[cfg(test)]
pub(crate) mod tests_tight;
#[cfg(test)]
mod tests_rooms;
#[cfg(test)]
mod tests_reserve;
#[cfg(test)]
mod tests_title_room;
#[cfg(test)]
mod tests_replay;

use enginehook_contract::refusal::Refusal;
use enginehook_telemetry::counters;

pub use build_blocks::BUILD_BLOCK_BYTES;
pub use heaps::{Allocation, Allocator, AllocatorConfig, CategoryStats, HeapCategory, PlacedResource};
pub use structure_block::StructureRange;

pub use crate::heap::HeapKind;

counters! {
    pub HEAP_CREATE = "alloc/heap-create";
    // Time inside the host `CreateHeap` (with its residency priority).
    pub HEAP_CREATE_TIME = "alloc/heap-create-time";
    // Time inside the host `CreatePlacedResource` / `CreatePlacedResource2`.
    pub PLACED_CREATE_TIME = "alloc/placed-create-time";
    // `placed-create-time` split by how many other threads were inside a
    // placed create when this one entered (`heaps::Inside`): alone, beside
    // one, beside more. A call that costs the same alone and beside others
    // waits for nobody in the driver.
    pub PLACED_CREATE_ALONE_TIME = "alloc/placed-create-alone-time";
    pub PLACED_CREATE_BESIDE_ONE_TIME = "alloc/placed-create-beside-one-time";
    pub PLACED_CREATE_BESIDE_MORE_TIME = "alloc/placed-create-beside-more-time";
    // Of `placed-create-time`: the calls over 50 us, which a call that only
    // works does not reach (the usual one takes 6 us on an idle machine).
    pub PLACED_CREATE_LONG_TIME = "alloc/placed-create-long-time";
    // Time inside the host `CreateCommittedResource` of a committed buffer.
    pub COMMITTED_CREATE_TIME = "alloc/committed-create-time";
    // Of `heap-create-time`: heaps made on the requesting thread (a reserve
    // miss or a dedicated heap), not on the reserve thread.
    pub HEAP_CREATE_CALLER_TIME = "alloc/heap-create-caller-time";
    // Time of a placement's size and alignment: the remembered answer
    // (`info_cache`) or the driver's.
    pub ALLOCATION_INFO_TIME = "alloc/allocation-info-time";
    // Placements whose answer was not remembered: `GetResourceAllocationInfo`
    // was called (once or twice).
    pub ALLOCATION_INFO_ASKED = "alloc/allocation-info-asked";
    // Time of the range choice in a pool (or a dedicated heap), lock included.
    pub RANGE_TIME = "alloc/range-time";
    // Time inside `Map` of a new upload or readback buffer.
    pub MAP_TIME = "alloc/map-time";
    // Placed resources freed by the reserve thread for a title thread
    // ([`heaps::Allocator::free_later`]): bytes.
    pub RETIRED_FREE = "alloc/retired-free";
    pub HEAP_DESTROY = "alloc/heap-destroy";
    pub ALLOC = "alloc/alloc";
    pub FREE = "alloc/free";
    pub DEDICATED = "alloc/dedicated";
    pub SMALL_PLACEMENT = "alloc/small-placement";
    // Buffers placed tight: bytes placed (256 B multiples).
    pub TIGHT_PLACEMENT = "alloc/tight-placement";
    // Bytes a tight buffer did not take against the 64 KiB placement.
    pub TIGHT_SAVED = "alloc/tight-saved";
    // A pool block made on the requesting thread (the reserve had no room):
    // bytes. Steady state should keep this near 0.
    pub RESERVE_MISS = "alloc/reserve-miss";
    // Pool ticks in which requests took empty blocks; units = blocks (misses
    // included).
    pub RESERVE_TAKEN = "alloc/reserve-taken";
    // Time the reserve thread takes to make one block.
    pub RESERVE_CREATE_TIME = "alloc/reserve-create-time";
    // Blocks the reserve thread made ahead of demand / gave back / failed to
    // make: bytes.
    pub RESERVE_FILL = "alloc/reserve-fill";
    pub RESERVE_TRIM = "alloc/reserve-trim";
    pub RESERVE_FAIL = "alloc/reserve-fail";
    // Wakes and ticks of the reserve thread, and those that planned (each
    // samples every pool under its lock), timed.
    pub RESERVE_WAKES = "alloc/reserve-wakes";
    pub RESERVE_PLANS = "alloc/reserve-plans";
}

pub const ALLOC_GPU_UPLOAD_UNSUPPORTED: Refusal = Refusal::new("alloc-gpu-upload-unsupported");
pub const ALLOC_BUFFERS_ONLY: Refusal = Refusal::new("alloc-class-buffers-only");
pub const ALLOC_HEAP_CREATE: Refusal = Refusal::new("alloc-heap-create-failed");
pub const ALLOC_PLACED_CREATE: Refusal = Refusal::new("alloc-placed-resource-failed");
/// A structure's range came from a block with no structure buffer.
pub const ALLOC_STRUCTURE_RANGE: Refusal = Refusal::new("alloc-structure-range");
pub const ALLOC_INVALID_DESC: Refusal = Refusal::new("alloc-invalid-resource-desc");
pub const ALLOC_BAD_CONFIG: Refusal = Refusal::new("alloc-bad-config");
pub const ALLOC_MAP_FAILED: Refusal = Refusal::new("alloc-map-failed");
/// `SetResidencyPriority` on a GPU-written heap failed: the heap is dropped,
/// never kept at the default priority.
pub const ALLOC_PRIORITY: Refusal = Refusal::new("alloc-residency-priority-failed");
