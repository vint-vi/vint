//! One copy for the CPU of a resource, however many threads ask for it at once
//! (`texture/cpu_source.rs`, `buffer/cpu_copy.rs`).

use std::sync::{Condvar, Mutex, PoisonError};

use enginehook_contract::refusal::Refusal;
use enginehook_core::resources::Key;

/// The parents whose first copy is running now (a handful: one per
/// texture or buffer the engine reads on the CPU). A second asker of the same parent
/// waits for the first's tie; other parents never wait on it.
pub(crate) struct FirstCopy {
    running: Mutex<Vec<Key>>,
    ended: Condvar,
}

/// Takes `parent` out of the running set and wakes its waiters, also when
/// the first copy is refused (the next asker then tries itself).
struct Running<'a>(&'a FirstCopy, Key);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        let mut running = self.0.running.lock().unwrap_or_else(PoisonError::into_inner);
        running.retain(|key| *key != self.1);
        drop(running);
        self.0.ended.notify_all();
    }
}

impl FirstCopy {
    pub(crate) const fn new() -> Self {
        Self { running: Mutex::new(Vec::new()), ended: Condvar::new() }
    }

    /// Answers `tied()` when the parent already has its tie, else runs
    /// `first` alone for `parent`. `tied` is re-read under the set's lock:
    /// `first` ties before it leaves the set, so a waiter woken by it sees
    /// the tie.
    pub(crate) fn run<T>(
        &self,
        parent: Key,
        tied: impl Fn() -> Option<Result<T, Refusal>>,
        first: impl FnOnce() -> Result<T, Refusal>,
    ) -> Result<T, Refusal> {
        let mut running = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            if let Some(answer) = tied() {
                return answer;
            }
            if !running.contains(&parent) {
                break;
            }
            running = self.ended.wait(running).unwrap_or_else(PoisonError::into_inner);
        }
        running.push(parent);
        drop(running);
        let _running = Running(self, parent);
        first()
    }
}
