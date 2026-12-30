//! A named console call site: a counter and the named stop.
//!
//! A refusal is never a fallback: [`Site::refuse`] counts, writes the one
//! `STRICT STOP` line through [`enginehook_contract::refusal::stop_with`] and does
//! not return. [`Site::observe`] only counts a console call the native layer
//! answers with its own (no-op) behaviour.

use std::sync::atomic::{AtomicU64, Ordering};

use enginehook_contract::refusal::{Refusal, Value, stop_with};

#[derive(Debug)]
pub struct Site {
    seam: &'static str,
    reason: &'static str,
    count: AtomicU64,
}

impl Site {
    pub const fn new(seam: &'static str, reason: &'static str) -> Site {
        Site { seam, reason, count: AtomicU64::new(0) }
    }

    pub fn count(&self) -> u64 {
        self.count.load(Ordering::Relaxed)
    }

    /// Counts the refusal and stops. The shape is formatted only here.
    pub fn refuse(&'static self, shape: impl FnOnce() -> String) -> bool {
        self.count.fetch_add(1, Ordering::Relaxed);
        let shape = shape();
        stop_with(
            self.seam,
            Refusal::new(self.reason),
            &[("shape", Value::Show(&shape))],
        )
    }

    /// Counts one console request the native layer deliberately leaves
    /// without a host operation; the first one is a warning, so a call the
    /// title was never seen making shows up at once. Nothing is formatted
    /// after the first call.
    pub fn ignore(&'static self, shape: impl FnOnce() -> String) {
        if self.first() {
            tracing::warn!(seam = self.seam, reason = self.reason, shape = %shape(), "first ignored");
        }
    }

    /// Counts one observed call; nothing is formatted per call.
    pub fn observe(&'static self, shape: impl FnOnce() -> String) {
        if self.first() {
            tracing::info!(seam = self.seam, reason = self.reason, shape = %shape(), "first observed");
        }
    }

    /// `true` for the first call only. Off the first call it is one relaxed
    /// load of a line nobody writes any more (these sites sit on per-list
    /// recording paths): the full census is counted only in unit tests,
    /// which assert it. Telemetry counts belong to `counters!`.
    #[inline(always)]
    fn first(&self) -> bool {
        if cfg!(test) {
            return self.count.fetch_add(1, Ordering::Relaxed) == 0;
        }
        self.count.load(Ordering::Relaxed) == 0 && self.count.fetch_add(1, Ordering::Relaxed) == 0
    }
}
