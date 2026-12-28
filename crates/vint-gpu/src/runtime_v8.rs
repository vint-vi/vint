//! Independent startup experiments. Keep the recorded switch set stable across a capture.
use std::sync::{OnceLock, atomic::AtomicU64};

pub(crate) fn switches() -> &'static [&'static str] {
    static SWITCHES: OnceLock<Vec<&'static str>> = OnceLock::new();
    SWITCHES.get_or_init(|| {
        [
            ("consolidate", consolidate()),
            ("bursts", bursts()),
            ("detile", detile()),
            ("submission", submission()),
            ("cleanup", cleanup()),
            ("geometry", geometry()),
            ("local", local()),
            ("classified", classified()),
            ("materials", materials()),
            ("spatial", spatial()),
            ("glass", glass()),
            ("checker", checker()),
            ("structures", structures()),
            ("profile", profile()),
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
option!(consolidate, "VINT_V8_CONSOLIDATE");
option!(bursts, "VINT_V8_BURSTS");
option!(detile, "VINT_V8_DETILE");
option!(submission, "VINT_V8_SUBMISSION");
pub fn cleanup() -> bool { requested_cleanup() && !crate::runtime_v9::consolidate() }
option!(requested_cleanup, "VINT_V8_CLEANUP");
option!(geometry, "VINT_V8_GEOMETRY");
option!(local, "VINT_V8_LOCAL");
option!(classified, "VINT_V8_CLASSIFIED");
option!(materials, "VINT_V8_MATERIALS");
option!(spatial, "VINT_V8_SPATIAL");
option!(glass, "VINT_V8_GLASS");
option!(checker, "VINT_V8_CHECKER");
pub fn structures() -> bool { requested_structures() && !crate::runtime_v9::consolidate() }
option!(requested_structures, "VINT_V8_STRUCTURES");
option!(profile, "VINT_V8_PROFILE");

pub static GEOMETRY_HITS: AtomicU64 = AtomicU64::new(0);
pub static LOCAL_HITS: AtomicU64 = AtomicU64::new(0);
pub static CLASSIFIED_HITS: AtomicU64 = AtomicU64::new(0);
pub static MATERIALS_HITS: AtomicU64 = AtomicU64::new(0);
pub static SPATIAL_HITS: AtomicU64 = AtomicU64::new(0);
pub static GLASS_HITS: AtomicU64 = AtomicU64::new(0);
pub static CHECKER_HITS: AtomicU64 = AtomicU64::new(0);
pub static STRUCTURE_HITS: AtomicU64 = AtomicU64::new(0);
pub static STRUCTURE_MISSES: AtomicU64 = AtomicU64::new(0);
pub static CLEANUP_HITS: AtomicU64 = AtomicU64::new(0);
pub static CLEANUP_MISSES: AtomicU64 = AtomicU64::new(0);
pub static BURST_URGENT: AtomicU64 = AtomicU64::new(0);
pub static BURST_DEFERRED: AtomicU64 = AtomicU64::new(0);
pub static DETILE_JOBS: AtomicU64 = AtomicU64::new(0);
pub static DETILE_BYTES: AtomicU64 = AtomicU64::new(0);
pub static DETILE_US: AtomicU64 = AtomicU64::new(0);
pub static AGE_US: AtomicU64 = AtomicU64::new(0);
pub static READY_GROUPS: AtomicU64 = AtomicU64::new(0);
pub static READY_LISTS: AtomicU64 = AtomicU64::new(0);
pub static WAIT_READ_US: AtomicU64 = AtomicU64::new(0);
pub static WAIT_LIMIT_US: AtomicU64 = AtomicU64::new(0);
pub static WAIT_OTHER_US: AtomicU64 = AtomicU64::new(0);
pub static IDLE_READY_US: AtomicU64 = AtomicU64::new(0);
pub static IDLE_EMPTY_US: AtomicU64 = AtomicU64::new(0);
pub static CLOSE_PLANS: AtomicU64 = AtomicU64::new(0);
pub static STEPS_SKIPPED: AtomicU64 = AtomicU64::new(0);
pub static SUBMIT_US: AtomicU64 = AtomicU64::new(0);
pub static AGE_SAMPLES: AtomicU64 = AtomicU64::new(0);
pub static DETILE_STOLEN: AtomicU64 = AtomicU64::new(0);
pub static DETILE_INLINE: AtomicU64 = AtomicU64::new(0);

use std::sync::atomic::Ordering::Relaxed;
pub fn gpu_idle() -> bool {
    crate::runtime_v5::STARVED.load(Relaxed)
}

pub(crate) static WAITERS: AtomicU64 = AtomicU64::new(0);
pub(crate) static READY_NOW: AtomicU64 = AtomicU64::new(0);
pub(crate) struct Ready(u64);
impl Ready {
    pub(crate) fn begin(n: usize) -> Self {
        let n = if (profile() || crate::runtime_v9::profile()) && crate::play_profile::active() {
            n as u64
        } else {
            0
        };
        if n != 0 {
            READY_NOW.fetch_add(n, Relaxed);
            READY_LISTS.fetch_add(n, Relaxed);
            READY_GROUPS.fetch_add(1, Relaxed);
        }
        Self(n)
    }
}
impl Drop for Ready {
    fn drop(&mut self) {
        if self.0 != 0 {
            READY_NOW.fetch_sub(self.0, Relaxed);
        }
    }
}

pub(crate) fn observed_idle(idle_us: u64, busy_us: u64, ready: u64, waiting: u64) {
    if !(profile() || crate::runtime_v9::profile()) || !crate::play_profile::active() {
        return;
    }
    let counter = if ready == 0 {
        &IDLE_EMPTY_US
    } else {
        &IDLE_READY_US
    };
    counter.fetch_add(idle_us, Relaxed);
    if idle_us >= 1000 {
        crate::play_profile::gpu_gap(idle_us, busy_us.min(idle_us), ready, waiting);
    }
}
