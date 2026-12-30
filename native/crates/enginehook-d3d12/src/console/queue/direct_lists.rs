//! The direct pool lists the title has open or in flight, as the retirement
//! reads them.
//!
//! A release books the direct queue's next value. That covers one list
//! recorded before the release and submitted after it only when it is the
//! very next submission. The title records several direct pool lists at once
//! and submits them in separate executes (three a frame, live), so a list
//! that used the released resource may be the second or third submission
//! after the release: the booked value completes first and the resource is
//! destroyed under a list that still draws from it (live: a device hang with
//! the page fault inside a texture destroyed two values after its release).
//!
//! No future value can be booked at the release. Instead the clock the
//! retirement compares against is held back: each list states the direct
//! value issued when it was opened (`ResetX`) and the value it was submitted
//! at. While a list is open, and until the queue completed its submission,
//! the retirement's direct clock stays at or below the value issued at its
//! open ([`DirectLists::held`]). Every release made while the list was open
//! booked a value above that, so it is not freed before the list ran.
//! Each submission holds for itself: a list the title records again every
//! frame is always in flight when the retirement looks, and must not carry the
//! open value of its first submission along.
//! Nothing is timed out, signalled or cleared to pass: the hold ends with
//! the list's own completion. Readiness (readbacks, waits) reads the queue's
//! real completed value, never this one.
//!
//! Fixed storage, no lock, no allocation: one entry per pool list box. A
//! list is reset, recorded and submitted by one thread at a time; the
//! retirement's poll reads the entries concurrently. A list's entry is found
//! from its box address in a few loads ([`KeySlots`]), not by reading the
//! table: every list reset, submission and drop looks its entry up (measured
//! in `tests_bench_submit.rs`).

use std::sync::atomic::{AtomicU64, Ordering};

use super::key_slots::KeySlots;

/// The most direct pool lists tracked at once; more is the named
/// `direct-open-lists-full`. The title creates at most 536 direct lists of
/// this shape: a pool of 512 at device create
/// and 4 per recording context (the main one and five subrender ones). The
/// table is about twice that, so the probe reach of [`KeySlots`] stays short.
pub const DIRECT_LISTS: usize = 1024;


/// The refusal of an open with every entry taken.
pub const DIRECT_LISTS_FULL: &str = "direct-open-lists-full";

const NONE: u64 = u64::MAX;

/// The submissions of one list held apart: the title is at most three frames
/// ahead of the card and records a list again once a frame. One more joins the
/// newest and holds with it, from the older open value.
const FLIGHTS: usize = 4;

/// One submission not yet seen completed.
struct Flight {
    /// The value it was submitted at; 0: none.
    value: AtomicU64,
    /// The value issued when its recording was opened. Written before `value`.
    open: AtomicU64,
}

impl Flight {
    const fn new() -> Self {
        Self { value: AtomicU64::new(0), open: AtomicU64::new(NONE) }
    }
}

/// The direct pool lists of one console device.
pub struct DirectLists {
    /// Newest value allocated to a direct submission.
    issued: AtomicU64,
    /// The list box address of each entry.
    keys: KeySlots<DIRECT_LISTS>,
    /// The value issued when the entry's list was opened; `NONE` while it is
    /// not open.
    open: [AtomicU64; DIRECT_LISTS],
    /// The entry's submissions not yet seen completed.
    flights: [[Flight; FLIGHTS]; DIRECT_LISTS],
}

impl Default for DirectLists {
    fn default() -> Self {
        Self::new()
    }
}

impl DirectLists {
    /// No list tracked.
    pub const fn new() -> Self {
        Self {
            issued: AtomicU64::new(0),
            keys: KeySlots::new(),
            open: [const { AtomicU64::new(NONE) }; DIRECT_LISTS],
            flights: [const { [const { Flight::new() }; FLIGHTS] }; DIRECT_LISTS],
        }
    }

    /// A direct submission was allocated `value` (before its work runs).
    #[inline]
    pub fn issue(&self, value: u64) {
        self.issued.fetch_max(value, Ordering::SeqCst);
    }

    /// The title opened list `key` for a new recording. Opened again with no
    /// submission in between (the reset discarded the earlier recording), it
    /// holds from this open.
    pub fn opened(&self, key: usize) -> Result<(), &'static str> {
        // Read before the entry is visible: never above the value a release
        // that follows the list's first record reads.
        let issued = self.issued.load(Ordering::SeqCst);
        let at = match self.position(key) {
            Some(at) => at,
            None => self.keys.take(key).ok_or(DIRECT_LISTS_FULL)?,
        };
        self.open[at].store(issued, Ordering::SeqCst);
        Ok(())
    }

    /// List `key` was submitted at direct value `value` (already issued). A
    /// key that is not tracked (a frame list, a list never reset) is left
    /// alone.
    pub fn submitted(&self, key: usize, value: u64) {
        let Some(at) = self.position(key) else {
            return;
        };
        let open = self.open[at].load(Ordering::SeqCst);
        // The in-flight state is written before the open one is cleared: a
        // reader that finds the list no longer open finds it in flight.
        let (mut free, mut newest, mut newest_value) = (None, &self.flights[at][0], 0);
        for flight in &self.flights[at] {
            match flight.value.load(Ordering::SeqCst) {
                0 => free = free.or(Some(flight)),
                running if running > newest_value => (newest, newest_value) = (flight, running),
                _ => {}
            }
        }
        match free {
            Some(flight) if open != NONE => {
                flight.open.store(open, Ordering::SeqCst);
                flight.value.store(value, Ordering::SeqCst);
            }
            // Every place taken, or the same recording submitted again: with
            // the newest one, from the older open value.
            _ => {
                let earlier = if newest_value != 0 { newest.open.load(Ordering::SeqCst) } else { NONE };
                newest.open.store(earlier.min(open), Ordering::SeqCst);
                newest.value.fetch_max(value, Ordering::SeqCst);
            }
        }
        self.open[at].store(NONE, Ordering::SeqCst);
    }

    /// List `key` is dropped: what it has open is never submitted. Its
    /// entry is given back once nothing of it is in flight.
    pub fn gone(&self, key: usize) {
        let Some(at) = self.position(key) else {
            return;
        };
        self.open[at].store(NONE, Ordering::SeqCst);
        if self.flights[at].iter().all(|flight| flight.value.load(Ordering::SeqCst) == 0) {
            self.keys.free(at);
        }
    }

    /// The value the retirement's direct clock may not pass, given the
    /// queue's real `completed` value: the oldest open value of every list
    /// still open or submitted above `completed`; `completed` when none is.
    /// A submission `completed` reached stops holding here.
    pub fn held(&self, completed: u64) -> u64 {
        let mut held = completed;
        for at in 0..DIRECT_LISTS {
            if !self.keys.used(at) {
                continue;
            }
            // The open value first: `submitted` clears it only after the
            // in-flight state is written.
            held = held.min(self.open[at].load(Ordering::SeqCst));
            for flight in &self.flights[at] {
                let value = flight.value.load(Ordering::SeqCst);
                if value == 0
                    || value <= completed
                        && flight.value.compare_exchange(value, 0, Ordering::SeqCst, Ordering::SeqCst).is_ok()
                {
                    continue;
                }
                held = held.min(flight.open.load(Ordering::SeqCst));
            }
        }
        held
    }

    fn position(&self, key: usize) -> Option<usize> {
        self.keys.find(key)
    }
}

#[cfg(test)]
#[path = "tests_direct_lists.rs"]
mod tests;
