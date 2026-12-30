//! Per-frame counters and timers for EngineHook.
//!
//! The question this crate answers is "how often per frame does X happen, and
//! how much does it cost". It is a measuring instrument, never evidence that a
//! path is native, and never a switch: nothing reads a counter to decide.
//!
//! # Compiled out by default
//!
//! Without the `enabled` feature every macro expands to nothing: no atomic, no
//! timestamp, and the macro arguments are not evaluated. [`Counter`] is a
//! zero-sized type and [`frame_end`] is an empty inline function. The product
//! build pays nothing; a measuring build turns the feature on from the app.
//!
//! # Use
//!
//! Each crate declares its counters in one place:
//!
//! ```
//! enginehook_telemetry::counters! {
//!     pub CREATE_BUFFER = "create/buffer";
//!     pub UPLOAD_BYTES = "upload/bytes";
//! }
//! fn create(size: u64) {
//!     enginehook_telemetry::timed!(CREATE_BUFFER);   // time to end of scope
//!     enginehook_telemetry::count!(UPLOAD_BYTES, size); // one event, `size` units
//! }
//! # create(4);
//! ```
//!
//! The macro also defines `COUNTERS`, the crate's list. The app registers every
//! crate's list once with [`register`], starts the reporter with [`start`], and
//! calls [`frame_end`] once per presented frame.
//!
//! # Two tiers
//!
//! `enabled` (the app's `telemetry`) is the partial tier: [`count!`],
//! [`timed!`] and the per-frame report, used on paths that run per frame,
//! per list, per pass, per resource or per wait. The `full` feature (the
//! app's `telemetry-full`) adds the hot-path instruments: [`count_hot!`] and
//! [`sampled!`], used per draw, per execute, per bind or per descriptor
//! write (more than about ten thousand calls a second). Without `full` they
//! expand to nothing and their arguments are not evaluated, so the partial
//! tier puts no instruction on those paths. Their counters stay declared and
//! read zero.
//!
//! # Cost when enabled
//!
//! Every thread owns a shard (one cache line) in every counter. The owner adds
//! with a plain load + store, no locked instruction and no sharing; only the
//! threads beyond [`SHARDS`]` - 1` share the last shard with an atomic add.
//! Timers read the TSC. The frame boundary sums the shards of the threads seen
//! so far; formatting and file writes happen on the reporter thread.

#![deny(clippy::undocumented_unsafe_blocks)]

#![cfg_attr(not(feature = "enabled"), allow(unused))]

mod once;

pub mod creates;
pub mod doing;
pub mod entry;
pub mod hitch;
pub mod lock;
pub mod reload;
pub mod repeats;
pub mod zeroed;

#[cfg(feature = "enabled")]
mod clock;
#[cfg(feature = "enabled")]
mod counter;
#[cfg(feature = "enabled")]
mod frame;
#[cfg(feature = "enabled")]
mod report;
#[cfg(feature = "enabled")]
pub mod ab;
#[cfg(feature = "enabled")]
mod ab_priority;
#[cfg(feature = "enabled")]
pub mod frame_times;
#[cfg(feature = "enabled")]
pub mod perf;
#[cfg(feature = "enabled")]
pub mod frame_cpu;
#[cfg(feature = "enabled")]
pub mod roles;
#[cfg(feature = "enabled")]
pub mod phase;
#[cfg(all(feature = "enabled", windows))]
pub mod stall;

#[cfg(feature = "enabled")]
pub use counter::{Counter, SAMPLE_EVERY, SHARDS, Sampled, Timer, Totals};
#[cfg(feature = "enabled")]
pub use frame::{Aggregator, frame_end, register, start};
#[cfg(feature = "enabled")]
pub use frame_times::{paced, present_begin};
#[cfg(feature = "enabled")]
pub use frame_cpu::executed;
#[cfg(feature = "enabled")]
pub use perf::frame_begin;
#[cfg(feature = "enabled")]
pub use report::{FileSink, Report, Row, Sink};

