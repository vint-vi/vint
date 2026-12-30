//! The GPU address of BLAS geometry the title carves out of its R3..R5 arena.
//!
//! - **Object**: `12 * n` bytes of float3 positions (copied from a 16-byte
//!   stride source) and `6 * tris` bytes of R16 indices (memcpy). CPU-written
//!   once, GPU-read by the build: the arena is that one CPU-written / GPU-read
//!   allocation.
//! - **Allocation**: none: the booked arena buffer (`Plan::Arena` over the
//!   same memory) already holds the bytes; the answer is
//!   `arena.gpu_va + (cpu - arena.cpu_base)`.
//! - **Completion / retirement**: the title's own (the build is recorded on
//!   its list in the same frame; heap 1 is the title's transient arena).
//! - **Failure**: an address outside the registered arena (or before the
//!   regions seam registered it) is `xdxr-geometry-outside-arena`, a
//!   `STRICT STOP`. The hook only has the address, so it checks 1 byte; the
//!   full length is checked at the build (`acceleration-geometry-range`).

use enginehook_contract::refusal::{Refusal, hex, stop_with};
use enginehook_d3d12::descriptor::arena;
use enginehook_telemetry::count;

use super::SEAM;

enginehook_telemetry::counters! {
    pub ARENA_GEOMETRY_REQUESTS = "xdxr/arena-geometry-requests";
    pub ARENA_GEOMETRY_APPLIED = "xdxr/arena-geometry-applied";
}

/// A geometry address the title formed outside the registered arena.
pub const OUTSIDE_ARENA: Refusal = Refusal::new("xdxr-geometry-outside-arena");

/// The answer for one CPU address: its GPU VA in the arena buffer.
pub fn geometry_va(cpu: u64) -> Result<u64, Refusal> {
    arena::gpu_address(cpu, 1).ok_or(OUTSIDE_ARENA)
}

/// The host side of the redirected call (`rcx` = the CPU address stored, `rax`
/// = the GPU VA the record receives).
pub extern "system" fn arena_geometry_va(cpu: u64) -> u64 {
    count!(ARENA_GEOMETRY_REQUESTS);
    match geometry_va(cpu) {
        Ok(gpu) => {
            count!(ARENA_GEOMETRY_APPLIED);
            gpu
        }
        Err(refusal) => stop_with(
            SEAM,
            refusal,
            &[("cpu", hex(cpu)), ("arena-offset", hex(arena::cpu_offset(cpu).unwrap_or(u64::MAX)))],
        ),
    }
}
