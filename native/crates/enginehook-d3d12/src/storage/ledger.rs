//! The loads in flight on the DirectStorage queue, in fence order, grouped in
//! batches: every load of a batch shares its fence value and its one status
//! entry (`EnqueueStatus` reports the first failure of every request enqueued
//! since the previous status write). Each load keeps its identity for a
//! failure report. The proof walk is pure: the tests drive it with a fake
//! status.

use std::collections::VecDeque;

use enginehook_contract::plan::{Dst, StoredCodec};
use enginehook_telemetry::reload::{self, Event, Op};
use enginehook_telemetry::since;

use super::ffi::E_PENDING;

/// One enqueued load: its batch's fence value and status entry, and what it
/// named.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record {
    pub value: u64,
    pub slot: u32,
    pub file: u32,
    pub offset: u64,
    pub stored_len: u32,
    pub raw_len: u32,
    pub codec: StoredCodec,
    pub dst: Dst,
    /// The destination resource's interface address, alive until the load is
    /// proven (a second try and the reports name it by this).
    pub resource: usize,
    /// When it was enqueued (telemetry stamp; 0 without).
    pub enqueued: u64,
    /// The same on the log's clock, in every build (report only).
    pub at_ms: u64,
}

impl Record {
    /// VINT, 2026-12-31. A Direct texture job contains a memory recipe ID.
    /// Its adapter records the archive reads, possibly shared across jobs.
    pub(super) fn file_bytes(&self) -> u64 {
        match self.codec {
            StoredCodec::Texture | StoredCodec::TextureBc => 0,
            _ => u64::from(self.stored_len),
        }
    }
}

/// The loads proven last that a loss report lists.
pub const FINISHED: usize = 8;

/// A batch DirectStorage completed with a failure: its first and last load
/// (the same record for a batch of one) and how many loads it held.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Failed {
    pub first: Record,
    pub last: Record,
    pub loads: u32,
    pub hresult: i32,
}

/// Status entries `0..slots`, entry `(value - 1) % slots` for the batch
/// signalled at `value` (batch values are consecutive, so fewer than `slots`
/// unproven batches never share an entry).
pub struct Ledger {
    records: VecDeque<Record>,
    slots: u32,
    /// Batches opened and not yet proven (each holds one status entry).
    batches: u32,
    /// The last [`FINISHED`] loads proven, oldest first, and when their proof
    /// was read (report only).
    finished: VecDeque<(Record, u64)>,
}

impl Ledger {
    pub fn new(slots: u32) -> Self {
        Self { records: VecDeque::with_capacity(slots as usize), slots, batches: 0, finished: VecDeque::with_capacity(FINISHED) }
    }

    /// Every status entry belongs to an unproven batch.
    pub fn full(&self) -> bool {
        self.batches >= self.slots
    }

    /// The status entry of the batch at `value`.
    pub fn slot(&self, value: u64) -> u32 {
        ((value - 1) % u64::from(self.slots)) as u32
    }

    /// The oldest unproven batch's value.
    pub fn oldest(&self) -> Option<u64> {
        self.records.front().map(|r| r.value)
    }

    /// The loads not yet proven, oldest first, and their batches.
    pub fn open_loads(&self) -> (&VecDeque<Record>, u32) {
        (&self.records, self.batches)
    }

    /// The loads of the batch `value`, in the order they were enqueued.
    pub fn batch(&self, value: u64) -> impl Iterator<Item = &Record> {
        self.records.iter().skip_while(move |r| r.value < value).take_while(move |r| r.value == value)
    }

    /// The loads proven last, oldest first, each with when that was read.
    pub fn finished(&self) -> &VecDeque<(Record, u64)> {
        &self.finished
    }

    /// The loads and batches not yet proven, and the oldest load.
    #[cfg(feature = "diagnostics")]
    pub fn unproven(&self) -> (usize, u32, Option<&Record>) {
        (self.records.len(), self.batches, self.records.front())
    }

    /// Whether no slot is free because `waited`, whose signal has passed, is
    /// still unproven. A ledger that is full of later batches (another caller
    /// took the freed slot first) only means: wait again.
    pub fn stuck_at(&self, waited: u64) -> bool {
        self.full() && self.oldest() == Some(waited)
    }

    /// A new batch takes its status entry (the ledger is not full).
    pub fn open(&mut self) {
        debug_assert!(!self.full());
        self.batches += 1;
    }

    /// A load of the newest opened batch.
    pub fn push(&mut self, record: Record) {
        debug_assert!(self.batches > 0);
        debug_assert!(self.records.back().is_none_or(|r| r.value <= record.value));
        self.records.push_back(record);
    }

    /// Retires, in order, the batches at or below `done` (the fence value
    /// DirectStorage reached) whose status `hresult(slot)` is a success.
    /// Answers the newest retired value, and [`Failed`] for the first batch
    /// whose status is a failure (it stays in the ledger; nothing past it
    /// retires). A pending status ends the walk (read again later).
    pub fn retire(&mut self, done: u64, hresult: impl Fn(u32) -> i32) -> (Option<u64>, Option<Failed>) {
        let mut proven = None;
        let mut now_ms = 0;
        while let Some(&front) = self.records.front() {
            if front.value > done {
                break;
            }
            match hresult(front.slot) {
                E_PENDING => break,
                hr if hr < 0 => {
                    let (loads, last) = self.batch(front.value).fold((0u32, front), |(n, _), r| (n + 1, *r));
                    return (proven, Some(Failed { first: front, last, loads, hresult: hr }));
                }
                _ => {}
            }
            if now_ms == 0 {
                now_ms = enginehook_contract::progress::now_ms();
            }
            while self.records.front().is_some_and(|r| r.value == front.value) {
                if let Some(_record) = self.records.pop_front() {
                    if self.finished.len() == FINISHED {
                        self.finished.pop_front();
                    }
                    self.finished.push_back((_record, now_ms));
                    since!(super::STORAGE_LATENCY, _record.enqueued);
                    reload::record(Event {
                        what: reload::content(u64::from(_record.file), _record.offset),
                        a: _record.file_bytes(),
                        b: u64::from(_record.raw_len),
                        d: _record.enqueued,
                        ..Event::new(Op::Loaded)
                    });
                }
            }
            self.batches -= 1;
            proven = Some(front.value);
        }
        (proven, None)
    }
}

#[cfg(test)]
#[path = "tests_ledger.rs"]
mod tests;
