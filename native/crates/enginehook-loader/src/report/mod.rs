//! What is written when the title crashes or stands still: the crash report,
//! the stacks of every thread, the samplers and the profile.

#[cfg(windows)]
pub(crate) mod crash;
#[cfg(all(windows, feature = "diagnostics"))]
pub(crate) mod crash_driver;
#[cfg(windows)]
pub(crate) mod crash_memory;
#[cfg(all(windows, feature = "diagnostics"))]
pub(crate) mod profile;
#[cfg(all(windows, any(test, feature = "diagnostics", feature = "telemetry")))]
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
pub(crate) mod sampler;
// The stall report walks every thread's stack in the product build too.
#[cfg(windows)]
#[cfg_attr(not(feature = "diagnostics"), allow(dead_code))]
pub(crate) mod stacks;
#[cfg(windows)]
pub(crate) mod stall_threads;
