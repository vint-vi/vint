//! The console allocators alive on one device, by the address the title holds.
//!
//! A frame list's create names its allocator by that address. The registry
//! holds no reference: an allocator enters it when it is made and leaves it
//! when its box is freed, so one the title released is gone.

use std::sync::{Mutex, PoisonError};

#[derive(Clone, Copy)]
struct Entry {
    raw: usize,
    /// The console type the title asked for: `0` direct, `2` compute.
    list_type: u32,
    /// Whether the one frame list that records into it exists. The title's ten
    /// allocator/list pairs (loop `r13=1..10`) are one frame list per allocator; a
    /// second frame list on the same allocator is a shape the title never makes
    /// and is refused by name.
    claimed: bool,
}

/// See the module text.
#[derive(Default)]
pub struct Registry(Mutex<Vec<Entry>>);

impl Registry {
    fn with<R>(&self, raw: usize, act: impl FnOnce(&mut Entry) -> R) -> Option<R> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).iter_mut().find(|entry| entry.raw == raw).map(act)
    }

    /// The box at `raw` was made.
    pub(super) fn enter(&self, raw: usize, list_type: u32) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).push(Entry { raw, list_type, claimed: false });
    }

    /// The box at `raw` is being freed; its address may come back.
    pub(super) fn leave(&self, raw: usize) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).retain(|entry| entry.raw != raw);
    }

    /// The type of the live allocator at `raw`; `None` for null, for one of
    /// another device and for a released one.
    pub fn list_type(&self, raw: usize) -> Option<u32> {
        self.with(raw, |entry| entry.list_type)
    }

    /// Claims the allocator at `raw` for the one frame list that records into
    /// it; `false` when it is not alive here or already taken.
    pub fn claim(&self, raw: usize) -> bool {
        self.with(raw, |entry| !std::mem::replace(&mut entry.claimed, true)).unwrap_or(false)
    }

    /// Gives a claimed allocator back after a list create refused.
    pub fn unclaim(&self, raw: usize) {
        self.with(raw, |entry| entry.claimed = false);
    }

    /// Allocators alive.
    pub fn len(&self) -> usize {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).len()
    }
}

#[cfg(test)]
#[path = "allocator_registry_tests.rs"]
mod tests;
