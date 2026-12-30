//! The [`elog!`](crate::elog) macro and its compile-time gates (module
//! [`crate::category`]).

/// A line in one category: `elog!(texture, info, "text {x}")`, any
/// `tracing` field/format syntax after the level. The target is
/// `<category>|<module path>`, so the tag costs nothing at run time.
///
/// Compile-time gating, no runtime branch: `debug`/`trace` outside the
/// `diagnostics` build expand to an unused closure around the event (it still
/// type-checks, so no unused-variable churn between builds, and it emits no
/// code). What is compiled in then goes through the runtime
/// `ENGINEHOOK_LOG` filter, decided once per call site.
#[macro_export]
macro_rules! elog {
    ($cat:ident, error, $($arg:tt)+) => {
        $crate::__elog_gate!($cat, $crate::log::__tracing::error!(target: concat!(stringify!($cat), "|", module_path!()), $($arg)+))
    };
    ($cat:ident, warn, $($arg:tt)+) => {
        $crate::__elog_gate!($cat, $crate::log::__tracing::warn!(target: concat!(stringify!($cat), "|", module_path!()), $($arg)+))
    };
    ($cat:ident, info, $($arg:tt)+) => {
        $crate::__elog_gate!($cat, $crate::log::__tracing::info!(target: concat!(stringify!($cat), "|", module_path!()), $($arg)+))
    };
    ($cat:ident, debug, $($arg:tt)+) => {
        $crate::__elog_diag!($crate::__elog_gate!($cat, $crate::log::__tracing::debug!(target: concat!(stringify!($cat), "|", module_path!()), $($arg)+)))
    };
    ($cat:ident, trace, $($arg:tt)+) => {
        $crate::__elog_diag!($crate::__elog_gate!($cat, $crate::log::__tracing::trace!(target: concat!(stringify!($cat), "|", module_path!()), $($arg)+)))
    };
}

/// Keeps `debug`/`trace` only in the `diagnostics` build.
#[cfg(feature = "diagnostics")]
#[doc(hidden)]
#[macro_export]
macro_rules! __elog_diag {
    ($($t:tt)*) => { $($t)* };
}

#[cfg(not(feature = "diagnostics"))]
#[doc(hidden)]
#[macro_export]
macro_rules! __elog_diag {
    ($($t:tt)*) => { { let _compiled_out = || { $($t)* }; } };
}

/// Refuses an unknown category name at compile time (one arm per category).
#[doc(hidden)]
#[macro_export]
macro_rules! __elog_gate {
    (boot, $($t:tt)*) => { $($t)* };
    (texture, $($t:tt)*) => { $($t)* };
    (buffer, $($t:tt)*) => { $($t)* };
    (book, $($t:tt)*) => { $($t)* };
    (pso, $($t:tt)*) => { $($t)* };
    (shader, $($t:tt)*) => { $($t)* };
    (list, $($t:tt)*) => { $($t)* };
    (queue, $($t:tt)*) => { $($t)* };
    (present, $($t:tt)*) => { $($t)* };
    (io, $($t:tt)*) => { $($t)* };
    (stop, $($t:tt)*) => { $($t)* };
    (crash, $($t:tt)*) => { $($t)* };
    (hang, $($t:tt)*) => { $($t)* };
    (title, $($t:tt)*) => { $($t)* };
    (hle, $($t:tt)*) => { $($t)* };
    (perf, $($t:tt)*) => { $($t)* };
    (misc, $($t:tt)*) => { $($t)* };
}
