//! The measuring side of a lock: its counts, who holds it, its waits.

use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::{Relaxed, Release}};
use std::sync::{LockResult, Mutex, PoisonError, TryLockError, TryLockResult};
use std::time::Instant;

use super::{counts, long};

/// The lock taken, and whether by one holder or among readers.
#[derive(Clone, Copy)]
pub(super) enum Taken {
    Alone(usize),
    Shared(usize),
}

const THREAD: u64 = 0xffff_ffff;

/// The thread that took a lock last alone (low half; 0: none yet, or readers
/// took it since) and how many times it was taken alone (high half). Written
/// only by a thread that holds the lock, so with plain loads and stores;
/// readers that hold it together all store the same word.
pub(super) struct Holder(AtomicU64);

impl Holder {
    pub(super) const fn new() -> Self {
        Self(AtomicU64::new(0))
    }

    /// The calling thread holds the lock now.
    #[inline]
    fn took(&self, taken: Taken) {
        let now = self.0.load(Relaxed);
        match taken {
            Taken::Alone(_) => {
                let next = (now & !THREAD).wrapping_add(1 << 32) | u64::from(crate::perf::thread_id());
                self.0.store(next, Relaxed);
            }
            // Who gives a shared lock back is not known.
            Taken::Shared(_) if now & THREAD != 0 => self.0.store(now & !THREAD, Relaxed),
            Taken::Shared(_) => {}
        }
    }
}

pub(super) struct Inner {
    pub(super) name: &'static str,
    /// The place of this kind in a thread's counts, from 1; 0: not taken yet.
    kind: AtomicU32,
    /// Acquisitions no thread's own counts could take.
    acquires: AtomicU64,
    contended: AtomicU64,
    wait_ns: AtomicU64,
    max_wait_ns: AtomicU64,
    max_hold_ns: AtomicU64,
}

impl Inner {
    pub(super) const fn new(name: &'static str) -> Self {
        Self {
            name,
            kind: AtomicU32::new(0),
            acquires: AtomicU64::new(0),
            contended: AtomicU64::new(0),
            wait_ns: AtomicU64::new(0),
            max_wait_ns: AtomicU64::new(0),
            max_hold_ns: AtomicU64::new(0),
        }
    }

    pub(super) fn held(&self, time: std::time::Duration, start: u64) {
        crate::hitch::held(self.name, start, crate::stamp());
        let ns = u64::try_from(time.as_nanos()).unwrap_or(u64::MAX);
        self.max_hold_ns.fetch_max(ns, Relaxed);
    }
}

/// Every stats object taken at least once, in the order of their kinds.
static ALL: Mutex<Vec<&'static Inner>> = Mutex::new(Vec::new());

#[cold]
fn link(stats: &'static Inner) -> u32 {
    let mut all = ALL.lock().unwrap_or_else(PoisonError::into_inner);
    let kind = stats.kind.load(Relaxed);
    if kind != 0 {
        return kind;
    }
    all.push(stats);
    let kind = all.len() as u32;
    stats.kind.store(kind, Release);
    kind
}

/// The calling thread holds the lock again after a wait that gave it back.
#[inline]
pub(super) fn retaken(holder: &Holder) {
    holder.took(Taken::Alone(0));
}

/// A `try` of the lock answered `tried`: taken unless it would have blocked.
#[inline]
pub(super) fn tried<G>(holder: &Holder, taken: Taken, tried: &TryLockResult<G>) {
    if !matches!(tried, Err(TryLockError::WouldBlock)) {
        holder.took(taken);
    }
}

/// One acquisition: counted, and timed when `try_take` found it held.
#[inline]
pub(super) fn acquire<G>(
    stats: &'static Inner,
    taken: Taken,
    holder: &Holder,
    try_take: impl FnOnce() -> TryLockResult<G>,
    take: impl FnOnce() -> LockResult<G>,
) -> LockResult<G> {
    let kind = match stats.kind.load(Relaxed) {
        0 => link(stats),
        kind => kind,
    };
    if !counts::add(kind) {
        stats.acquires.fetch_add(1, Relaxed);
    }
    match try_take() {
        Ok(guard) => {
            holder.took(taken);
            Ok(guard)
        }
        Err(TryLockError::Poisoned(poisoned)) => {
            holder.took(taken);
            Err(poisoned)
        }
        Err(TryLockError::WouldBlock) => wait(stats, taken, holder, take),
    }
}

#[cold]
#[inline(never)]
fn wait<G>(stats: &'static Inner, taken: Taken, holder: &Holder, take: impl FnOnce() -> LockResult<G>) -> LockResult<G> {
    let (start, ticks) = (Instant::now(), crate::stamp());
    let before = holder.0.load(Relaxed);
    // Its own id: the thread that has the lock now has not written its own
    // yet, and this one took it last before that. Then the holder is not known.
    let from = if before as u32 == crate::perf::thread_id() { 0 } else { before as u32 };
    let watch = long::Watch::begin(from);
    let held = take();
    let end = crate::stamp();
    let ns = u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX);
    // Taken alone by others since this thread came: read before its own count.
    let passed = (holder.0.load(Relaxed) >> 32).wrapping_sub(before >> 32) as u32;
    holder.took(taken);
    let (lock, shared) = match taken {
        Taken::Alone(lock) => (lock, false),
        Taken::Shared(lock) => (lock, true),
    };
    crate::hitch::lock_waited(stats.name, lock, from, ticks, end);
    stats.contended.fetch_add(1, Relaxed);
    stats.wait_ns.fetch_add(ns, Relaxed);
    stats.max_wait_ns.fetch_max(ns, Relaxed);
    if ns >= long::LONG_NS {
        watch.keep(long::Waited { lock: stats.name, shared, wait_ns: ns, start: ticks, end, passed });
    }
    held
}

/// One lock kind's running totals since start.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LockRow {
    pub name: &'static str,
    pub acquires: u64,
    pub contended: u64,
    pub wait_ns: u64,
    /// The longest single wait since start.
    pub max_wait_ns: u64,
    /// The longest hold measured since start ([`super::LockStats::hold`]);
    /// 0 for a lock whose holders measure none.
    pub max_hold_ns: u64,
}

/// The running totals of every lock kind taken so far, in no order.
pub fn snapshot() -> Vec<LockRow> {
    let all: Vec<&'static Inner> = ALL.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let mut own = counts::sums(all.len());
    own.resize(all.len(), 0);
    all.iter()
        .zip(own)
        .map(|(stats, own)| LockRow {
            name: stats.name,
            acquires: stats.acquires.load(Relaxed) + own,
            contended: stats.contended.load(Relaxed),
            wait_ns: stats.wait_ns.load(Relaxed),
            max_wait_ns: stats.max_wait_ns.load(Relaxed),
            max_hold_ns: stats.max_hold_ns.load(Relaxed),
        })
        .collect()
}

