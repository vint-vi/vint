//! Where the wall time of a late frame went (measuring build): the chain of
//! waits that led to the present, and what of it stays unexplained.
//!
//! Every thread keeps its newest waits, long calls and wake-ups in a ring in
//! memory ([`ring`]). When a frame took over 25 ms, or over 1.5 times the
//! median of the frames before it, a background thread copies the rings around
//! that frame, walks back from the present ([`chain`]: a wait leads to the
//! thread that ended it, at the moment it did) and appends the answer to
//! `hitches.txt`, `hitches.tsv` and `hitch-events.tsv` ([`run`]).
//!
//! What feeds the rings:
//!
//! - every `timed!` and `by_role!` scope and every call into our system layer
//!   that took [`SPAN_NS`] or longer, by name;
//! - the title's own waits, locks, sleeps and wake-ups, wrapped where the
//!   Windows function is handed out ([`import`]);
//! - our own waits ([`waiting`], [`fence_waiting`]) and what ends them
//!   ([`released`], [`fence_signal`]);
//! - GPU busy time per execute ([`gpu`]).
//!
//! Without `enabled` all of it is empty inline functions and zero-sized
//! guards, and [`import`] is the identity.

#[cfg(feature = "enabled")]
pub mod chain;
#[cfg(all(feature = "enabled", windows, target_arch = "x86_64"))]
mod imports;
// VINT, 2026-12-30. Optional main-thread join observer.
#[cfg(all(feature = "enabled", windows, target_arch = "x86_64"))]
pub use imports::observe_join;
#[cfg(feature = "enabled")]
mod ring;
#[cfg(all(feature = "enabled", windows))]
mod run;
#[cfg(all(feature = "enabled", windows))]
mod system;
#[cfg(feature = "enabled")]
mod text;
#[cfg(all(feature = "enabled", windows))]
mod who;

#[cfg(all(feature = "enabled", windows))]
pub use run::{set_video_memory, start};
#[cfg(all(feature = "enabled", windows))]
pub(crate) use run::presented;

/// A frame longer than this is late, whatever the frames before it took.
#[cfg(feature = "enabled")]
pub(crate) const LATE_MS: f64 = 25.0;

/// Whether a frame of `wall` ticks is reported: over [`LATE_MS`], or late by
/// the rule the player's log counts with ([`enginehook_contract::late`]).
#[cfg(feature = "enabled")]
pub(crate) fn is_late(wall: u64, median: u64, ticks_per_ms: f64) -> bool {
    wall as f64 > LATE_MS * ticks_per_ms || enginehook_contract::late::is_late(wall, median)
}

/// Named work shorter than this is not kept.
pub const SPAN_NS: u64 = 100_000;
/// A wait shorter than this is not kept.
pub const WAIT_NS: u64 = 20_000;

/// What ends a wait of ours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum On {
    /// Another thread, which calls [`released`] with the same object.
    Thread,
    /// The disk (a read, or the decode behind it).
    Disk,
    /// The display side: the swap chain's latency object.
    Display,
    /// The frame cap.
    Pace,
}

/// A wait or a piece of work, kept when this drops. Zero-sized when
/// telemetry is off.
#[must_use = "measured until this drops"]
pub struct Scope {
    #[cfg(feature = "enabled")]
    event: chain::Event,
}

#[cfg(feature = "enabled")]
impl Drop for Scope {
    #[inline]
    fn drop(&mut self) {
        let mut event = self.event;
        event.end = crate::clock::ticks();
        crate::phase::leave(event.name, event.end);
        ring::keep(event);
    }
}

#[cfg(feature = "enabled")]
fn scope(kind: chain::Kind, name: &'static str, object: u64, value: u64) -> Scope {
    let start = crate::clock::ticks();
    crate::phase::enter(name, start);
    Scope { event: chain::Event { kind, name, object, value, start, end: 0, cycles: 0, cpu: chain::NO_CPU } }
}

#[cfg(feature = "enabled")]
mod on {
    use super::chain::Kind;
    use super::{On, Scope, ring, scope};

    /// This thread waits on `object` until the answer drops.
    #[inline]
    pub fn waiting(on: On, name: &'static str, object: usize) -> Scope {
        let kind = match on {
            On::Thread => Kind::Wait,
            On::Disk => Kind::Disk,
            On::Display => Kind::Display,
            On::Pace => Kind::Pace,
        };
        scope(kind, name, object as u64, 0)
    }

