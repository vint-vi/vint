//! The chunk probe's forced load (cargo feature `chunk-probe-all`, compiled
//! out of the product): once the title reaches gameplay it asks every store
//! the probe watches to stream in every asset it has, a small batch at a
//! time, through the engine's own request, and gives each batch back through
//! the engine's own release before the next. Every class-B chunk then goes
//! through its place and the probe's protection, so CPU readers that run at
//! load, at place or soon after are named without having to visit the asset
//! in play.
//!
//! - **Where**: the streaming update is redirected to [`update`], which runs one driver step on the engine's thread, before
//!   the engine's update, with no engine lock held. Rows: `sites/chunk-probe-all.toml`.
//! - **Which assets**: the module registry (`{module*, ..}` entries) gives every streaming module; a module whose vtable slot
//!   3 (its place) is a row's `store-module` target is that store's. Its slots are the pool template's (count `+0x44`,
//!   occupancy bitmap `+0x60`, pool `+0x38`), the engine's own slot test.
//! - **Request / release**: the engine's own request (row `request_call`), and its
//!   release of a slot it asked with flag 1: clear the flag, then remove. A slot the game already asked or has loaded is left
//!   alone (`busy`).
//! - **Bounds**: one batch of at most [`BATCH`] assets in flight; it ends
//!   when every asset is loaded or after [`BATCH_TICKS`] updates (counted
//!   `timedout`, released all the same: a diagnostic, never a product wait).

use enginehook_contract::refusal::Refusal;

/// Assets asked per batch (memory stays bounded by one batch).
pub const BATCH: usize = 16;
/// Slots examined per planning call (keeps one step short).
pub const SCAN: u32 = 1 << 16;
/// Updates a batch may take before it is released as timed out.
pub const BATCH_TICKS: u32 = 3600;
/// Updates after gameplay begins before the first batch (the title settles).
pub const SETTLE_TICKS: u32 = 600;

pub(super) const NO_MODULES: Refusal = Refusal::new("chunk-probe-all-no-modules");

/// The slots of one module, as the planner sees them.
pub trait Slots {
    fn count(&self) -> u32;
    fn occupied(&self, slot: u32) -> bool;
}

/// Where planning goes on: the module (index in the driven list) and slot.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Cursor {
    pub module: usize,
    pub slot: u32,
}

/// One planned batch: occupied slots of one module, ascending. `last`: the
/// module has no slot after this batch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Batch {
    pub module: usize,
    pub slots: Vec<u32>,
    pub last: bool,
}

/// The next batch: at most `max` occupied slots of the cursor's module,
/// examining at most `scan` slots; `None` once every module is done. A batch
/// never spans two modules; it may be empty (scan budget spent, or a module
/// with no occupied slot left, then `last`).
pub fn next_batch<S: Slots>(cursor: &mut Cursor, modules: &[S], max: usize, scan: u32) -> Option<Batch> {
    let module = modules.get(cursor.module)?;
    let count = module.count();
    let mut slots = Vec::with_capacity(max.min(64));
    let mut slot = cursor.slot;
    let mut examined = 0;
    while slot < count && slots.len() < max && examined < scan {
        if module.occupied(slot) {
            slots.push(slot);
        }
        slot += 1;
        examined += 1;
    }
    let batch = Batch { module: cursor.module, slots, last: slot >= count };
    if batch.last {
        *cursor = Cursor { module: cursor.module + 1, slot: 0 };
    } else {
        cursor.slot = slot;
    }
    Some(batch)
}

/// Per-module tallies, logged when the module is done.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    /// Assets this driver asked.
    pub requested: u32,
    /// Asked assets that reached loaded (went through their place).
    pub placed: u32,
    /// Slots the game had already asked or loaded (left alone).
    pub busy: u32,
    /// Asked assets not loaded within [`BATCH_TICKS`].
    pub timedout: u32,
}

/// Gameplay as the loading-screen context says it: true once the context
/// goes back to none (0) after a load context (`min..=max`, row fields),
/// false again while any context is active.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Gameplay {
    loaded: bool,
    active: bool,
}

impl Gameplay {
    pub const fn new() -> Self {
        Self { loaded: false, active: false }
    }

    pub fn set(&mut self, context: u32, min: u32, max: u32) {
        if (min..=max).contains(&context) {
            self.loaded = true;
        }
        self.active = context == 0 && self.loaded;
    }

    pub const fn active(self) -> bool {
        self.active
    }
}
