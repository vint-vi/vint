//! What the DirectStorage queues were doing, for a report. They run on D3D12
//! queues of the runtime's own, which neither the GPU trail nor the queue
//! ledger sees, so a loss while they unpack looked like a loss of the pass
//! that ran beside them.
//!
//! In every build [`look`] keeps the fences' last values (a removed device's
//! fence answers nothing) and [`loss_report`] lists the loads not proven yet
//! and the last ones that were. The facts are the ledger's own
//! (`super::ledger`). A diagnostics build also has the lines of the GPU waits
//! report (`gpu_waits`). Nothing here flushes, submits or waits for a queue.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, TryLockError, Weak};
use std::time::Duration;

use enginehook_contract::plan::{Dst, LoadLane};

use super::deferred::Op;
use super::lane::Lane;
use super::ledger::Record;

static LANES: [OnceLock<Weak<Lane>>; LoadLane::COUNT] = [const { OnceLock::new() }; LoadLane::COUNT];

/// Per queue the fence's last value and when it was first read.
static SEEN: [[AtomicU64; 2]; LoadLane::COUNT] = [const { [const { AtomicU64::new(0) }; 2] }; LoadLane::COUNT];

/// Loads not proven yet that a report lists for one queue.
const LISTED: usize = 12;
/// How often a busy queue lock is tried, a millisecond apart: its holders keep
/// it for one enqueue.
const TRIES: u32 = 10;

/// Keeps the queues the report reads: the first ones opened.
pub(super) fn watch(lane: &Arc<Lane>) {
    let _ = LANES[lane.kind.index()].set(Arc::downgrade(lane));
}

pub(super) fn open_lanes() -> impl Iterator<Item = Arc<Lane>> {
    LANES.iter().filter_map(|lane| lane.get().and_then(Weak::upgrade))
}

/// Keeps the fences' values; the reserve thread only, once a round (at most
/// 50 ms). A removed device's fence is no reading.
pub(crate) fn look(now_ms: u64) {
    for lane in open_lanes() {
        // SAFETY: a live fence; reads only.
        let value = unsafe { lane.fence.GetCompletedValue() };
        let [seen, since] = &SEEN[lane.kind.index()];
        if value != u64::MAX && value != seen.load(Ordering::Relaxed) {
            seen.store(value, Ordering::Relaxed);
            since.store(now_ms, Ordering::Relaxed);
        }
    }
}

/// One queue as the report reads it.
struct View<'a> {
    kind: LoadLane,
    now_ms: u64,
    /// The fence's last value and when it was first read.
    seen: (u64, u64),
    /// The newest batch opened, and the newest whose signal is in the queue.
    opened: u64,
    signalled: u64,
    /// The batch that failed once and is read again.
    again: Option<u64>,
    /// Entries handed over since the last `Submit`.
    unsubmitted: u32,
    /// The newest loads that wait on the CPU for a free place in the queue.
    deferred: usize,
    batches: u32,
    open: &'a VecDeque<Record>,
    finished: &'a VecDeque<(Record, u64)>,
}

fn target(record: &Record) -> String {
    let Record { stored_len, raw_len, resource, file, offset, .. } = record;
    let part = match record.dst {
        Dst::Buffer { offset } => format!("buffer {resource:#x} at {offset:#x}"),
        Dst::Texture { first, count, .. } => format!("texture {resource:#x} subresources {first} to {}", first + count.saturating_sub(1)),
    };
    if *file == u32::MAX {
        format!("{raw_len} bytes into {part}, from texture recipe {offset:#x}")
    } else {
        format!("{raw_len} bytes into {part}, from {stored_len} of file {file} at {offset:#x}")
    }
}

impl View<'_> {
    /// Where the load at `at` in the open ones stands.
    fn place(&self, at: usize, record: &Record) -> &'static str {
        if at + self.deferred >= self.open.len() {
            "on the CPU, no free place in the queue"
        } else if self.again == Some(record.value) {
            "failed once, on its second try"
        } else if record.value <= self.seen.0 {
            "finished, its proof not read"
        } else if record.value > self.signalled {
            "in the queue, its batch still open"
        } else {
            "with DirectStorage (reading or unpacking)"
        }
    }

    fn ago(&self, then_ms: u64) -> u64 {
        self.now_ms.saturating_sub(then_ms)
    }

    fn lines(&self, (unpacker, queue): (&str, &str)) -> Vec<String> {
        let name = self.kind.name();
        let stored: u64 = self.open.iter().map(Record::file_bytes).sum();
        let raw: u64 = self.open.iter().map(|r| u64::from(r.raw_len)).sum();
        let moved = match self.seen {
            (0, _) => "never moved".to_owned(),
            (_, since) => format!("reached {} ms ago", self.ago(since)),
        };
        let mut out = vec![format!(
            "DirectStorage {name}: {} loads in {} batches not proven, {} KiB on disk, {} unpacked (by {unpacker}, D3D12 queue {queue}); fence at {} ({moved}) of {} signalled, {} opened; {} loads wait on the CPU, {} entries not submitted",
            self.open.len(),
            self.batches,
            stored >> 10,
            raw >> 10,
            self.seen.0,
            self.signalled,
            self.opened,
            self.deferred,
            self.unsubmitted,
        )];
        for (at, record) in self.open.iter().enumerate().take(LISTED) {
            out.push(format!(
                "DirectStorage {name} load {} of {}: {}, value {}, handed over {} ms ago: {}",
                at + 1,
                self.open.len(),
                self.place(at, record),
                record.value,
                self.ago(record.at_ms),
                target(record),
            ));
        }
        for (record, done_ms) in self.finished {
            out.push(format!(
                "DirectStorage {name} finished {} ms ago: value {}, handed over {} ms ago: {}",
                self.ago(*done_ms),
                record.value,
                self.ago(record.at_ms),
                target(record),
            ));
        }
        out
    }
}