    /// This thread waits until the host fence `fence` holds `value`.
    #[inline]
    pub fn fence_waiting(name: &'static str, fence: usize, value: u64) -> Scope {
        scope(Kind::Fence, name, fence as u64, value)
    }

    /// This thread is about to end the waits on `object`.
    #[inline]
    pub fn released(object: usize) {
        ring::signal(Kind::Signal, "", object as u64, 0);
    }

    /// This thread is about to submit the signal of `fence` to `value` on
    /// `queue` (`""`: a queue without a timer).
    #[inline]
    pub fn fence_signal(queue: &'static str, fence: usize, value: u64) {
        ring::signal(Kind::FenceSignal, queue, fence as u64, value);
    }

    /// This thread submitted a wait of `queue` for `fence` to reach `value`,
    /// which it had not yet.
    #[inline]
    pub fn queue_wait(queue: &'static str, fence: usize, value: u64) {
        ring::signal(Kind::QueueWait, queue, fence as u64, value);
    }

    /// Named work with an id (a pipeline name) until the answer drops.
    #[inline]
    pub fn work(name: &'static str, id: u64) -> Scope {
        scope(Kind::Span, name, id, 0)
    }

    /// One execute of `lane` ran on the GPU between two QPC readings.
    pub fn gpu(lane: &'static str, begin_qpc: u64, end_qpc: u64) {
        #[cfg(windows)]
        super::run::gpu(lane, begin_qpc, end_qpc);
        #[cfg(not(windows))]
        let _ = (lane, begin_qpc, end_qpc);
    }

    /// The address to hand out for the Windows function `name` at `address`:
    /// a wrapper that keeps the wait, lock or wake-up, else `address`.
    pub fn import(name: &str, address: usize) -> usize {
        #[cfg(all(windows, target_arch = "x86_64"))]
        return super::imports::wrap(name, address);
        #[cfg(not(all(windows, target_arch = "x86_64")))]
        {
            let _ = name;
            address
        }
    }
}

#[cfg(not(feature = "enabled"))]
mod on {
    use super::{On, Scope};

    /// Nothing to keep.
    #[inline(always)]
    pub fn waiting(_on: On, _name: &'static str, _object: usize) -> Scope {
        Scope {}
    }

    /// Nothing to keep.
    #[inline(always)]
    pub fn fence_waiting(_name: &'static str, _fence: usize, _value: u64) -> Scope {
        Scope {}
    }

    /// Nothing to keep.
    #[inline(always)]
    pub fn released(_object: usize) {}

    /// Nothing to keep.
    #[inline(always)]
    pub fn fence_signal(_queue: &'static str, _fence: usize, _value: u64) {}

    #[inline(always)]
    pub fn queue_wait(_queue: &'static str, _fence: usize, _value: u64) {}

    /// Nothing to keep.
    #[inline(always)]
    pub fn work(_name: &'static str, _id: u64) -> Scope {
        Scope {}
    }

    /// Nothing to keep.
    #[inline(always)]
    pub fn gpu(_lane: &'static str, _begin_qpc: u64, _end_qpc: u64) {}

    /// The function's own address.
    #[inline(always)]
    pub fn import(_name: &str, address: usize) -> usize {
        address
    }
}
pub use on::{fence_signal, fence_waiting, gpu, import, queue_wait, released, waiting, work};

/// A scope another module timed itself: named work that ran from TSC `start`
/// to `end`.
#[cfg(feature = "enabled")]
#[inline]
pub(crate) fn span(name: &'static str, start: u64, end: u64) {
    if crate::clock::elapsed(start, end) >= ring::span_ticks() {
        ring::long(chain::Kind::Span, name, 0, 0, start, end);
    }
}

/// A named lock was held from TSC `start` to `end`.
#[cfg(feature = "enabled")]
#[inline]
pub(crate) fn held(name: &'static str, start: u64, end: u64) {
    if crate::clock::elapsed(start, end) >= ring::span_ticks() {
        ring::long(chain::Kind::Held, name, 0, 0, start, end);
    }
}

/// This thread took the lock at `lock` at TSC `end`, after waiting from
/// `start` behind thread `holder` (0: not known).
#[cfg(feature = "enabled")]
#[inline]
pub(crate) fn lock_waited(name: &'static str, lock: usize, holder: u32, start: u64, end: u64) {
    if crate::clock::elapsed(start, end) >= ring::wait_ticks() {
        ring::long(chain::Kind::Lock, name, lock as u64, u64::from(holder), start, end);
    }
}

#[cfg(test)]
#[path = "hitch/tests.rs"]
mod tests;
