//! Readback children: a texture or buffer in video memory whose content the engine
//! reads on the CPU through a pointer it asked for once.
//!
//! The parent stays a `GpuOnly` entry of the book. Its child is a separate
//! booked `Purpose::Readback` buffer (the book owns both); this table only
//! ties the two keys together, by generation, so the parent's release finds
//! the child to release, and records the last copy's fence the engine's
//! readiness gate waited for. No lookup by address, no lazy creation: a child
//! is attached once, at the engine decision that asks the CPU address.

use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, PoisonError};

use super::{Key, Refusal};

/// A second child for a parent that already has one.
pub const TWICE: Refusal = Refusal::new("readback-child-twice");
/// A child whose own key is its parent's.
pub const SELF_CHILD: Refusal = Refusal::new("readback-child-self");

/// One parent's readback child.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadbackChild {
    /// The texture or buffer (its key and generation).
    pub parent: Key,
    /// The `Purpose::Readback` buffer the copies land in.
    pub child: Key,
    /// The buffer's mapped pointer, handed to the engine.
    pub mapped: usize,
    /// Bytes per row in the buffer (the engine's own pitch).
    pub row_pitch: u32,
    /// Rows in the buffer.
    pub rows: u32,
    /// The fence value of the last copy the engine's readiness gate waited
    /// for (0: none yet).
    pub last_copy: u64,
}

/// The parent -> child ties of the book, one per texture or buffer the engine
/// reads back. Every release of a buffer asks for one.
#[derive(Debug, Default)]
pub struct ReadbackChildren {
    ties: Mutex<HashMap<Key, ReadbackChild>>,
}

impl ReadbackChildren {
    fn lock(&self) -> MutexGuard<'_, HashMap<Key, ReadbackChild>> {
        self.ties.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Ties `child` to its parent. A parent with a child already, or a child
    /// that names its own parent, is refused by name and nothing changes.
    pub fn attach(&self, child: ReadbackChild) -> Result<(), Refusal> {
        if child.parent == child.child {
            return Err(SELF_CHILD);
        }
        let mut ties = self.lock();
        if ties.contains_key(&child.parent) {
            return Err(TWICE);
        }
        ties.insert(child.parent, ReadbackChild { last_copy: 0, ..child });
        Ok(())
    }

    /// The child of `parent` (same index and generation), if any.
    pub fn of(&self, parent: Key) -> Option<ReadbackChild> {
        self.lock().get(&parent).copied()
    }

    /// Records the fence of a copy into `parent`'s child that the readiness
    /// gate waited for. Values only rise; `false` when `parent` has no child.
    pub fn copied(&self, parent: Key, fence: u64) -> bool {
        let mut ties = self.lock();
        match ties.get_mut(&parent) {
            Some(tie) => {
                tie.last_copy = tie.last_copy.max(fence);
                true
            }
            None => false,
        }
    }

    /// Removes and answers `parent`'s tie (its release): the caller releases
    /// the child key in the book.
    pub fn detach(&self, parent: Key) -> Option<ReadbackChild> {
        self.lock().remove(&parent)
    }

    /// Live ties.
    pub fn len(&self) -> usize {
        self.lock().len()
    }

    /// No live tie.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}
