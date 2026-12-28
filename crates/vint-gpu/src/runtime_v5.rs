//! Independent startup experiments. Keep the recorded switch set stable across a capture.
use std::sync::{OnceLock, atomic::AtomicU64};

pub(crate) fn switches() -> &'static [&'static str] {
    static SWITCHES: OnceLock<Vec<&'static str>> = OnceLock::new();
    SWITCHES.get_or_init(|| {
        [
            ("submission", submission()),
            ("geometry", geometry()),
            ("resources", resources()),
            ("lighting", lighting()),
            ("structures", structures()),
            ("diagnostics", diagnostics()),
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
option!(submission, "VINT_V5_SUBMISSION");
option!(geometry, "VINT_V5_GEOMETRY");
option!(resources, "VINT_V5_RESOURCES");
option!(lighting, "VINT_V5_LIGHTING");
option!(structures, "VINT_V5_STRUCTURES");
option!(diagnostics, "VINT_V5_DIAGNOSTICS");
option!(profile, "VINT_V5_PROFILE");

pub static GEOMETRY_HITS: AtomicU64 = AtomicU64::new(0);
pub static LIGHTING_HITS: AtomicU64 = AtomicU64::new(0);
pub static RESOLVE_BATCHES: AtomicU64 = AtomicU64::new(0);
pub static STRUCTURE_HITS: AtomicU64 = AtomicU64::new(0);
pub static TEXTURE_PLANS: AtomicU64 = AtomicU64::new(0);
pub static ROWS_REUSED: AtomicU64 = AtomicU64::new(0);
pub static SLOT_BATCHES: AtomicU64 = AtomicU64::new(0);
pub static READY_RELEASES: AtomicU64 = AtomicU64::new(0);
pub static LOCK_US: AtomicU64 = AtomicU64::new(0);
pub static PLAN_US: AtomicU64 = AtomicU64::new(0);
pub static SWEEP_US: AtomicU64 = AtomicU64::new(0);
pub static DEPENDENCY_US: AtomicU64 = AtomicU64::new(0);
pub static DRAIN_US: AtomicU64 = AtomicU64::new(0);
pub static QUEUED_LISTS: AtomicU64 = AtomicU64::new(0);
pub static EMPTY_STARTS: AtomicU64 = AtomicU64::new(0);
pub static SUBMISSIONS: AtomicU64 = AtomicU64::new(0);
pub static HITCHES: AtomicU64 = AtomicU64::new(0);

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
pub(crate) static STARVED: AtomicBool = AtomicBool::new(false);
static UNTIL: AtomicU64 = AtomicU64::new(0);
static CAPTURE: AtomicU64 = AtomicU64::new(0);
pub(crate) fn mode() -> &'static str {
    static MODE: OnceLock<&str> = OnceLock::new();
    MODE.get_or_init(|| {
        if !profile() {
            "off"
        } else {
            match std::env::var("VINT_V5_MODE").as_deref() {
                Ok("detailed") => "detailed",
                Ok("hitch") => "hitch",
                _ => "lightweight",
            }
        }
    })
}

pub(crate) fn trigger() {
    if profile() && mode() == "hitch" && crate::play_profile::active() {
        CAPTURE.store(crate::play_profile::session(), Relaxed);
        UNTIL.fetch_max(crate::frame::current().saturating_add(16), Relaxed);
        HITCHES.fetch_add(1, Relaxed);
    }
}

pub(crate) fn detail() -> bool {
    profile() && mode() != "lightweight"
}

pub(crate) fn sampling() -> bool {
    if !detail() {
        return false;
    }
    let token = crate::frame::current();
    if mode() == "detailed" {
        return token % 16 == 0;
    }
    // Sparse lead-in plus closer observations for 16 frames after triggers.
    token % 64 == 0
        || (CAPTURE.load(Relaxed) == crate::play_profile::session()
            && token <= UNTIL.load(Relaxed)
            && token % 4 == 0)
}

thread_local! {
    static REASON: std::cell::Cell<Option<&'static str>> = const {std::cell::Cell::new(None)};
}

pub(crate) fn reject(reason: &'static str) -> bool {
    if diagnostics() {
        REASON.set(Some(reason));
    }
    false
}
pub(crate) fn take_reason() -> &'static str {
    REASON.take().unwrap_or("recording")
}

#[test]
fn runtime_v5_reason_is_consumed_once() {
    REASON.set(Some("input"));
    assert_eq!(take_reason(), "input");
    assert_eq!(take_reason(), "recording");
}
