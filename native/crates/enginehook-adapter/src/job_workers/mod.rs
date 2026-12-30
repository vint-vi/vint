//! Seam `policy/pso-queue-workers`: the title's job queue 1 (the queue its
//! graphics PSO jobs run on) gets as many workers as the host machine can
//! keep busy, the way a PC title sizes its worker pool.
//!
//! Decision: the queue-1 configuration row the title reads once at its init.
//! The row is data in `.rdata`; the installer writes the host count into it
//! before the title runs. Nothing runs on the frame path.
//!
//! The count is a host fact computed once at install: logical processors − 2
//! (the draw-list and submit threads keep a core each), clamped to
//! `[title count, max_workers]`. `max_workers` (8) is a build fact from the
//! site row: the worker index indexes 8-entry tables. During loading queue 1
//! runs queue 0's file-opening jobs, each holding a buffered file handle;
//! the handles' blocks are native allocations (`crate::file_handles`,
//! installed first), so more workers than the title's do not run out of them.

mod install;
#[cfg(test)]
mod tests;

pub use install::{audit, install, install_table};

/// Seam of the queue-1 configuration row.
pub const SEAM: &str = "policy/pso-queue-workers";

/// Logical processors kept off the queue: the draw-list building thread and
/// the submit thread.
const KEPT_FREE: usize = 2;

/// Queue-1 worker count for a host with `logical` processors: `logical − 2`,
/// never below the title's own count and never above the build's maximum.
pub fn worker_count(logical: usize, title: u32, max: u32) -> u32 {
    let wanted = u32::try_from(logical.saturating_sub(KEPT_FREE)).unwrap_or(u32::MAX);
    wanted.clamp(title, max.max(title))
}
