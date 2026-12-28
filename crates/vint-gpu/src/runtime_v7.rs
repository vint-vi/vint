//! Independent startup experiments. Keep the recorded switch set stable across a capture.
use std::sync::{OnceLock, atomic::AtomicU64};

pub(crate) fn switches() -> &'static [&'static str] {
    static SWITCHES: OnceLock<Vec<&'static str>> = OnceLock::new();
    SWITCHES.get_or_init(|| {
        [
            ("submission", submission()),
            ("landing", landing()),
            ("slots", slots()),
            ("indexed", indexed()),
            ("predictive", predictive()),
            ("geometry", geometry()),
            ("probes", probes()),
            ("gathers", gathers()),
            ("opaque", opaque()),
            ("glass", glass()),
            ("resolve", resolve()),
            ("attribution", attribution()),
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
option!(submission, "VINT_V7_SUBMISSION");
option!(landing, "VINT_V7_LANDING");
option!(slots, "VINT_V7_SLOTS");
option!(indexed, "VINT_V7_INDEXED");
option!(predictive, "VINT_V7_PREDICTIVE");
option!(geometry, "VINT_V7_GEOMETRY");
option!(probes, "VINT_V7_PROBES");
option!(gathers, "VINT_V7_GATHERS");
option!(opaque, "VINT_V7_OPAQUE");
option!(glass, "VINT_V7_GLASS");
option!(resolve, "VINT_V7_RESOLVE");
option!(attribution, "VINT_V7_ATTRIBUTION");

pub static GEOMETRY_HITS: AtomicU64 = AtomicU64::new(0);
pub static PROBE_HITS: AtomicU64 = AtomicU64::new(0);
pub static GATHER_HITS: AtomicU64 = AtomicU64::new(0);
pub static OPAQUE_HITS: AtomicU64 = AtomicU64::new(0);
pub static GLASS_HITS: AtomicU64 = AtomicU64::new(0);
pub static RESOLVE_HITS: AtomicU64 = AtomicU64::new(0);
pub static LAND_JOBS: AtomicU64 = AtomicU64::new(0);
pub static LAND_US: AtomicU64 = AtomicU64::new(0);
pub static VISIBLE_US: AtomicU64 = AtomicU64::new(0);
pub static SLOT_BATCHES: AtomicU64 = AtomicU64::new(0);
pub static SLOT_CLEAN_US: AtomicU64 = AtomicU64::new(0);
pub static SLOT_RETURN_US: AtomicU64 = AtomicU64::new(0);
pub static SLOT_TAKE_US: AtomicU64 = AtomicU64::new(0);
pub static INDEXED_HITS: AtomicU64 = AtomicU64::new(0);
pub static DEMANDS: AtomicU64 = AtomicU64::new(0);
pub static PREDICTED: AtomicU64 = AtomicU64::new(0);
pub static READY: AtomicU64 = AtomicU64::new(0);
pub static PROMOTED: AtomicU64 = AtomicU64::new(0);
pub static REPEATS: AtomicU64 = AtomicU64::new(0);
pub static PREFIXES: AtomicU64 = AtomicU64::new(0);
pub static RELEASED: AtomicU64 = AtomicU64::new(0);
pub static PREPLANNED: AtomicU64 = AtomicU64::new(0);
pub static MERGED: AtomicU64 = AtomicU64::new(0);
pub static GATE_WAKES: AtomicU64 = AtomicU64::new(0);
pub static LAND_SPLITS: AtomicU64 = AtomicU64::new(0);
pub static VISIBLE_JOBS: AtomicU64 = AtomicU64::new(0);
pub static SLOT_COUNT: AtomicU64 = AtomicU64::new(0);
