//! The update thread's "data ready" signal, the PC form of the console's
//! CPU-written cell plus GPU memory wait.
//!
//! - **Cell**: the 8 bytes the device create decides with an engine function.
//!   Only the CPU writes it; the GPU no longer reads it, so it is this one
//!   static word of plain RAM ([`register_update_cell`]).
//! - **Producer**: the engine stores the update counter into the cell after
//!   its `clwb` write-back loop; the adapter's hook runs the engine's own
//!   store, then [`signal_update`] tells the queues' timeline the cell's
//!   value. The counter only increments (its one writer), so a lower value is
//!   refused by name.
//! - **Consumer**: list slot `0x250` (`comparison 7`, `>=`, on this cell)
//!   records the reference on the list ([`ConsoleList::wait_update`]); its
//!   batch stays on the CPU until the value is signalled. The wait moves from
//!   mid-list to the batch's start, which is correct because the producer
//!   never waits on GPU work.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::console::queue::EngineTimeline;
use crate::error::Error;

/// The cell the engine writes the update counter into.
static CELL: AtomicU64 = AtomicU64::new(0);
static REGISTERED: AtomicBool = AtomicBool::new(false);

/// A second cell registration.
pub const UPDATE_CELL_SECOND: &str = "update-cell-second";

/// The cell's address once the allocation decision ran, else 0.
pub fn update_cell_registered() -> u64 {
    if REGISTERED.load(Ordering::Acquire) { CELL.as_ptr() as u64 } else { 0 }
}

/// Answers the cell; once per process.
pub fn register_update_cell() -> Result<*mut u64, &'static str> {
    if REGISTERED.swap(true, Ordering::AcqRel) {
        return Err(UPDATE_CELL_SECOND);
    }
    Ok(CELL.as_ptr())
}

/// Tells the queues of `timeline` the cell's current value, after the engine's store.
pub fn signal_update(timeline: &EngineTimeline) -> Result<u64, &'static str> {
    timeline.update(|| CELL.load(Ordering::Acquire)).map_err(|error| match error {
        Error::Unsupported { shape, .. } => shape,
        other => other.name(),
    })
}
