//! The resident mirror's last complete page interval, local to the allocation.
//! A hit skips only the CPU refresh scan. No GPU dependency, card upload,
//! copy-back or allocation hold is removed.
use crate::watch::PAGE;
use std::ops::Range;
use std::sync::{
    Mutex, OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};

pub(crate) fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    cfg!(test) && *ON.get_or_init(|| std::env::var_os("VINT_NATIVE_OWNER").is_some_and(|s| s == "1"))
}

static ELIGIBLE: AtomicU64 = AtomicU64::new(0);
static HITS: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);
static FALLBACKS: AtomicU64 = AtomicU64::new(0);

static UPLOAD_HITS: AtomicU64 = AtomicU64::new(0);
static UPLOAD_FALLBACKS: AtomicU64 = AtomicU64::new(0);

pub(crate) fn upload(proven: bool) {
    let counter = if proven {
        &UPLOAD_HITS
    } else {
        &UPLOAD_FALLBACKS
    };
    counter.fetch_add(1, Relaxed);
}

pub(crate) fn report() {
    if enabled() {
        tracing::info!(
            eligible = ELIGIBLE.load(Relaxed),
            reused = HITS.load(Relaxed),
            covered_bytes = BYTES.load(Relaxed),
            fallback = FALLBACKS.load(Relaxed),
            "native owner mirror refreshes"
        );
        tracing::info!(
            direct = UPLOAD_HITS.load(Relaxed),
            fallback = UPLOAD_FALLBACKS.load(Relaxed),
            "native owner upload bounds"
        );
    }
}

#[cfg(test)]
pub(crate) fn upload_hits() -> u64 {
    UPLOAD_HITS.load(Relaxed)
}

#[cfg(test)]
pub(crate) fn hits() -> u64 {
    HITS.load(Relaxed)
}

#[test]
fn native_owner_transitions() {
    let mut version = Proof::default();
    let all = 17..(5 * PAGE + 12);
    assert!(!version.covers(&all));
    version.record(all.clone(), all.clone(), 1);
    assert!(version.covers(&all));
    assert!(!version.covers(&(16..PAGE)));
    assert!(!version.covers(&(18..(all.end + 1))));
    version.record(all, PAGE + 1..(4 * PAGE + 20), 2);
    assert!(version.covers(&(2 * PAGE..4 * PAGE)));
    assert!(!version.covers(&(PAGE + 1..2 * PAGE)));
    assert!(!version.covers(&(4 * PAGE..4 * PAGE + 1)));
    let owner = Owner {
        proof: Mutex::new(version),
    };
    owner.invalidate();
    assert!(!owner.proof.lock().unwrap().covers(&(2 * PAGE..4 * PAGE)));
}

#[derive(Default)]
struct Proof {
    complete: Range<usize>,
    observed: u64,
}

impl Proof {
    fn record(&mut self, buffer: Range<usize>, range: Range<usize>, observed: u64) {
        // Exactly the same complete pages History::refresh can advance.
        // A partially copied edge cannot prove anything about the other bytes.
        let start = if range.start == buffer.start {
            range.start
        } else {
            range.start.next_multiple_of(PAGE)
        };
        let end = if range.end == buffer.end {
            range.end
        } else {
            range.end / PAGE * PAGE
        };
        self.complete = start..end;
        self.observed = observed;
    }

    fn covers(&self, range: &Range<usize>) -> bool {
        self.observed != 0
            && !range.is_empty()
            && self.complete.start <= range.start
            && range.end <= self.complete.end
    }
}

pub(crate) struct Owner {
    proof: Mutex<Proof>,
}

impl Owner {
    /// Only registered mirrors in committed heaps. Loose windows and GPU-owned
    /// objects never establish a mirror proof.
    pub(crate) fn for_mirror(start: usize, len: usize) -> Option<Box<Self>> {
        if !enabled()
            || len < 2 * PAGE
            || !crate::regions::in_committed_heap(start, len)
            || crate::regions::touches_owned(start, len)
        {
            return None;
        }
        ELIGIBLE.fetch_add(1, Relaxed);
        Some(Box::new(Self {
            proof: Mutex::default(),
        }))
    }

    /// Called during the submission's normal, ordered refresh. The caller
    /// retains the Shadow and all existing waits through its last consumer.
    pub(crate) fn reuse_range(&self, range: Range<usize>, pending: bool) -> bool {
        let hit = !pending
            && !crate::regions::touches_owned(range.start, range.len())
            && self.proof.try_lock().is_ok_and(|proof| {
                proof.covers(&range) && crate::watch::unchanged_ahead(range.clone(), proof.observed)
            });
        if hit {
            HITS.fetch_add(1, Relaxed);
            BYTES.fetch_add(range.len() as u64, Relaxed);
        } else {
            FALLBACKS.fetch_add(1, Relaxed);
        }
        hit
    }

    pub(crate) fn record(&self, buffer: Range<usize>, range: Range<usize>, observed: u64) {
        if let Ok(mut proof) = self.proof.lock() {
            proof.record(buffer, range, observed);
        }
    }

    pub(crate) fn invalidate(&self) {
        if let Ok(mut proof) = self.proof.lock() {
            proof.observed = 0;
        }
    }
}
