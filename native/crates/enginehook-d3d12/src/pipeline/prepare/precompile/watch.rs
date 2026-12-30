//! What the caller of a precompile sees and controls while it runs: the
//! pass, its progress, and a cancel flag (the first window's close).

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// One pass of the precompile, in order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pass {
    /// The listed console containers.
    Containers,
    /// The listed mesh creates' final stages.
    Meshes,
    /// The listed pixel forms ([`super::forms`]).
    Forms,
    /// The derived pipelines' stages ([`super::derive`]).
    Derived,
    /// The programs of the screen effects the settings leave out
    /// ([`super::effects`]).
    Effects,
}

impl Pass {
    /// How many passes a whole run has.
    pub const COUNT: usize = 4;

    /// The pass's position, from 0. The effects' own follows the last one and
    /// is there only when a setting asks: shown in its place.
    pub const fn index(self) -> usize {
        match self {
            Pass::Containers => 0,
            Pass::Meshes => 1,
            Pass::Forms => 2,
            Pass::Derived | Pass::Effects => 3,
        }
    }

    /// The pass as the progress window shows it.
    pub const fn name(self) -> &'static str {
        match self {
            Pass::Containers => "All shaders",
            Pass::Meshes => "Mesh shaders",
            Pass::Forms => "Shader variants",
            Pass::Derived => "Masked variants",
            Pass::Effects => "Screen effects",
        }
    }
}

/// The caller's side of one run.
#[derive(Clone, Copy)]
pub struct Watch<'a> {
    /// Set to stop: each worker ends before its next item, what is done is
    /// stored, no marker is written ([`super::PRECOMPILE_CANCELLED`]).
    pub cancel: &'a AtomicBool,
    /// Called on the workers with the pass, its items done and its total.
    pub progress: &'a (dyn Fn(Pass, u64, u64) + Sync),
}

/// The progress of the pass now running.
pub(super) struct Progress<'a> {
    watch: Watch<'a>,
    done: AtomicU64,
    total: AtomicU64,
}

impl<'a> Progress<'a> {
    pub(super) fn new(watch: Watch<'a>) -> Self {
        Self { watch, done: AtomicU64::new(0), total: AtomicU64::new(0) }
    }

    /// `pass` starts with `total` items (between passes: no worker runs).
    pub(super) fn begin(&self, pass: Pass, total: usize) {
        self.done.store(0, Ordering::Relaxed);
        self.total.store(total as u64, Ordering::Relaxed);
        (self.watch.progress)(pass, 0, total as u64);
    }

    /// One item of `pass` ended.
    pub(super) fn settle(&self, pass: Pass) {
        let done = self.done.fetch_add(1, Ordering::Relaxed) + 1;
        (self.watch.progress)(pass, done, self.total.load(Ordering::Relaxed));
    }

    pub(super) fn cancelled(&self) -> bool {
        self.watch.cancel.load(Ordering::Relaxed)
    }
}