#[cfg(not(feature = "enabled"))]
mod off;
#[cfg(not(feature = "enabled"))]
pub use off::{Counter, executed, frame_begin, frame_end, paced, present_begin, register};

/// Whether this build measures. A `const`, so `if enabled() { .. }` folds away.
pub const fn enabled() -> bool {
    cfg!(feature = "enabled")
}

/// Whether this build carries the hot-path instruments (the `full` tier).
pub const fn full() -> bool {
    cfg!(feature = "full")
}

/// Declares a crate's counters and its `COUNTERS` list.
#[cfg(feature = "enabled")]
#[macro_export]
macro_rules! counters {
    ($($vis:vis $id:ident = $name:literal;)*) => {
        $($vis static $id: $crate::Counter = $crate::Counter::new($name);)*
        /// Every counter this crate declares, for `enginehook_telemetry::register`.
        pub static COUNTERS: &[&$crate::Counter] = &[$(&$id),*];
    };
}

/// Declares a crate's counters and its `COUNTERS` list.
#[cfg(not(feature = "enabled"))]
#[macro_export]
macro_rules! counters {
    ($($vis:vis $id:ident = $name:literal;)*) => {
        /// Every counter this crate declares (empty: telemetry is compiled out).
        pub static COUNTERS: &[&$crate::Counter] = &[];
    };
}

/// The switch `name` of an A/B trial ([`ab`]): in the measuring build what the
/// run's plan says now, else `default`. Without telemetry it is `default` and
/// nothing else: no name, no load, no byte.
#[cfg(feature = "enabled")]
#[macro_export]
macro_rules! ab_on {
    ($name:literal, $default:expr) => {{
        static SITE: $crate::ab::Site = $crate::ab::Site::new($name);
        SITE.on($default)
    }};
}

/// The switch `name` of an A/B trial: here its default, nothing else.
#[cfg(not(feature = "enabled"))]
#[macro_export]
macro_rules! ab_on {
    ($name:literal, $default:expr) => {
        $default
    };
}

/// Counts one event; `count!(C, n)` also adds `n` units (bytes, items) to it.
#[cfg(feature = "enabled")]
#[macro_export]
macro_rules! count {
    ($id:path) => {
        $id.add(0)
    };
    ($id:path, $n:expr) => {
        $id.add(($n) as u64)
    };
}

/// Counts one event; `count!(C, n)` also adds `n` units (bytes, items) to it.
#[cfg(not(feature = "enabled"))]
#[macro_export]
macro_rules! count {
    ($id:path) => {
        ()
    };
    ($id:path, $n:expr) => {
        ()
    };
}

/// [`count!`] for a hot path (per draw, execute, bind or descriptor write):
/// compiled in only with the `full` tier, nothing otherwise (the arguments
/// are not evaluated).
#[cfg(feature = "full")]
#[macro_export]
macro_rules! count_hot {
    ($id:path) => {
        $id.add(0)
    };
    ($id:path, $n:expr) => {
        $id.add(($n) as u64)
    };
}

/// [`count!`] for a hot path: nothing below the `full` tier.
#[cfg(not(feature = "full"))]
#[macro_export]
macro_rules! count_hot {
    ($id:path) => {
        ()
    };
    ($id:path, $n:expr) => {
        ()
    };
}

/// `sampled!(C);` counts one event and times one in
/// [`SAMPLE_EVERY`] of this thread's events to the end of the enclosing scope:
/// for the hottest paths (binds), where timing every call would cost more
/// than the call. The per-second line shows the sampled mean cost. A hot-path
/// instrument: compiled in only with the `full` tier.
#[cfg(feature = "full")]
#[macro_export]
macro_rules! sampled {
    ($id:path) => {
        let _enginehook_sample = $id.sampled();
    };
}

