//! The compute pool lists the title has open: reset (`ResetX`) and not yet
//! submitted.
//!
//! A release has to outlive every list recorded before it. A list already
//! submitted is covered by its queue's newest value; one still open will
//! reach *some* compute queue later (a compute list executes only on a
//! compute queue, the queue is chosen at the execute). So the retirement
//! needs one fact the queues do not have: which compute lists are open, and
//! in which order they were opened. The list states it at the two decisions
//! that know it (`ConsoleList::reset_pool`, its drop) and the compute
//! submission ends it.
//!
//! Each open gets a ticket (1, 2, 3, ...). `oldest` answers the lowest ticket
//! still open: every list opened at or before ticket `t` is submitted (or
//! gone) once `oldest() > t`.
//!
//! Fixed storage, no lock, no allocation: one entry per open list, keyed by
//! the list box address and found from it in a few loads ([`KeySlots`]). A
//! list records, resets and is submitted on one thread at a time (the engine
//! hands it from the recording context to the submit thread), so one key is
//! never opened and ended concurrently.
//!
//! The next value alone does not cover a release either: with two compute
//! lists open that both read a resource, the release books a queue's next
//! value, the first list takes it and the second runs one value later, after
//! the resource was freed. So each compute queue's retirement clock is held
//! back exactly as the direct queue's is ([`DirectLists`], one per compute
//! queue): an open compute list holds every compute queue at the value issued
//! at its open (the queue is chosen only at the execute); its submission
//! keeps the hold on the queue that got it until that value completed and
//! ends it on the others.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

use enginehook_core::resources::QUEUE_CLOCKS;

use super::direct_lists::DirectLists;
use super::key_slots::KeySlots;

/// The most compute pool lists open at once. The title creates 64 compute
/// pool lists; more open than this is the named
/// `compute-open-lists-full`.
pub const OPEN_LISTS: usize = 128;

/// The refusal of an open with every entry taken.
pub const OPEN_LISTS_FULL: &str = "compute-open-lists-full";

/// The open compute pool lists of one console device.
pub struct OpenLists {
    /// How many lists are open. Raised before the entry is taken and lowered
    /// after it is given back: zero proves no list is open.
    count: AtomicU32,
    /// Tickets handed out so far.
    opened: AtomicU64,
    /// The list box address of each entry.
    keys: KeySlots<OPEN_LISTS>,
    /// The entry's ticket; 0 while the entry is being opened or ended, which
    /// reads as older than every ticket.
    tickets: [AtomicU64; OPEN_LISTS],
    /// The same device's direct pool lists (their own rule: [`DirectLists`]).
    direct: DirectLists,
    /// Per compute queue (slot order), the hold of the compute pool lists
    /// open or running on it.
    compute: [DirectLists; QUEUE_CLOCKS - 1],
}

impl Default for OpenLists {
    fn default() -> Self {
        Self::new()
    }
}

impl OpenLists {
    /// No list open.
    pub const fn new() -> Self {
        Self {
            count: AtomicU32::new(0),
            opened: AtomicU64::new(0),
            keys: KeySlots::new(),
            tickets: [const { AtomicU64::new(0) }; OPEN_LISTS],
            direct: DirectLists::new(),
            compute: [const { DirectLists::new() }; QUEUE_CLOCKS - 1],
        }
    }

    /// The device's direct pool lists.
    pub fn direct(&self) -> &DirectLists {
        &self.direct
    }

    /// Compute queue `slot`'s hold (`None` past the last slot).
    pub fn compute(&self, slot: usize) -> Option<&DirectLists> {
        self.compute.get(slot)
    }

    /// A submission on compute queue `slot` was allocated `value` (before
    /// its work runs).
    #[inline]
    pub fn issue(&self, slot: usize, value: u64) {
        if let Some(lists) = self.compute.get(slot) {
            lists.issue(value);
        }
    }

