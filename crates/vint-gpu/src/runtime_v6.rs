//! Independent startup experiments. Keep the recorded switch set stable across a capture.
use std::sync::{OnceLock, atomic::AtomicU64};

pub(crate) fn switches() -> &'static [&'static str] {
    static SWITCHES: OnceLock<Vec<&'static str>> = OnceLock::new();
    SWITCHES.get_or_init(|| {
        [
            ("reclaim", reclaim()),
            ("publication", publication()),
            ("indexed", indexed()),
            ("geometry", geometry()),
            ("probes", probes()),
            ("gathers", gathers()),
            ("opaque", opaque()),
            ("glass", glass()),
            ("resolve", resolve()),
            ("predictive", predictive()),
            ("classification", classification()),
            ("producers", producers()),
        ]
        .into_iter()
        .filter_map(|(name, on)| on.then_some(name))
        .collect()
    })
}

macro_rules! option {
    ($name:ident, $variable:literal) => {
        pub fn $name() -> bool {
            static ON: OnceLock<bool> = OnceLock::new();
            *ON.get_or_init(|| std::env::var($variable).as_deref() == Ok("1"))
        }
    };
}
option!(reclaim, "VINT_V6_RECLAIM");
option!(publication, "VINT_V6_PUBLICATION");
option!(indexed, "VINT_V6_INDEXED");
option!(geometry, "VINT_V6_GEOMETRY");
option!(probes, "VINT_V6_PROBES");
option!(gathers, "VINT_V6_GATHERS");
option!(opaque, "VINT_V6_OPAQUE");
option!(glass, "VINT_V6_GLASS");
option!(resolve, "VINT_V6_RESOLVE");
option!(predictive, "VINT_V6_PREDICTIVE");
option!(classification, "VINT_V6_CLASSIFICATION");
option!(producers, "VINT_V6_PRODUCERS");

pub static GEOMETRY_HITS: AtomicU64 = AtomicU64::new(0);
pub static INDEXED_HITS: AtomicU64 = AtomicU64::new(0);
pub static PROBE_HITS: AtomicU64 = AtomicU64::new(0);
pub static GATHER_HITS: AtomicU64 = AtomicU64::new(0);
pub static OPAQUE_HITS: AtomicU64 = AtomicU64::new(0);
pub static GLASS_HITS: AtomicU64 = AtomicU64::new(0);
pub static RESOLVE_HITS: AtomicU64 = AtomicU64::new(0);
pub static PREDICTED: AtomicU64 = AtomicU64::new(0);
pub static PREDICTED_HITS: AtomicU64 = AtomicU64::new(0);
pub static PREDICTED_MISSES: AtomicU64 = AtomicU64::new(0);
pub static RETIRED_BATCHES: AtomicU64 = AtomicU64::new(0);
pub static INLINE_BATCHES: AtomicU64 = AtomicU64::new(0);
pub static SWEEP_PAGES: AtomicU64 = AtomicU64::new(0);
pub static REMAKES_SAVED: AtomicU64 = AtomicU64::new(0);
pub static WAITING_BATCHES: AtomicU64 = AtomicU64::new(0);
pub static PREPARED: AtomicU64 = AtomicU64::new(0);
pub static LISTS: AtomicU64 = AtomicU64::new(0);
pub static RECORD_US: AtomicU64 = AtomicU64::new(0);
pub static CLOSED_US: AtomicU64 = AtomicU64::new(0);
pub static RECORD_SPREAD_US: AtomicU64 = AtomicU64::new(0);
pub static READY_IDLE: AtomicU64 = AtomicU64::new(0);
pub static IDLE_PREP_US: AtomicU64 = AtomicU64::new(0);
pub static DESCRIPTOR_US: AtomicU64 = AtomicU64::new(0);
pub static GEOMETRY_US: AtomicU64 = AtomicU64::new(0);

use std::sync::atomic::Ordering::Relaxed;
use std::time::Instant;

#[derive(Default)]
pub(crate) struct Recording {
    start: AtomicU64,
    close: AtomicU64,
}

pub(crate) fn now() -> u64 {
    static CLOCK: OnceLock<Instant> = OnceLock::new();
    CLOCK.get_or_init(Instant::now).elapsed().as_micros() as u64 + 1
}

impl Recording {
    pub(crate) fn new(open: bool) -> Self {
        let r = Self::default();
        if open {
            r.begin();
        }
        r
    }
    pub(crate) fn bounds(&self) -> (u64,u64) {
        (self.start.load(Relaxed),self.close.load(Relaxed))
    }
    pub(crate) fn begin(&self) {
        if producers() || crate::runtime_v9::profile() {
            self.close.store(0, Relaxed);
            self.start.store(
                if crate::play_profile::active() {
                    now()
                } else {
                    0
                },
                Relaxed,
            );
        }
    }
    pub(crate) fn end(&self) {
        if (producers() || crate::runtime_v9::profile()) && self.start.load(Relaxed) != 0 {
            self.close.store(now(), Relaxed);
        }
    }
}

fn timings(start: u64, close: u64, sent: u64) -> Option<(u64, u64)> {
    (start != 0 && close >= start && sent >= close).then(|| (close - start, sent - close))
}

pub(crate) fn submit<'a>(lists: impl Iterator<Item = &'a Recording>, began: Instant, idle: bool) {
    let sent = now();
    let (mut shortest, mut longest, mut count, mut record, mut closed) = (u64::MAX, 0, 0, 0, 0);
    for list in lists {
        if let Some((r, c)) = timings(list.start.load(Relaxed), list.close.swap(0, Relaxed), sent) {
            shortest = shortest.min(r);
            longest = longest.max(r);
            count += 1;
            record += r;
            closed += c;
        }
    }
    LISTS.fetch_add(count, Relaxed);
    RECORD_US.fetch_add(record, Relaxed);
    CLOSED_US.fetch_add(closed, Relaxed);
    RECORD_SPREAD_US.fetch_add(longest.saturating_sub(shortest), Relaxed);
    if idle {
        READY_IDLE.fetch_add(count, Relaxed);
        IDLE_PREP_US.fetch_add(began.elapsed().as_micros() as u64, Relaxed);
    }
}

#[test]
fn runtime_v6_recording_boundaries() {
    assert_eq!(timings(10, 25, 29), Some((15, 4)));
    assert_eq!(timings(0, 25, 29), None);
    assert_eq!(timings(10, 0, 29), None);
}
