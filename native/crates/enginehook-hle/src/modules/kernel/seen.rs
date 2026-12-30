use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

/// Lock-free "first time this value shows up" set for log-once lines.
///
/// The title calls SetThreadPriority / SetThreadGroupAffinity from its own
/// threads at any time; a global mutex there serialises unrelated title
/// threads just to decide whether to print a line. Slots fill in order and
/// each slot is claimed with one compare-exchange, so a value lands in exactly
/// one slot even when two threads race on it.
pub(super) struct Seen<const N: usize> {
    slots: [AtomicU64; N],
    /// `u64::MAX` cannot be stored shifted by one; it gets its own flag.
    max: AtomicBool,
    /// What `first` answers once every slot is taken: `true` keeps logging
    /// (rare error paths, where losing a line loses a diagnosis), `false`
    /// goes quiet (per-call paths, where a title churning values would spam).
    when_full: bool,
}

impl<const N: usize> Seen<N> {
    pub(super) const fn new(when_full: bool) -> Self {
        Self {
            slots: [const { AtomicU64::new(0) }; N],
            max: AtomicBool::new(false),
            when_full,
        }
    }

    /// True the first time `key` is passed in.
    pub(super) fn first(&self, key: u64) -> bool {
        // Stored as key + 1 so that 0 marks an empty slot.
        let Some(stored) = key.checked_add(1) else {
            return !self.max.swap(true, Relaxed);
        };
        for slot in &self.slots {
            match slot.load(Relaxed) {
                v if v == stored => return false,
                0 => match slot.compare_exchange(0, stored, Relaxed, Relaxed) {
                    Ok(_) => return true,
                    Err(v) if v == stored => return false,
                    Err(_) => {}
                },
                _ => {}
            }
        }
        self.when_full
    }

    #[cfg(test)]
    pub(super) fn contains(&self, key: u64) -> bool {
        match key.checked_add(1) {
            Some(stored) => self.slots.iter().any(|s| s.load(Relaxed) == stored),
            None => self.max.load(Relaxed),
        }
    }
}
