//! Runtime experiment. Counters are cumulative so captures never reset other observers.
use std::sync::{LazyLock, atomic::AtomicU64};

pub fn enabled() -> bool {
    static ON: LazyLock<bool> =
        LazyLock::new(|| std::env::var("VINT_RUNTIME_V1").as_deref() == Ok("1"));
    *ON
}

pub static COMPARE_PIECES: AtomicU64 = AtomicU64::new(0);
pub static SHARED_PIECES: AtomicU64 = AtomicU64::new(0);
pub static RELAY_READY: AtomicU64 = AtomicU64::new(0);
pub static CLEAN_PLANS: AtomicU64 = AtomicU64::new(0);
pub static FALLBACK_BATCHES: AtomicU64 = AtomicU64::new(0);
pub static DIRECT_BYTES: AtomicU64 = AtomicU64::new(0);
pub static BYPASS: AtomicU64 = AtomicU64::new(0);
pub static PLANE_PAIRS: AtomicU64 = AtomicU64::new(0);
pub static FETCH_BYTES: AtomicU64 = AtomicU64::new(0);
pub static FALLBACK_BYTES: AtomicU64 = AtomicU64::new(0);
pub static BLOCKED_READY: AtomicU64 = AtomicU64::new(0);
