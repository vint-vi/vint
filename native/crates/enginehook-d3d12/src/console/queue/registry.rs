//! The bounded registry of live console lists a queue's device created.

use std::sync::PoisonError;

use super::ConsoleQueue;
use crate::console::list::ConsoleList;
use crate::error::{Error, Result, Step};
use crate::object::{self, This};

/// The bound on live console lists: the title makes five, and a sixth is a
/// shape this registry refuses by name rather than growing without limit.
pub const LIVE_LISTS: usize = 16;

/// The live console lists the device created, each with the one reference the
/// queue owns. The entries are box addresses, not a second list object and not
/// a per-frame allocation; `register_list` adds the reference and `Drop`
/// releases it.
#[derive(Default)]
pub struct LiveLists {
    lists: Vec<usize>,
}

impl LiveLists {
    fn position(&self, list: *mut ConsoleList) -> Option<usize> {
        let key = list as usize;
        self.lists.iter().position(|entry| *entry == key)
    }
}

impl Drop for LiveLists {
    fn drop(&mut self) {
        for list in self.lists.drain(..) {
            // The registry's one reference: the boxed release frees the list
            // when this is its last reference and decrements it otherwise.
            object::release_boxed::<ConsoleList>(list as This);
        }
    }
}

impl ConsoleQueue {
    /// Registers one list this queue's device created. The registry adds one
    /// reference; a bounded-full registry is the named
    /// `console-list-registry-full`, never a silently untracked list.
    pub(crate) fn register_list(&self, list: *mut ConsoleList) -> Result<()> {
        let mut live = self.live.lock().unwrap_or_else(PoisonError::into_inner);
        if live.lists.len() >= LIVE_LISTS {
            return Err(Error::Unsupported {
                step: Step::CommandListCreation,
                shape: "console-list-registry-full",
            });
        }
        object::add_ref(list as This);
        live.lists.push(list as usize);
        Ok(())
    }

    /// Drops the registry reference for a list whose answer was refused, so an
    /// unhanded-out list is not kept alive by this queue.
    pub(crate) fn unregister_list(&self, list: *mut ConsoleList) {
        let mut live = self.live.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(index) = live.position(list) {
            live.lists.remove(index);
            object::release_boxed::<ConsoleList>(list as This);
        }
    }
}
