//! Compile-time log levels.
//!
//! The product build keeps `error`, `warn` and `info` (minimal); `debug` and
//! `trace` exist only in the `diagnostics` build. [`debug!`](crate::debug) and
//! [`trace!`](crate::trace) take `tracing`'s own syntax and expand to a
//! branch on [`DIAGNOSTICS`], a constant of this crate: in the product build
//! the branch is dead, so the call site, its format string and its argument
//! evaluation are removed by the compiler, while the arguments still
//! type-check (no unused-variable churn between builds).
//!
//! `tracing`'s own `max_level_*` / `release_max_level_*` features cannot do
//! this here: Cargo features only add, so the product build could narrow the
//! level but the diagnostics build could never widen it back, and the
//! `release_*` forms key on `debug_assertions`, which the release and `diag`
//! profiles both turn off. The runtime `ENGINEHOOK_LOG` filter only
//! lowers verbosity below this cap; it never selects a path.

/// Whether this build carries `debug` and `trace` lines.
pub const DIAGNOSTICS: bool = cfg!(feature = "diagnostics");

#[doc(hidden)]
pub use tracing as __tracing;

/// `tracing::debug!`, present only in the `diagnostics` build.
#[macro_export]
macro_rules! debug {
    ($($arg:tt)*) => {
        if $crate::log::DIAGNOSTICS {
            $crate::log::__tracing::debug!($($arg)*);
        }
    };
}

/// `tracing::trace!`, present only in the `diagnostics` build.
#[macro_export]
macro_rules! trace {
    ($($arg:tt)*) => {
        if $crate::log::DIAGNOSTICS {
            $crate::log::__tracing::trace!($($arg)*);
        }
    };
}
