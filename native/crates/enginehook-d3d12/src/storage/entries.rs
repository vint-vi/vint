//! Queue-entry accounting (pure; the tests drive it with a fake queue).
//!
//! Every entry enqueued on a DirectStorage queue, a request, a status write
//! or a signal, takes one of the queue's slots until DirectStorage completes
//! it, and an enqueue with no empty slot **blocks** the calling thread
//! (`IDStorageQueue::EnqueueRequest` / `EnqueueStatus` / `EnqueueSignal`
//! reference pages). `IDStorageQueue::Query` answers the empty slots
//! (`DSTORAGE_QUEUE_INFO::EmptySlotCount`, `capacity - 1` when empty).
//!
//! A load costs one request; its batch closes with one status write and one
//! signal. A load is enqueued on the caller's thread only when it fits with
//! its batch's close still reserved, so the close always fits too and no
//! enqueue on that thread ever blocks. What does not fit goes, in order, to
//! the storage worker (`deferred.rs`).

/// The entries a batch's close takes: one status write, one signal.
pub const CLOSE: u32 = 2;
/// The entries a load needs free: its request and its batch's close.
pub const LOAD: u32 = 1 + CLOSE;
/// Loads per batch before it closes on its own (a drain call's flush closes
/// it earlier). Bounds what one unsignalled batch holds in the queue, so a
/// full queue always holds a signal the worker can wait on
/// ([`wait_target`]), and keeps the per-load cost near one entry.
pub const BATCH_LOADS: u32 = 64;

/// What the next operation needs free and what it consumes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    /// A load's request: needs [`LOAD`], consumes one.
    Request,
    /// A batch close: needs and consumes [`CLOSE`] (reserved by its loads).
    Close,
}

impl Need {
    pub fn free(self) -> u32 {
        match self {
            Need::Request => LOAD,
            Need::Close => CLOSE,
        }
    }

    pub fn takes(self) -> u32 {
        match self {
            Need::Request => 1,
            Need::Close => CLOSE,
        }
    }
}

/// A lower bound on the queue's empty slots. Only this module's owner
/// enqueues and DirectStorage only frees slots, so the bound stays true
/// between queries: the queue is asked again only when the bound is short.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Room {
    known: u32,
}

impl Room {
    /// Takes the slots of `need` when they are free, asking `query` (the
    /// queue's empty slots) only when the bound does not cover them.
    /// Answers whether the enqueue fits (it never blocks).
    pub fn take(&mut self, need: Need, query: impl FnOnce() -> u32) -> bool {
        if self.known < need.free() {
            self.known = query();
            if self.known < need.free() {
                return false;
            }
        }
        self.known -= need.takes();
        true
    }
}

/// The open batch: the fence value its loads answered and how many.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Open {
    pub value: u64,
    pub loads: u32,
}

impl Open {
    /// The batch has its [`BATCH_LOADS`] and closes now.
    pub fn full(self) -> bool {
        self.loads >= BATCH_LOADS
    }
}

/// What the worker waits on when the next deferred entry does not fit: the
/// first fence value past `completed` when a signal is in the queue
/// (`signalled`: the newest signal enqueued), so any completed batch wakes
/// it; `None` when every signal completed (the queue then holds at most one
/// unsignalled batch of under [`BATCH_LOADS`] requests and frees its slots
/// as they complete: a short timed wait).
pub fn wait_target(signalled: u64, completed: u64) -> Option<u64> {
    (signalled > completed).then(|| completed + 1)
}

#[cfg(test)]
#[path = "tests_entries.rs"]
mod tests;
