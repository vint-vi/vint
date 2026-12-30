//! What the measuring build (`--features telemetry`) writes about the run:
//! the counters' totals, the per-frame CPU shares, the locks, the threads,
//! and who holds the memory. `counters_dump` starts the others; in the
//! product build it is the only one, and does nothing.

pub(crate) mod counters_dump;
#[cfg(feature = "telemetry")]
pub(crate) mod frame_cpu_report;
#[cfg(all(windows, feature = "telemetry"))]
pub(crate) mod heap_sites;
#[cfg(all(windows, feature = "telemetry"))]
pub(crate) mod heap_tally;
#[cfg(feature = "telemetry")]
pub(crate) mod lock_report;
#[cfg(all(windows, feature = "telemetry"))]
pub(crate) mod os_owners;
#[cfg(feature = "telemetry")]
pub(crate) mod thread_profile;
