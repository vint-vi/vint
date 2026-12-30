//! The instance constants pool's exhaustion, a named stop.
//!
//! - The title has no handling there: it goes on with a start of `-1` (a bit
//!   clear 512 MiB past the bitmap, a block 16 bytes before the pool). With
//!   256-byte blocks (rows `pool-units`, `pool-free-align`) both stop here by
//!   name instead.
//! - **Inputs** (registers the title holds at both paths, moved by the call
//!   stub): the request's units (`edx`, after the units row: 16 per 256-byte
//!   block), the pool limit in units (`r9d`), the bitmap (`r10`, one set bit
//!   per free unit) and the cursor the attempt started from (`eax`).
//! - **Failure**: `descriptor-constants-pool-exhausted`, with the request, the
//!   capacity, the free units and the longest free run (full or fragmented).
//!
//! Capacity: the pool is made `scale` times the title's
//! ([`super::frame_pools::Parts`]), because a 16-byte request takes a whole
//! 256-byte block.

use enginehook_contract::refusal::{Refusal, Value, hex, stop_with};

use super::arena_rows::SEAM_NODES;
use crate::cpu_heaps::far_jump;

/// The pool has no free run for the request.
pub const EXHAUSTED: Refusal = Refusal::new("descriptor-constants-pool-exhausted");

/// One pool unit.
const UNIT: u64 = 16;

/// `mov rcx, rdx; mov rdx, r9; mov r8, r10; mov r9, rax`: the units, limit,
/// bitmap and cursor as [`exhausted`]'s arguments.
const ARGS: [u8; 12] = [0x48, 0x89, 0xD1, 0x4C, 0x89, 0xCA, 0x4D, 0x89, 0xD0, 0x49, 0x89, 0xC1];

/// The call stub the two exhaustion rows install: the argument moves, then
/// an absolute jump to [`exhausted`] (it never returns).
pub(super) fn exhausted_stub() -> Vec<u8> {
    let mut stub = ARGS.to_vec();
    stub.extend_from_slice(&far_jump(exhausted as *const () as usize));
    stub
}

/// Free units and the longest free run among the first `limit` bits.
pub(super) fn census(words: &[u32], limit: u32) -> (u64, u64) {
    let (mut free, mut run, mut longest) = (0u64, 0u64, 0u64);
    for bit in 0..limit as usize {
        let set = words.get(bit / 32).is_some_and(|word| word >> (bit % 32) & 1 != 0);
        if set {
            free += 1;
            run += 1;
            longest = longest.max(run);
        } else {
            run = 0;
        }
    }
    (free, longest)
}

/// Reads the bitmap once for the log and stops.
pub extern "system" fn exhausted(units: u64, limit: u64, bitmap: u64, cursor: u64) -> ! {
    let (units, limit, cursor) = (units & 0xFFFF_FFFF, limit & 0xFFFF_FFFF, cursor & 0xFFFF_FFFF);
    let words = (limit as usize).div_ceil(32);
    let (free, longest) = if bitmap == 0 || words == 0 {
        (0, 0)
    } else {
        // SAFETY: the bitmap allocated for `limit` bits, which the title's own scan
        // just read.
        let words = unsafe { std::slice::from_raw_parts(bitmap as *const u32, words) };
        census(words, limit as u32)
    };
    let frames = enginehook_seam::stack::title_chain_here(10);
    stop_with(
        SEAM_NODES,
        EXHAUSTED,
        &[
            ("units", Value::U(units)),
            ("bytes", Value::U(units * UNIT)),
            ("limit_units", Value::U(limit)),
            ("capacity_bytes", Value::U(limit * UNIT)),
            ("free_units", Value::U(free)),
            ("longest_free_run", Value::U(longest)),
            ("cursor", Value::U(cursor)),
            ("bitmap", hex(bitmap)),
            ("title_frames", Value::Show(&frames)),
        ],
    )
}