/// The lines of a lost device: a summary per queue, its loads not proven yet,
/// oldest first, and the last ones proven. Allocates.
#[cold]
pub(crate) fn loss_report() -> Vec<String> {
    let mut out = Vec::new();
    for lane in open_lanes() {
        let mut left = TRIES;
        let ordered = loop {
            match lane.ordered.try_lock() {
                Ok(ordered) => break Some(ordered),
                Err(TryLockError::Poisoned(ordered)) => break Some(ordered.into_inner()),
                Err(TryLockError::WouldBlock) if left == 0 => break None,
                Err(TryLockError::WouldBlock) => std::thread::sleep(Duration::from_millis(1)),
            }
            left -= 1;
        };
        let Some(ordered) = ordered else {
            out.push(format!("DirectStorage {}: a thread holds the queue's lock, its loads cannot be read", lane.kind.name()));
            continue;
        };
        let [seen, since] = SEEN[lane.kind.index()].each_ref().map(|cell| cell.load(Ordering::Relaxed));
        let (open, batches) = ordered.ledger.open_loads();
        let view = View {
            kind: lane.kind,
            now_ms: enginehook_contract::progress::now_ms(),
            seen: (seen, since),
            opened: ordered.value,
            signalled: ordered.signalled,
            again: ordered.again,
            unsubmitted: lane.unsubmitted.load(Ordering::Acquire),
            deferred: ordered.backlog.iter().filter(|op| matches!(op, Op::Request { .. })).count(),
            batches,
            open,
            finished: ordered.ledger.finished(),
        };
        out.extend(view.lines(super::support::at_start()));
    }
    out
}

/// A line per open queue.
#[cfg(feature = "diagnostics")]
fn lines(line: fn(&Lane) -> String) -> String {
    let open: Vec<String> = open_lanes().map(|l| format!("directstorage {} {}", l.kind.name(), line(&l))).collect();
    if open.is_empty() { "directstorage: not open".into() } else { open.join("\n") }
}

/// The queues' values and what they have not proven yet.
#[cfg(feature = "diagnostics")]
pub(crate) fn state_line() -> String {
    lines(|lane| {
        // SAFETY: a live fence; reads only.
        let completed = unsafe { lane.fence.GetCompletedValue() };
        let proven = lane.proven.load(Ordering::Acquire);
        let unsubmitted = lane.unsubmitted.load(Ordering::Acquire);
        let Ok(ordered) = lane.ordered.try_lock() else {
            return format!("completed={completed} proven={proven} unsubmitted_entries={unsubmitted} (queue lock busy)");
        };
        let (loads, batches, oldest) = ordered.ledger.unproven();
        format!(
            "opened={} signalled={} completed={completed} proven={proven} unproven_loads={loads} unproven_batches={batches} open_batch={} unsubmitted_entries={unsubmitted} deferred_entries={} oldest_load={oldest:?}",
            ordered.value,
            ordered.signalled,
            ordered.open.is_some(),
            ordered.backlog.len(),
        )
    })
}

/// The queues' error records. Reading one resets it, so they are read only
/// when a report is printed: a later `storage-request-failed` names a failure
/// after this one.
#[cfg(feature = "diagnostics")]
pub(crate) fn error_line() -> String {
    lines(|lane| {
        let Ok(ordered) = lane.ordered.try_lock() else { return "error record: queue lock busy".into() };
        match super::lane::error_record(&ordered.queue) {
            None => "error record: no failure".into(),
            Some(r) => format!("error record: failures={} first_hresult={:#x} offset={:#x}", r.failures, r.hresult as u32, r.request.source[1]),
        }
    })
}

#[cfg(test)]
#[path = "tests_state.rs"]
mod tests;
