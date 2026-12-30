//! The memory figures and the card's clocks of the last seconds before a device
//! loss, second by second, and how far the uploads were.
//!
//! The regular line is a minute apart, and a removed device answers nothing:
//! every fence reads `u64::MAX`. So the reserve thread keeps what it reads
//! anyway in a small ring, and the removal report prints it.
//! It tells a loss
//! that comes with a step (a window that fills, memory moved out of it, a
//! budget cut by another program) from one that comes out of a steady state,
//! and a copy queue that stood still from one that ran.
//!
//! Written by the reserve thread alone: the figures once a second, the upload
//! clocks once a round (at most 50 ms). The card's clocks have a ring and a
//! thread of their own ([`crate::machine::card::card_clocks`]). Plain stores; nothing on a
//! title thread, no lock, no device call but the read of one fence.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering};

/// Seconds kept.
const KEPT: usize = 20;
/// A row's name, and whether it is a total whose change is told.
const ROWS: [(&str, bool); ROW_COUNT] = [
    ("card window", false),
    ("moved out of the window", true),
    ("shared", false),
    ("VRAM", false),
    ("VRAM Windows gives", false),
    ("moved out of the card", true),
    ("commit left", false),
    ("RAM of the game", false),
];
const ROW_COUNT: usize = 8;

/// One reading in bytes, in the order of [`ROWS`].
pub(crate) type Second = [u64; ROW_COUNT];

/// The last [`KEPT`] readings of `ROWS` figures, written by one thread.
pub(crate) struct Ring<const ROWS: usize> {
    cells: [[AtomicU64; ROWS]; KEPT],
    readings: AtomicU64,
}

impl<const ROWS: usize> Ring<ROWS> {
    pub(crate) const fn new() -> Self {
        Self { cells: [const { [const { AtomicU64::new(0) }; ROWS] }; KEPT], readings: AtomicU64::new(0) }
    }

    fn at(&self, at: u64) -> [u64; ROWS] {
        std::array::from_fn(|row| self.cells[at as usize % KEPT][row].load(Ordering::Relaxed))
    }

    pub(crate) fn push(&self, reading: &[u64; ROWS]) {
        let at = self.readings.load(Ordering::Relaxed);
        for (cell, value) in self.cells[at as usize % KEPT].iter().zip(reading) {
            cell.store(*value, Ordering::Relaxed);
        }
        self.readings.store(at + 1, Ordering::Release);
    }

    /// The newest reading.
    pub(crate) fn last(&self) -> Option<[u64; ROWS]> {
        self.readings.load(Ordering::Acquire).checked_sub(1).map(|at| self.at(at))
    }

    /// The readings kept, oldest first.
    pub(crate) fn kept(&self) -> Vec<[u64; ROWS]> {
        let end = self.readings.load(Ordering::Acquire);
        (end.saturating_sub(KEPT as u64)..end).map(|at| self.at(at)).collect()
    }
}

static RING: Ring<ROW_COUNT> = Ring::new();

/// Keeps one reading; the reserve thread only. A total never falls: a second
/// the kernel did not answer keeps the last one, so the next tells no step.
pub(crate) fn keep(second: &Second) {
    let before = RING.last().unwrap_or_default();
    RING.push(&std::array::from_fn(|row| if ROWS[row].1 { before[row].max(second[row]) } else { second[row] }));
}

fn text(seconds: &[Second]) -> String {
    let mut out = format!("the last {} readings, one a second, oldest first, MiB:", seconds.len());
    for (row, (name, total)) in ROWS.iter().enumerate() {
        let _ = write!(out, " {name}");
        let mut before = seconds.first().map_or(0, |s| s[row]);
        for second in seconds {
            let now = second[row];
            let _ = write!(out, " {}", if *total { now.saturating_sub(before) } else { now } >> 20);
            before = now;
        }
        out.push(';');
    }
    out
}

/// A clock's last value and when it last moved, or had nothing to do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Clock {
    value: u64,
    since_ms: u64,
}

impl Clock {
    /// One reading: `goal` is what the clock has still to reach.
    fn read(self, value: u64, goal: u64, now_ms: u64) -> Self {
        if value != self.value || value >= goal { Self { value, since_ms: now_ms } } else { self }
    }
}

/// The copy queue's finished value and when it moved, the value up to which
/// the content is there (disk loads included) and when that moved, the newest
/// value handed to the queue, and when all of it was read (0: never).
static UPLOADS: [AtomicU64; 6] = [const { AtomicU64::new(0) }; 6];

/// Keeps the upload clocks ([`crate::resource::upload::UploadTimeline::progress`]); the
/// reserve thread only. A removed device's fence is no reading.
pub(crate) fn uploads(now_ms: u64, [handed, finished, there]: [u64; 3]) {
    if finished == u64::MAX {
        return;
    }
    let kept = |at: usize| Clock { value: UPLOADS[at].load(Ordering::Relaxed), since_ms: UPLOADS[at + 1].load(Ordering::Relaxed) };
    let copies = kept(0).read(finished, handed, now_ms);
    let content = kept(2).read(there, finished, now_ms);
    let now = [copies.value, copies.since_ms, content.value, content.since_ms, handed, now_ms.max(1)];
    for (cell, value) in UPLOADS.iter().zip(now) {
        cell.store(value, Ordering::Relaxed);
    }
}

fn uploads_text([finished, moved, there, grown, handed, read]: [u64; 6], now_ms: u64) -> String {
    if read == 0 {
        return "uploads: never read".to_owned();
    }
    let mut out = format!("uploads {} ms before: the copy queue finished {finished} of {handed} batches", now_ms.saturating_sub(read));
    if finished < handed {
        let _ = write!(out, " and did not move for {} ms", read.saturating_sub(moved));
    }
    if there < finished {
        let _ = write!(out, "; the content is there up to {there}, unchanged for {} ms (a disk load is not finished, or nobody asked)", read.saturating_sub(grown));
    }
    out
}

/// The three lines of a removal report.
#[cold]
pub(crate) fn report() -> [String; 3] {
    let now = enginehook_contract::progress::now_ms();
    [
        uploads_text(std::array::from_fn(|i| UPLOADS[i].load(Ordering::Relaxed)), now),
        text(&RING.kept()),
        crate::machine::card::card_clocks::seconds(),
    ]
}

#[cfg(test)]
#[path = "tests/last_seconds.rs"]
mod tests;
