//! Fixed storage that names an entry by a key (a list box address): the
//! lookup the open and in-flight list tables make at every list reset,
//! submission and drop.
//!
//! A key's entry is searched from its home entry (a hash of the key) over
//! the next `reach` entries, where `reach` is the farthest any key was ever
//! placed from its home, plus one. It only grows, so a key placed at distance
//! `d` is always inside the range a later lookup reads, whatever was freed
//! around it since: a lookup never stops at a free entry. With the tables a
//! few times larger than the lists the title keeps, `reach` stays at a
//! handful of entries; a table driven full degrades to reading all of it,
//! never to a wrong answer.
//!
//! No lock, no allocation. One key is taken, found and freed by one thread at
//! a time (the list's recording or submitting thread, handed over by the
//! engine); different keys run concurrently. A reader of the entries
//! themselves ([`KeySlots::used`]) may run at any time.

use std::sync::atomic::{AtomicUsize, Ordering};

/// `N` entries, each free (0) or holding one key.
pub(super) struct KeySlots<const N: usize> {
    keys: [AtomicUsize; N],
    /// Entries a lookup reads from the key's home.
    reach: AtomicUsize,
}

impl<const N: usize> KeySlots<N> {
    /// Every entry free.
    pub(super) const fn new() -> Self {
        Self { keys: [const { AtomicUsize::new(0) }; N], reach: AtomicUsize::new(0) }
    }

    /// The entry a key is searched from. The boxes are aligned and close
    /// together: the multiply spreads their addresses over the table.
    #[inline]
    fn home(key: usize) -> usize {
        ((key as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 32) as usize % N
    }

    /// The entry holding `key`; `None` for key 0 or a key not held.
    #[inline]
    pub(super) fn find(&self, key: usize) -> Option<usize> {
        if key == 0 {
            return None;
        }
        let home = Self::home(key);
        let reach = self.reach.load(Ordering::SeqCst).min(N);
        (0..reach).map(|distance| (home + distance) % N).find(|&at| self.keys[at].load(Ordering::SeqCst) == key)
    }

    /// Takes a free entry for `key` (nonzero, not held: the caller looked
    /// first); `None` with every entry taken. The entry is visible to
    /// [`Self::used`] from here and to [`Self::find`] once this returns.
    pub(super) fn take(&self, key: usize) -> Option<usize> {
        let home = Self::home(key);
        for distance in 0..N {
            let at = (home + distance) % N;
            let entry = &self.keys[at];
            if entry.load(Ordering::SeqCst) == 0
                && entry.compare_exchange(0, key, Ordering::SeqCst, Ordering::SeqCst).is_ok()
            {
                self.reach.fetch_max(distance + 1, Ordering::SeqCst);
                return Some(at);
            }
        }
        None
    }

    /// Gives entry `at` back.
    #[inline]
    pub(super) fn free(&self, at: usize) {
        self.keys[at].store(0, Ordering::SeqCst);
    }

    /// Whether entry `at` holds a key now.
    #[inline]
    pub(super) fn used(&self, at: usize) -> bool {
        self.keys[at].load(Ordering::SeqCst) != 0
    }

    /// Entries a lookup reads now (a test's and a bench's measure).
    #[cfg(test)]
    pub(super) fn reach(&self) -> usize {
        self.reach.load(Ordering::SeqCst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `count` keys that share one home entry in a table of `N`.
    fn colliding<const N: usize>(count: usize) -> Vec<usize> {
        let home = KeySlots::<N>::home(0x40);
        (1..).map(|i| i * 0x40).filter(|key| KeySlots::<N>::home(*key) == home).take(count).collect()
    }

    #[test]
    fn a_key_is_found_where_it_was_taken_and_not_after_it_is_freed() {
        let slots = KeySlots::<64>::new();
        assert_eq!(slots.find(0xA0), None);
        assert_eq!(slots.find(0), None);
        let at = slots.take(0xA0).unwrap();
        assert!(slots.used(at));
        assert_eq!(slots.find(0xA0), Some(at));
        assert_eq!(slots.find(0xB0), None);
        slots.free(at);
        assert!(!slots.used(at));
        assert_eq!(slots.find(0xA0), None);
    }

    /// The case a lookup that stopped at a free entry would lose: a key
    /// placed past two others stays found after they are freed.
    #[test]
    fn a_key_placed_past_others_is_found_after_they_are_freed() {
        let slots = KeySlots::<64>::new();
        let keys = colliding::<64>(3);
        let at: Vec<usize> = keys.iter().map(|key| slots.take(*key).unwrap()).collect();
        assert_eq!(slots.reach(), 3);
        slots.free(at[0]);
        slots.free(at[1]);
        assert_eq!(slots.find(keys[2]), Some(at[2]));
        assert_eq!(slots.find(keys[0]), None);
        // A freed entry is taken again, by its own key or another.
        assert_eq!(slots.take(keys[1]), Some(at[0]));
        assert_eq!(slots.find(keys[1]), Some(at[0]));
        assert_eq!(slots.find(keys[2]), Some(at[2]));
    }

    #[test]
    fn a_full_table_takes_nothing_more_and_still_finds_every_key() {
        let slots = KeySlots::<32>::new();
        let at: Vec<usize> = (1..=32).map(|key| slots.take(key).unwrap()).collect();
        let mut seen = at.clone();
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), 32, "every key has its own entry");
        assert_eq!(slots.take(99), None);
        for (key, at) in (1..=32).zip(&at) {
            assert_eq!(slots.find(key), Some(*at));
        }
        assert_eq!(slots.find(99), None);
        slots.free(at[7]);
        assert_eq!(slots.take(99), Some(at[7]));
        assert_eq!(slots.find(99), Some(at[7]));
    }

    /// Keys taken and freed from several threads at once: each thread only
    /// ever finds its own keys, at entries no other key holds.
    #[test]
    fn concurrent_keys_never_share_an_entry() {
        let slots: &'static KeySlots<128> = Box::leak(Box::new(KeySlots::new()));
        let owners: &'static [AtomicUsize; 128] = Box::leak(Box::new([const { AtomicUsize::new(0) }; 128]));
        let threads: Vec<_> = (0..4usize)
            .map(|thread| {
                std::thread::spawn(move || {
                    for round in 0..20_000usize {
                        let key = 0x1000 + ((thread * 31 + round % 24) << 6) + thread;
                        assert_eq!(slots.find(key), None);
                        let at = slots.take(key).expect("96 keys at most in 128 entries");
                        assert_eq!(owners[at].swap(key, Ordering::SeqCst), 0, "the entry was free");
                        assert_eq!(slots.find(key), Some(at));
                        assert_eq!(owners[at].swap(0, Ordering::SeqCst), key);
                        slots.free(at);
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        assert!((0..128).all(|at| !slots.used(at)));
    }
}