/// `sampled!(C);` counts one event and times one in `SAMPLE_EVERY` of this
/// thread's events to the end of the enclosing scope: nothing below the
/// `full` tier.
#[cfg(not(feature = "full"))]
#[macro_export]
macro_rules! sampled {
    ($id:path) => {};
}

/// `timed!(C);` counts one event and times it to the end of the enclosing
/// scope. `timed!(C, expr)` times only `expr` and returns its value.
#[cfg(feature = "enabled")]
#[macro_export]
macro_rules! timed {
    ($id:path) => {
        let _enginehook_timer = $crate::Timer::start(&$id);
    };
    ($id:path, $e:expr) => {{
        let _enginehook_timer = $crate::Timer::start(&$id);
        $e
    }};
}

/// `timed!(C);` counts one event and times it to the end of the enclosing
/// scope. `timed!(C, expr)` times only `expr` and returns its value.
#[cfg(not(feature = "enabled"))]
#[macro_export]
macro_rules! timed {
    ($id:path) => {};
    ($id:path, $e:expr) => {
        $e
    };
}

/// A moment for [`since!`], for an interval that starts on one thread and ends
/// on another: 0 (no moment) without telemetry.
#[inline(always)]
pub fn stamp() -> u64 {
    #[cfg(feature = "enabled")]
    return clock::ticks();
    #[cfg(not(feature = "enabled"))]
    0
}

/// The calling thread enters the step `name` of its frame, for the stall
/// watchdog's `phase=` (measuring build, the roles with one thread; nothing
/// without telemetry). Timed scopes and the title's waits say theirs alone:
/// this is for a step that has neither.
#[inline(always)]
pub fn step_begins(name: &'static str) {
    #[cfg(feature = "enabled")]
    phase::enter(name, clock::ticks());
    #[cfg(not(feature = "enabled"))]
    let _ = name;
}

/// The calling thread left the step `name` ([`step_begins`]).
#[inline(always)]
pub fn step_ends(name: &'static str) {
    #[cfg(feature = "enabled")]
    phase::leave(name, clock::ticks());
    #[cfg(not(feature = "enabled"))]
    let _ = name;
}

/// `since!(C, start);` counts one event timed from the [`stamp`] `start` to
/// now; a zero `start` counts nothing.
#[cfg(feature = "enabled")]
#[macro_export]
macro_rules! since {
    ($id:path, $start:expr) => {
        $id.add_since($start)
    };
}

/// `since!(C, start);` counts one event timed from a [`stamp`]: nothing
/// without telemetry.
#[cfg(not(feature = "enabled"))]
#[macro_export]
macro_rules! since {
    ($id:path, $start:expr) => {
        ()
    };
}

/// `by_role!(FenceWait);` times to the end of the enclosing scope and books it
/// to the calling thread's role (`frame_cpu::Kind`, `frame-cpu.tsv`).
#[cfg(feature = "enabled")]
#[macro_export]
macro_rules! by_role {
    ($kind:ident) => {
        let _enginehook_role_timer = $crate::frame_cpu::RoleTimer::start($crate::frame_cpu::Kind::$kind);
    };
}

/// `by_role!(FenceWait);` times to the end of the enclosing scope and books it
/// to the calling thread's role: nothing without telemetry.
#[cfg(not(feature = "enabled"))]
#[macro_export]
macro_rules! by_role {
    ($kind:ident) => {};
}

#[cfg(all(test, feature = "enabled", not(feature = "full")))]
mod partial_tests {
    crate::counters! {
        HOT = "test/partial-hot";
    }

    #[test]
    fn the_partial_tier_compiles_the_hot_instruments_out() {
        let evaluated = std::cell::Cell::new(false);
        crate::count_hot!(HOT, {
            evaluated.set(true);
            1
        });
        crate::sampled!(HOT);
        assert!(!evaluated.get());
        assert!(!crate::full());
        assert_eq!(COUNTERS.len(), 1);
        assert_eq!(HOT.totals().events, 0);
    }
}
