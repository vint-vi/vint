//! What is done with one listed record that is asked for ahead of the title.
//!
//! A record is prepared when the prepared log says that the driver made its own
//! driver key ([`super::super::variant::variants`], "Prepared"). A session lists records no walk
//! has seen: the pipelines the title asks for the first time, with their
//! variants, and a limited variant at its first draw. The launcher asks for no
//! preparation for them: a walk rebuilds the whole list for its keys (12 s for
//! 184,420 records on 14 threads, measured) and the player would wait for it at
//! nearly every start. Until something has the driver make them they are made as
//! in a first session: the base at the title's create, a masked variant beside
//! it.
//!
//! So the game does it itself after its start, in the one order of
//! [`super::used_first`], which also takes the records earlier sessions drew
//! with and keeps their pipelines. For each record the description is rebuilt as
//! the walk does, and [`Asking::ask`]
//!
//! - leaves it when this process holds the object or makes it now;
//! - leaves a record that is not to be kept when the log says the driver has its
//!   key (another record of the same description was made);
//! - else asks the driver, and keeps the pipeline in the book or drops it. One
//!   the log did not call made and that comes back in under [`LONG`] was in the
//!   driver's cache from an earlier process: *found* ([`Answer::Found`]), and the
//!   record is prepared from the next start. One that takes longer was compiled
//!   now, in a process that is ended from outside: *made in play*, as any compile
//!   in play ([`super::compiling`]), and the next session asks once more and
//!   finds it.
//!
//! Which driver key the record is, is written down when the log does not say it
//! ([`Asking::link`]). Nothing waits for any of it. A session that ends in the
//! middle has written what it got to. A record the driver refuses is left to the
//! title's own create, which stops by its name if it must.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Instant;

use enginehook_cache::pipeline_logs::{Answer, Prepared};
use enginehook_contract::progress;
use windows::Win32::Graphics::Direct3D12::ID3D12PipelineState;

use super::compiling::{Compile, LONG, Shape};
use super::super::make::driver_key::DriverKey;
use super::precreate::{Outcome, SKIP_DRIVER_DIED};

/// What was done, as [`Asking::counts`] has it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in crate::pipeline) struct Counts {
    /// The log says the driver has it: not asked, or asked only to keep it.
    pub(in crate::pipeline) driver_had: u64,
    /// This process held it or made it at that moment.
    pub(in crate::pipeline) held: u64,
    pub(in crate::pipeline) found: u64,
    /// The driver took [`LONG`] or more, or the title made it meanwhile.
    pub(in crate::pipeline) compiled: u64,
    /// Pipelines kept in the book.
    pub(in crate::pipeline) kept: u64,
    /// The longest single create, and the millisecond of the run it ended at.
    pub(in crate::pipeline) longest_ms: u64,
    pub(in crate::pipeline) longest_at_ms: u64,
}

/// What the records are asked with: the prepared log as this process opened it,
/// and its counts.
pub(in crate::pipeline) struct Asking {
    prepared: Prepared,
    /// The build these records have their driver keys in.
    walk: u64,
    counts: [AtomicU64; 5],
    longest: Mutex<(u64, u64)>,
}

impl Asking {
    pub(in crate::pipeline) fn of(prepared: Prepared, walk: u64) -> Self {
        Self { prepared, walk, counts: Default::default(), longest: Mutex::default() }
    }

    fn count(&self, at: usize) {
        self.counts[at].fetch_add(1, Relaxed);
    }

    pub(in crate::pipeline) fn counts(&self) -> Counts {
        let [driver_had, held, found, compiled, kept] = self.counts.each_ref().map(|count| count.load(Relaxed));
        let (longest_ms, longest_at_ms) = *self.longest.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        Counts { driver_had, held, found, compiled, kept, longest_ms, longest_at_ms }
    }

    /// Whether the log says that the driver made the listed `record`.
    pub(in crate::pipeline) fn made(&self, record: u128) -> bool {
        self.prepared.made(record, self.walk)
    }

    /// The listed `record` is the driver key `key`: written down unless the log
    /// says so.
    pub(in crate::pipeline) fn link(&self, record: u128, key: &DriverKey) -> bool {
        let news = self.prepared.key_of(record, self.walk) != Some(key.0);
        if news {
            super::sessions::linked(record, key);
        }
        news
    }

    /// Settles the description `key` of a listed record, which the driver makes
    /// with `create` (see the module text). `held`: whether this process holds
    /// the object of a key or makes it now. `keep`: takes the pipeline of a
    /// record that is kept.
    pub(in crate::pipeline) fn ask(
        &self,
        key: &DriverKey,
        shape: Shape<'_>,
        held: impl Fn(&DriverKey) -> bool,
        keep: Option<&dyn Fn(ID3D12PipelineState)>,
        create: impl FnOnce() -> windows::core::Result<ID3D12PipelineState>,
    ) -> Outcome {
        let had = self.prepared.get(key.0);
        // No process asks this driver for it ahead of the title again.
        if matches!(had, Some(Answer::Crashed | Answer::TimedOut)) {
            return Outcome::Skipped(SKIP_DRIVER_DIED);
        }
        if held(key) {
            self.count(1);
            return Outcome::Present;
        }
        let has = had.is_some_and(Answer::has);
        if has && keep.is_none() {
            self.count(0);
            return Outcome::Known;
        }
        let compile = Compile::ahead(key, shape);
        let begun = Instant::now();
        let made = compile.create(create);
        let took = begun.elapsed();
        // A long one is written down as made in play here.
        drop(compile);
        self.longest(took.as_millis() as u64);
        let pso = match made {
            Ok(pso) => pso,
            Err(error) => return super::precreate::skip(&error),
        };
        // Made by the title meanwhile, a short answer says nothing of the driver's cache.
        let ours = !held(key);
        if let Some(keep) = keep {
            keep(pso);
            self.count(4);
        }
        if has {
            self.count(0);
        } else if took < LONG && ours {
            super::sessions::found(key);
            self.count(2);
        } else {
            self.count(3);
        }
        Outcome::Created
    }

    fn longest(&self, ms: u64) {
        let mut longest = self.longest.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if ms > longest.0 {
            *longest = (ms, progress::now_ms());
        }
    }
}

#[cfg(test)]
#[path = "tests/remainder.rs"]
mod tests;
