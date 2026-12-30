//! The per-drawable execute of an engine function, where the engine knows the
//! batch: a per-instance record's group count is CPU-written and final, so the
//! draw is a plain `DispatchMesh`, or nothing when it is 0.
//!
//! - Per-instance records (batch flag `+0xA4 & 4`): `x` is written only by the
//!   batcher's own CPU job, and no GPU cull list names such a batch.
//! - The job is over when the pass waited for its batcher: the pass record
//!   in the title TLS names the wait it did before recording. A pass with no
//!   wait, or for another batcher, proves nothing: the record executes
//!   indirectly, as every record of the shared pool the GPU writes.

use enginehook_seam::title_tls;

use super::*;

/// Batch: the object of its batcher, the flag byte, the per-instance flag
/// (`test byte [rax+0A4h], 4`, the row `batch_flag_test`).
const BATCH_OWNER: usize = 0x80;
pub(super) const BATCH_FLAGS: usize = 0xA4;
pub(super) const PER_INSTANCE: u8 = 4;
/// Title TLS: the pass record being recorded.
const TLS_PASS: usize = 0x10E8;
/// Batcher: its completion wait, which a pass record holds first, and the
/// object its batches hold at [`BATCH_OWNER`].
const BATCHER_WAIT: usize = 0x20;
const BATCHER_OWNER: usize = 0x150;

/// How a per-drawable record is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Run {
    /// The count is not known to be final: the title's `ExecuteIndirect`.
    Indirect,
    /// The final count is 0: no draw.
    Nothing,
    /// The final count.
    Direct(u32),
}

/// `waited` is the owner object of the batcher the pass waited for (0 for
/// none), `owner` the batch's.
pub fn run(flags: u8, waited: usize, owner: usize, x: u32) -> Run {
    if flags & PER_INSTANCE == 0 || waited == 0 || waited != owner {
        Run::Indirect
    } else if x == 0 {
        Run::Nothing
    } else {
        Run::Direct(x)
    }
}

/// Reads a field of the title's memory.
///
/// # Safety
/// `base + offset` is a live, aligned `T`.
unsafe fn field<T: Copy>(base: usize, offset: usize) -> T {
    // SAFETY: by contract.
    unsafe { ((base + offset) as *const T).read_volatile() }
}

/// The owner object of the batcher the pass on this thread waited for before
/// it recorded; 0 for a pass with no such wait.
///
/// # Safety
/// `tls` is a live title TLS block of a thread recording a pass (or 0).
unsafe fn waited_owner(tls: usize) -> usize {
    if tls == 0 {
        return 0;
    }
    // SAFETY: the pass record lives while its pass records; its first word is
    // null or the wait inside a live batcher.
    unsafe {
        let pass: usize = field(tls, TLS_PASS);
        if pass == 0 {
            return 0;
        }
        match field::<usize>(pass, 0) {
            0 => 0,
            wait => field(wait - BATCHER_WAIT, BATCHER_OWNER),
        }
    }
}

/// The hook: the caller keeps the batch in `r13` (row `batch_load`), and the
/// arena execute takes two arguments (it overwrites `r8` unread), so the batch
/// travels as the third.
#[unsafe(naked)]
pub extern "system" fn arena_batch_entry() {
    core::arch::naked_asm!("mov r8, r13", "jmp {hook}", hook = sym arena_batch_execute)
}

extern "system" fn arena_batch_execute(ctx: usize, address: usize, batch: usize) -> u64 {
    // SAFETY: the engine's live batch, which the caller has just read the
    // same flag from; this thread records a pass (`ctx` is its context).
    let (flags, owner, waited) = unsafe {
        let flags: u8 = field(batch, BATCH_FLAGS);
        if flags & PER_INSTANCE == 0 {
            (flags, 0, 0)
        } else {
            (flags, field(batch, BATCH_OWNER), waited_owner(title_tls::block()))
        }
    };
    // Only a per-instance record is the CPU's, in system memory; `run` does
    // not look at the count of any other.
    let x = if flags & PER_INSTANCE == 0 {
        card_record(address);
        0
    } else {
        arena_groups(address)
    };
    enginehook_telemetry::count_hot!(ARENA_EXECUTES);
    count(flags, x);
    match run(flags, waited, owner, x) {
        Run::Indirect => {
            if flags & PER_INSTANCE != 0 {
                enginehook_telemetry::count_hot!(BATCH_UNORDERED);
            }
            // SAFETY: the live batch the call was made with, as above.
            #[cfg(any(feature = "telemetry", feature = "diagnostics"))]
            unsafe {
                crate::mesh_bounds::pool(address, batch)
            };
            arena_indirect(ctx, address)
        }
        Run::Nothing => {
            #[cfg(any(feature = "telemetry", feature = "diagnostics"))]
            enginehook_d3d12::measure::mesh_groups::skipped();
            0
        }
        Run::Direct(groups) => {
            let direct = resolved(&DIRECT);
            // SAFETY: `ctx` is the title's own argument.
            let direct = unsafe { std::mem::transmute::<usize, extern "system" fn(usize, u32) -> u64>(direct) };
            direct(ctx, groups)
        }
    }
}

/// Full telemetry only: records with and without the per-instance flag, and
/// how many of the flagged ones draw nothing.
fn count(flags: u8, x: u32) {
    if flags & PER_INSTANCE == 0 {
        enginehook_telemetry::count_hot!(POOL_EXECUTES);
    } else {
        enginehook_telemetry::count_hot!(BATCH_EXECUTES);
        if x == 0 {
            enginehook_telemetry::count_hot!(BATCH_EMPTY);
        }
    }
}
