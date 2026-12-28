//! Independent startup experiments. Keep the recorded switch set stable across a capture.
use std::sync::{OnceLock, atomic::AtomicU64};

pub(crate) fn switches() -> &'static [&'static str] {
    static SWITCHES: OnceLock<Vec<&'static str>> = OnceLock::new();
    SWITCHES.get_or_init(|| {
        [
            ("relay", relay()),
            ("composition", composition()),
            ("buffers", buffers()),
            ("streaming", streaming()),
            ("textures", textures()),
            ("submission", submission()),
            ("pacing", pacing()),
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
option!(relay, "VINT_V2_RELAY");
option!(composition, "VINT_V2_COMPOSITION");
option!(buffers, "VINT_V2_BUFFERS");
option!(streaming, "VINT_V2_STREAMING");
option!(textures, "VINT_V2_TEXTURES");
option!(submission, "VINT_V2_SUBMISSION");
option!(pacing, "VINT_V2_PACING");
option!(profile, "VINT_V2_PROFILE");

pub static STREAM_STARTS: AtomicU64 = AtomicU64::new(0);
pub static QUEUE_OLD: AtomicU64 = AtomicU64::new(0);
pub static TEXTURE_JOBS: AtomicU64 = AtomicU64::new(0);
pub static TEXTURE_BYTES: AtomicU64 = AtomicU64::new(0);
pub static IO_READ_US: AtomicU64 = AtomicU64::new(0);
pub static IO_DECODE_US: AtomicU64 = AtomicU64::new(0);
pub static IO_LAND_US: AtomicU64 = AtomicU64::new(0);
pub static IO_STORE_US: AtomicU64 = AtomicU64::new(0);
pub static IO_STORED: AtomicU64 = AtomicU64::new(0);
pub static BUFFER_SKIPS: AtomicU64 = AtomicU64::new(0);
pub static BUFFER_VIEWS: AtomicU64 = AtomicU64::new(0);
pub static BUFFER_JOIN_US: AtomicU64 = AtomicU64::new(0);
pub static BUFFER_REFRESH_US: AtomicU64 = AtomicU64::new(0);
pub static PACE_MISSES: AtomicU64 = AtomicU64::new(0);
pub static PACE_HOLD_US: AtomicU64 = AtomicU64::new(0);
pub static PACE_DRAIN_US: AtomicU64 = AtomicU64::new(0);
pub static PACE_FRAMES: AtomicU64 = AtomicU64::new(0);
pub static EARLY_BATCHES: AtomicU64 = AtomicU64::new(0);
pub static FLIGHT_WAITS: AtomicU64 = AtomicU64::new(0);
pub static GPU_GRAPHICS_US: AtomicU64 = AtomicU64::new(0);
pub static GPU_COMPUTE_US: AtomicU64 = AtomicU64::new(0);
pub static GPU_LISTS: AtomicU64 = AtomicU64::new(0);
