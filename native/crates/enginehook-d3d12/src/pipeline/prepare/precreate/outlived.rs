//! Whether the driver's cache is nearly all code that nobody asks for any more:
//! after a change of the translator most pipelines come out new, and the old
//! ones stay in the driver's files, which only grow. The driver opens them
//! with the device and keeps their index in RAM
//! ([`crate::pipeline::driver_files`]), so then a new generation is worth it
//! ([`super::super::epoch::Fresh::Outlived`]).
//!
//! It is asked before a walk over the whole list: the description of each
//! pipeline is built, for its key, and nothing is asked of the driver. After
//! an ordinary change it ends early, at the tenth that is still known.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, PoisonError};

use enginehook_cache::pipeline_logs::Prepared;
use enginehook_host::conversion_threads;
use windows::Win32::Graphics::Direct3D12::ID3D12Device;

use crate::pipeline::make::driver_key::DriverKey;
use crate::pipeline::stage::stage_store::StageStore;
use super::list::Record;
use super::{Task, Walker, one, order, roots_of, walk_priority};

/// The keys of what is asked for now, beside what the driver has.
pub(in crate::pipeline) struct Census<'p> {
    had: &'p Prepared,
    /// How many are looked at, at most.
    listed: usize,
    asked: Mutex<HashSet<u128>>,
    known: AtomicUsize,
}

impl<'p> Census<'p> {
    fn new(had: &'p Prepared, listed: usize) -> Self {
        Self { had, listed, asked: Mutex::default(), known: AtomicUsize::new(0) }
    }

    pub(super) fn see(&self, key: &DriverKey) {
        let new = self.asked.lock().unwrap_or_else(PoisonError::into_inner).insert(key.0);
        if new && self.had.get(key.0).is_some() {
            self.known.fetch_add(1, Relaxed);
        }
    }

    /// More than a tenth is known, whatever the rest is.
    fn settled(&self) -> bool {
        self.known.load(Relaxed) * 10 > self.listed
    }

    fn outlived(self) -> bool {
        !self.settled() && self.had.worth_a_new_generation(&self.asked.into_inner().unwrap_or_else(PoisonError::into_inner))
    }
}

/// Whether the driver, which `had` compiled those, is better off with an empty
/// cache for `records`. An entry `left` out of the walk does not count.
pub(super) fn outlived(device: &ID3D12Device, shaders: Option<&StageStore>, records: &[Record], left: impl Fn(&Record) -> bool, had: &Prepared) -> bool {
    let mut entries = order::newest_first(records);
    entries.retain(|record| !left(record));
    // As `Prepared::worth_a_new_generation` for this many: no key is needed.
    if entries.is_empty() || had.len() * 2 < entries.len() {
        return false;
    }
    let begun = std::time::Instant::now();
    let roots: HashMap<_, _> = roots_of(device, records);
    let census = Census::new(had, entries.len());
    let walker = Walker { device, shaders, roots: &roots, task: Task::Keys(&census) };
    let next = AtomicUsize::new(0);
    let work = || {
        walk_priority();
        while !census.settled()
            && let Some(entry) = entries.get(next.fetch_add(1, Relaxed))
        {
            one(&walker, entry);
        }
    };
    std::thread::scope(|scope| {
        for _ in 1..conversion_threads::now(conversion_threads::Phase::Pipelines) {
            scope.spawn(work);
        }
        work();
    });
    let (looked, known) = (next.load(Relaxed).min(entries.len()), census.known.load(Relaxed));
    let outlived = census.outlived();
    tracing::info!(ms = begun.elapsed().as_millis() as u64, listed = entries.len(), looked, known, had = had.len(), outlived, "pipeline: what the driver's cache is still good for");
    outlived
}

#[cfg(test)]
mod tests {
    use super::*;
    use enginehook_cache::pipeline_logs::{Answer, Driver, Writer};

    /// What the log says of a driver that made the keys 0 to 99.
    fn had(dir: &std::path::Path) -> Prepared {
        let driver = Driver { card: "card".into(), version: 1, generation: "0a1b2c3d".into() };
        let (writer, _) = Writer::open(dir, Some(&driver)).unwrap();
        (0..100).for_each(|key| writer.prepared(key, Answer::Made));
        drop(writer);
        Prepared::read(dir, &driver).unwrap()
    }

    #[test]
    fn a_tenth_still_known_ends_the_count_and_keeps_the_cache() {
        let dir = tempfile::tempdir().unwrap();
        let had = had(dir.path());
        let census = Census::new(&had, 100);
        for key in 0..10 {
            census.see(&DriverKey(key));
            census.see(&DriverKey(key));
        }
        assert!(!census.settled(), "one is counted once");
        census.see(&DriverKey(10));
        assert!(census.settled() && !census.outlived());
    }

    #[test]
    fn a_cache_of_others_code_is_outlived() {
        let dir = tempfile::tempdir().unwrap();
        let had = had(dir.path());
        let census = Census::new(&had, 100);
        (95..195).for_each(|key| census.see(&DriverKey(key)));
        assert!(census.outlived());
        assert!(!Census::new(&had, 100).outlived(), "nothing could be built: nothing is known");
    }
}
