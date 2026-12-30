//! Per-reader tallies of the chunk probe's forced-load build (feature
//! `chunk-probe-all`): every access of a protected class-B page is counted
//! against its instruction (the page is closed again after each one, trap
//! flag, `probe::resume_paged`), with the time since its chunk was placed
//! and whether the access ran inside the place call (the streamer's case-12
//! call of the place is on the stack). The driver logs a summary per reader
//! periodically and at the end: "once at load" versus "repeated in play".

#![cfg_attr(not(feature = "chunk-probe-all"), allow(dead_code))]

use std::collections::BTreeMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

/// Faults one chunk may take before its faulting pages stay open (a copy
/// loop over a large chunk would otherwise fault once per instruction for
/// minutes). A reader that hits it is marked `saturated`: its count is then
/// a lower bound.
pub const FAULT_BUDGET: u32 = 1 << 16;

/// Distinct readers tallied at most.
pub const MAX_READERS: usize = 4096;

/// One reader instruction.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Reader {
    /// The store of the chunk it read first.
    pub store: u8,
    /// Accesses counted (each one a fault on a closed page).
    pub count: u64,
    /// Of them, inside the place call.
    pub in_place: u64,
    /// Time since its chunk's place, first and last access (ms).
    pub first_ms: u64,
    pub last_ms: u64,
    /// A chunk's fault budget ran out under it: `count` is a lower bound.
    pub saturated: bool,
}

/// The tallies by instruction address.
#[derive(Debug, Default)]
pub struct Readers {
    by_rip: BTreeMap<usize, Reader>,
}

impl Readers {
    pub const fn new() -> Self {
        Self { by_rip: BTreeMap::new() }
    }

    /// Counts one access; true for the instruction's first (log it). An
    /// instruction beyond [`MAX_READERS`] is not tallied.
    pub fn record(&mut self, rip: usize, store: u8, since_ms: u64, in_place: bool) -> bool {
        if let Some(reader) = self.by_rip.get_mut(&rip) {
            reader.count += 1;
            reader.in_place += u64::from(in_place);
            reader.first_ms = reader.first_ms.min(since_ms);
            reader.last_ms = reader.last_ms.max(since_ms);
            return false;
        }
        if self.by_rip.len() >= MAX_READERS {
            return false;
        }
        let reader =
            Reader { store, count: 1, in_place: u64::from(in_place), first_ms: since_ms, last_ms: since_ms, saturated: false };
        self.by_rip.insert(rip, reader);
        true
    }

    pub fn saturate(&mut self, rip: usize) {
        if let Some(reader) = self.by_rip.get_mut(&rip) {
            reader.saturated = true;
        }
    }

    pub fn snapshot(&self) -> Vec<(usize, Reader)> {
        self.by_rip.iter().map(|(rip, reader)| (*rip, *reader)).collect()
    }
}

/// Milliseconds since the probe's first use (a monotonic clock).
pub fn now_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    u64::try_from(START.get_or_init(Instant::now).elapsed().as_millis()).unwrap_or(u64::MAX)
}

/// The return address of the streamer's call of a store's place (row
/// `place_call`), 0 until the forced load is installed.
static PLACE_RETURN: AtomicUsize = AtomicUsize::new(0);

pub fn set_place_return(address: usize) {
    PLACE_RETURN.store(address, Ordering::Relaxed);
}

/// Whether this thread is inside a store's place: `None` when unknown (the
/// row is not installed), else whether the place call is on the stack.
pub fn in_place() -> Option<bool> {
    match PLACE_RETURN.load(Ordering::Relaxed) {
        0 => None,
        ret => Some(enginehook_seam::stack::capture(0).contains(&ret)),
    }
}
