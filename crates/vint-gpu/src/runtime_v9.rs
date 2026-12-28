//! Independent startup experiments. Keep the recorded switch set stable across a capture.
use std::sync::{OnceLock, atomic::AtomicU64};

pub(crate) fn switches() -> &'static [&'static str] {
    static SWITCHES: OnceLock<Vec<&'static str>> = OnceLock::new();
    SWITCHES.get_or_init(|| {
        [
            ("consolidate", consolidate()),
            ("submission", submission()),
            ("bursts", bursts()),
            ("landing", landing()),
            ("geometry", geometry()),
            ("local", local()),
            ("classified", classified()),
            ("materials", materials()),
            ("spatial", spatial()),
            ("glass", glass()),
            ("checker", checker()),
            ("shadows", shadows()),
            ("barriers", barriers()),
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
option!(consolidate, "VINT_V9_CONSOLIDATE");
option!(submission, "VINT_V9_SUBMISSION");
option!(bursts, "VINT_V9_BURSTS");
option!(landing, "VINT_V9_LANDING");
option!(geometry, "VINT_V9_GEOMETRY");
option!(local, "VINT_V9_LOCAL");
option!(classified, "VINT_V9_CLASSIFIED");
option!(materials, "VINT_V9_MATERIALS");
option!(spatial, "VINT_V9_SPATIAL");
option!(glass, "VINT_V9_GLASS");
option!(checker, "VINT_V9_CHECKER");
option!(shadows, "VINT_V9_SHADOWS");
option!(barriers, "VINT_V9_BARRIERS");
option!(profile, "VINT_V9_PROFILE");
pub static URGENT: AtomicU64 = AtomicU64::new(0);
pub static THROTTLED: AtomicU64 = AtomicU64::new(0);
pub static LAND_JOBS: AtomicU64 = AtomicU64::new(0);
pub static LAND_BYTES: AtomicU64 = AtomicU64::new(0);
pub static LAND_US: AtomicU64 = AtomicU64::new(0);
pub static LAND_INLINE: AtomicU64 = AtomicU64::new(0);
pub static BARRIERS_SAVED: AtomicU64 = AtomicU64::new(0);
pub static GEOMETRY_REUSED: AtomicU64 = AtomicU64::new(0);
pub static GEOMETRY_MISSES: AtomicU64 = AtomicU64::new(0);
pub static BLOCKS_SKIPPED: AtomicU64 = AtomicU64::new(0);
pub static RUNS_SKIPPED: AtomicU64 = AtomicU64::new(0);

use crate::runtime_v6::now;

// Times are offsets on one monotonic clock. A group can contain overlapping
// recordings. Report their envelope, never their sum as time on the critical path.
pub(crate) struct Group {
    pub session: u64,
    pub token: u64,
    pub lists: usize,
    pub times: [u64; 8],
}

impl Group {
    pub fn begin(lists: usize, bounds: impl Iterator<Item = (u64, u64)>) -> Option<Box<Self>> {
        if !profile() {
            return None;
        }
        let session = crate::play_profile::session();
        if session == 0 {
            return None;
        }
        let requested = now();
        let mut times = [0; 8];
        times[2] = requested;
        for (start, close) in bounds {
            if start != 0 && close >= start && close <= requested {
                if times[0] == 0 || start < times[0] {
                    times[0] = start;
                }
                times[1] = times[1].max(close);
            }
        }
        Some(Box::new(Self {
            session,
            token: crate::frame::current(),
            lists,
            times,
        }))
    }
    pub fn stamp(group: &mut Option<Box<Self>>, i: usize) {
        if let Some(g) = group {
            g.times[i] = now();
        }
    }
}
