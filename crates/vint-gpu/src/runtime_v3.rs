//! Independent startup experiments. Keep the recorded switch set stable across a capture.
use std::sync::{OnceLock, atomic::AtomicU64};

pub(crate) fn switches() -> &'static [&'static str] {
    static SWITCHES: OnceLock<Vec<&'static str>> = OnceLock::new();
    SWITCHES.get_or_init(|| {
        [
            ("profile", profile()),
            ("textures", textures()),
            ("streaming", streaming()),
            ("compute", compute()),
            ("pacing", pacing()),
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
option!(profile, "VINT_V3_PROFILE");
option!(textures, "VINT_V3_TEXTURES");
option!(streaming, "VINT_V3_STREAMING");
option!(compute, "VINT_V3_COMPUTE");
option!(pacing, "VINT_V3_PACING");

// Expire pressure even if presents stop during a loading screen.
fn clock_ms() -> u64 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    START
        .get_or_init(std::time::Instant::now)
        .elapsed()
        .as_millis() as u64
}
static UNTIL: AtomicU64 = AtomicU64::new(0);

pub(crate) fn frame(us: u32) {
    if (streaming() || crate::runtime_v4::streaming() || crate::runtime_v9::bursts()) && (40_000..150_000).contains(&us) {
        UNTIL.store(clock_ms() + 150, std::sync::atomic::Ordering::Relaxed);
    }
}

pub fn pressured() -> bool {
    clock_ms() < UNTIL.load(std::sync::atomic::Ordering::Relaxed)
}

pub static FILE_READ_US: AtomicU64 = AtomicU64::new(0);
pub static MEMORY_COPY_US: AtomicU64 = AtomicU64::new(0);
pub static STORE_HIT_US: AtomicU64 = AtomicU64::new(0);
pub static STORE_MISS_US: AtomicU64 = AtomicU64::new(0);
pub static STORE_HITS: AtomicU64 = AtomicU64::new(0);
pub static STORE_MISSES: AtomicU64 = AtomicU64::new(0);
pub static AGE_UNDER_1MS: AtomicU64 = AtomicU64::new(0);
pub static AGE_1_4MS: AtomicU64 = AtomicU64::new(0);
pub static AGE_4_16MS: AtomicU64 = AtomicU64::new(0);
pub static AGE_OVER_16MS: AtomicU64 = AtomicU64::new(0);
pub static STATUS_US: AtomicU64 = AtomicU64::new(0);
pub static STATUS_COUNT: AtomicU64 = AtomicU64::new(0);
pub static COALESCED_READS: AtomicU64 = AtomicU64::new(0);
pub static DECODE_DEFERRED: AtomicU64 = AtomicU64::new(0);
pub static TEXTURE_PREFETCH: AtomicU64 = AtomicU64::new(0);
pub static TEXTURE_REUSE: AtomicU64 = AtomicU64::new(0);
pub static TEXTURE_BATCHES: AtomicU64 = AtomicU64::new(0);
pub static TEXTURE_PREP_US: AtomicU64 = AtomicU64::new(0);
pub static PACE_PRESENTS: AtomicU64 = AtomicU64::new(0);
pub static PACE_LATE_US: AtomicU64 = AtomicU64::new(0);
pub static PACE_EARLY_US: AtomicU64 = AtomicU64::new(0);
pub static PACE_PENDING: AtomicU64 = AtomicU64::new(0);
pub static PACE_SAMPLES: AtomicU64 = AtomicU64::new(0);
pub static DISPLAY_INTERVALS: AtomicU64 = AtomicU64::new(0);
pub static DISPLAY_US: AtomicU64 = AtomicU64::new(0);
pub static DISPLAY_SKIPS: AtomicU64 = AtomicU64::new(0);
pub static DISPLAY_INVALID: AtomicU64 = AtomicU64::new(0);
pub static GPU_LIGHT_US: AtomicU64 = AtomicU64::new(0);
pub static GPU_REFLECT_US: AtomicU64 = AtomicU64::new(0);
pub static GPU_GI_US: AtomicU64 = AtomicU64::new(0);
pub static GPU_GEOMETRY_US: AtomicU64 = AtomicU64::new(0);
pub static GPU_SHADOW_US: AtomicU64 = AtomicU64::new(0);
pub static GPU_VOLUME_US: AtomicU64 = AtomicU64::new(0);
pub static GPU_POST_US: AtomicU64 = AtomicU64::new(0);
pub static GPU_SCALE_US: AtomicU64 = AtomicU64::new(0);
pub static GPU_LAYER_US: AtomicU64 = AtomicU64::new(0);
pub static GPU_BARRIER_US: AtomicU64 = AtomicU64::new(0);
pub static GPU_OTHER_US: AtomicU64 = AtomicU64::new(0);
pub static GPU_OVERFLOW: AtomicU64 = AtomicU64::new(0);