    /// List `key` was submitted on compute queue `slot` at `value` (already
    /// issued): that queue is held for it until `value` completed, the other
    /// queues no longer, and the list is no longer open.
    pub fn submitted(&self, key: usize, slot: usize, value: u64) {
        for (index, lists) in self.compute.iter().enumerate() {
            if index == slot {
                lists.submitted(key, value);
            } else {
                lists.gone(key);
            }
        }
        self.ended(key);
    }

    /// List `key` is dropped: what it has open is never submitted.
    pub fn gone(&self, key: usize) {
        for lists in &self.compute {
            lists.gone(key);
        }
        if self.any() {
            self.ended(key);
        }
    }

    /// The title opened list `key` for a new recording. A list opened again
    /// with no submission in between (its earlier recording was discarded by
    /// the reset) takes a new ticket in its entry.
    pub fn opened(&self, key: usize) -> Result<(), &'static str> {
        // Every compute queue is held from here: the queue is chosen at the
        // execute.
        for lists in &self.compute {
            lists.opened(key).map_err(|_| OPEN_LISTS_FULL)?;
        }
        let at = match self.position(key) {
            Some(at) => {
                self.tickets[at].store(0, Ordering::SeqCst);
                at
            }
            None => {
                self.count.fetch_add(1, Ordering::SeqCst);
                let Some(at) = self.keys.take(key) else {
                    self.count.fetch_sub(1, Ordering::SeqCst);
                    return Err(OPEN_LISTS_FULL);
                };
                at
            }
        };
        // The entry is visible (ticket 0: older than everything) before the
        // ticket count moves, so whoever reads the count at or past this
        // ticket finds the list open until it is ended.
        let ticket = self.opened.fetch_add(1, Ordering::SeqCst) + 1;
        self.tickets[at].store(ticket, Ordering::SeqCst);
        Ok(())
    }

    /// List `key` was submitted, or dropped unsubmitted: it is no longer
    /// open. A key that is not open (a direct list, a list never reset) is
    /// left alone. Call it only after the submission's value is issued on
    /// its queue.
    pub fn ended(&self, key: usize) {
        let Some(at) = self.position(key) else {
            return;
        };
        self.tickets[at].store(0, Ordering::SeqCst);
        self.keys.free(at);
        self.count.fetch_sub(1, Ordering::SeqCst);
    }

    /// Whether any compute pool list is open.
    #[inline]
    pub fn any(&self) -> bool {
        self.count.load(Ordering::SeqCst) != 0
    }

    /// Tickets handed out so far: every list open now was opened at or below
    /// it.
    pub fn tickets(&self) -> u64 {
        self.opened.load(Ordering::SeqCst)
    }

    /// The lowest ticket still open; `u64::MAX` when none is. An entry being
    /// opened or ended answers 0.
    pub fn oldest(&self) -> u64 {
        if !self.any() {
            return u64::MAX;
        }
        let mut oldest = u64::MAX;
        for (at, ticket) in self.tickets.iter().enumerate() {
            if self.keys.used(at) {
                oldest = oldest.min(ticket.load(Ordering::SeqCst));
            }
        }
        oldest
    }

    fn position(&self, key: usize) -> Option<usize> {
        self.keys.find(key)
    }
}

/// The open lists of the process's one console device: the list boxes hold
/// no device state, so their reset and drop state the fact here.
pub(super) static DEVICE_LISTS: OpenLists = OpenLists::new();

/// `ConsoleList::reset_pool` on a compute pool list at box address `key`.
pub(crate) fn compute_list_opened(key: usize) -> Result<(), &'static str> {
    DEVICE_LISTS.opened(key)
}

/// A console list of either kind at box address `key` is dropped.
pub(crate) fn list_gone(key: usize) {
    DEVICE_LISTS.gone(key);
    DEVICE_LISTS.direct.gone(key);
}

/// `ConsoleList::reset_pool` on a direct pool list at box address `key`.
pub(crate) fn direct_list_opened(key: usize) -> Result<(), &'static str> {
    DEVICE_LISTS.direct.opened(key)
}

/// The direct pool list at box address `key` was submitted at `value`.
pub(super) fn direct_list_submitted(key: usize, value: u64) {
    DEVICE_LISTS.direct.submitted(key, value);
}
