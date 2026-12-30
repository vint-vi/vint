//! Seams `create/update-cell` and `frame/update-ready`: the update thread's
//! "data ready" signal.
//!
//! - **`create/update-cell`**: the device create's function, the cell the
//!   update counter is stored into. Answered with the console layer's one cell
//!   ([`register_update_cell`]).
//! - **`frame/update-ready`**: the engine's call of the engine's store of the
//!   counter into the cell, after its `clwb` write-back loop. The hook runs
//!   that engine function itself, then tells the queues' timeline the stored
//!   value ([`signal_update`]).
//! - **`create/update-initial`**: the device create's first call after its
//!   initial store `cell = counter` (the counter is static 1 in `.data`). The
//!   GPU's first update wait asks for that value before any update-ready
//!   store, so the hook tells the queues the stored value ([`signal_update`]),
//!   then runs the call's own target.

use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::refusal::{Refusal, stop};
use enginehook_d3d12::console::update::{register_update_cell, signal_update};
use enginehook_telemetry::count;

/// Seam of the cell allocation.
pub const SEAM_UPDATE_CELL: &str = "create/update-cell";
/// Seam of the producer's store.
pub const SEAM_UPDATE_READY: &str = "frame/update-ready";
/// Seam of the device create's initial store.
pub const SEAM_UPDATE_INITIAL: &str = "create/update-initial";
/// The cell request the engine makes (`ecx`, `edx`).
pub const CELL_BYTES: usize = 8;
pub const CELL_ALIGN: usize = 8;

enginehook_telemetry::counters! {
    pub UPDATE_SIGNALS = "device/update-signals";
    pub UPDATE_REFUSED = "device/update-refused";
}

const CELL_SHAPE: Refusal = Refusal::new("update-cell-shape");
/// A store before the device seam has published its owner.
const TIMELINE_MISSING: Refusal = Refusal::new("update-timeline-missing");
const STORE_MISSING: Refusal = Refusal::new("update-store-missing");

/// The engine's own store function, the call's target, recorded by the
/// installer from the verified row before it patches.
static STORE: AtomicUsize = AtomicUsize::new(0);

/// The call after the initial store, the call's target, recorded by the
/// installer from the verified row.
static QUEUE_INIT: AtomicUsize = AtomicUsize::new(0);

/// Records the call the initial-value hook runs; `false` for a null target.
pub fn set_queue_init(target: usize) -> bool {
    QUEUE_INIT.store(target, Ordering::Release);
    target != 0
}

/// Records the engine store the producer hook runs; `false` for a null target.
pub fn set_store(target: usize) -> bool {
    STORE.store(target, Ordering::Release);
    target != 0
}

/// The request's shape: exactly the engine's `(8, 8)`.
pub fn validate_cell(size: usize, align: usize) -> Result<(), Refusal> {
    if size != CELL_BYTES || align != CELL_ALIGN {
        return Err(CELL_SHAPE);
    }
    Ok(())
}

pub extern "system" fn update_cell_alloc(size: usize, align: usize) -> *mut u64 {
    let result = validate_cell(size, align).and_then(|()| register_update_cell().map_err(Refusal::new));
    match result {
        Ok(cell) => cell,
        Err(refusal) => {
            count!(UPDATE_REFUSED);
            stop(SEAM_UPDATE_CELL, refusal)
        }
    }
}

/// Tells the device's queues the value the engine stored, or stops at `seam`.
fn tell_queues(seam: &'static str) {
    let told = super::owner()
        .ok_or(TIMELINE_MISSING)
        .and_then(|owner| signal_update(owner.frame().engine()).map_err(Refusal::new));
    match told {
        Ok(_) => count!(UPDATE_SIGNALS),
        Err(refusal) => {
            count!(UPDATE_REFUSED);
            stop(seam, refusal)
        }
    }
}

pub extern "system" fn update_ready() {
    let store = STORE.load(Ordering::Acquire);
    if store == 0 {
        count!(UPDATE_REFUSED);
        stop(SEAM_UPDATE_READY, STORE_MISSING)
    }
    // SAFETY: the engine's own function (no arguments, no result), the
    // verified target of the row's call.
    let store: extern "system" fn() = unsafe { std::mem::transmute(store) };
    store();
    tell_queues(SEAM_UPDATE_READY);
}

/// The call-site hook of an engine function: the cell already holds the
/// engine's initial value, so the queues are told it before the engine goes
/// on.
pub extern "system" fn update_initial(a1: usize, a2: usize, a3: u32) -> u64 {
    let target = QUEUE_INIT.load(Ordering::Acquire);
    if target == 0 {
        count!(UPDATE_REFUSED);
        stop(SEAM_UPDATE_INITIAL, STORE_MISSING)
    }
    tell_queues(SEAM_UPDATE_INITIAL);
    // SAFETY: the site table names this place, and its bytes were checked at
    // install.
    let init: extern "system" fn(usize, usize, u32) -> u64 = unsafe { std::mem::transmute(target) };
    init(a1, a2, a3)
}
