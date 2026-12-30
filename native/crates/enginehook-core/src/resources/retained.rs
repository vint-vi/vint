//! Content the engine dropped and may ask again.
//!
//! A retained entry is an ordinary live entry of the book that only this
//! index names: [`ResourceBook::retain`] takes it from the engine's release,
//! [`ResourceBook::reuse`] hands it to the next ask of the same content, and
//! [`ResourceBook::bound_retained`] lets go of the oldest past the bound. The
//! content must be one that nobody writes any more: an entry goes back to use
//! while older GPU work may still read it.
//!
//! The index has its own lock, never held together with a shard's.
//!
//! Levels a live texture holds and its slot gave up are the second kind of
//! entry ([`super::given_up`]): one list by age, under one bound.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Mutex, MutexGuard};

use enginehook_telemetry::{count, counters};

use super::{Backend, Key, Plan, QueueUse, Refusal, ResourceBook};

counters! {
    // Entries the engine dropped that stayed (units: bytes).
    pub RETAINED_KEPT = "retained/kept-bytes";
    // Entries handed to a new ask of their content (units: bytes).
    pub RETAINED_REUSED = "retained/reused-bytes";
    // Asks that found their content too short, and released it.
    pub RETAINED_SHORT = "retained/short";
    // Entries that left for the bound (units: bytes).
    pub RETAINED_PUSHED_OUT = "retained/pushed-out-bytes";
}

/// What an entry holds, named by where its bytes come from (never by the
/// bytes): two entries of one name hold the same content.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Content(pub u128);

#[derive(Clone, Copy)]
struct Kept {
    key: Key,
    bytes: u64,
    /// Its place in [`Index::order`].
    at: u64,
}

/// An entry of the age list.
#[derive(Clone, Copy)]
pub(super) enum Aged {
    Dropped(Content),
    /// The texture that holds the levels.
    GivenUp(Key),
}

/// What one step of [`ResourceBook::bound_retained`] did.
enum Step {
    /// Its entry: the caller's to release.
    Release(Kept),
    /// A texture chosen to be made shorter, or one that waits for that.
    Shrink,
    /// The bound holds, or nothing is left to go.
    Done,
}

/// The walk of [`ResourceBook::bound_retained`], oldest first.
#[derive(Default)]
struct Walk {
    /// The next age to look at.
    next: u64,
    /// Bytes of the passed entries that wait for room: they go too.
    waiting: u64,
}

#[derive(Default)]
pub(super) struct Index {
    kept: HashMap<Content, Kept>,
    /// Oldest first.
    pub(super) order: BTreeMap<u64, Aged>,
    next: u64,
    bytes: u64,
    /// The levels live textures hold for nobody.
    pub(super) given: super::given_up::Given,
}

impl Index {
    /// Files `entry` as the newest; answers its place.
    pub(super) fn age(&mut self, entry: Aged) -> u64 {
        let at = self.next;
        self.next += 1;
        self.order.insert(at, entry);
        at
    }

    fn insert(&mut self, content: Content, key: Key, bytes: u64) {
        let at = self.age(Aged::Dropped(content));
        self.kept.insert(content, Kept { key, bytes, at });
        self.bytes += bytes;
    }

    fn remove(&mut self, content: Content) -> Option<Kept> {
        let kept = self.kept.remove(&content)?;
        self.order.remove(&kept.at);
        self.bytes -= kept.bytes;
        Some(kept)
    }

    /// The next entry past `bound`, oldest first, whichever kind it is.
    fn step(&mut self, bound: u64, walk: &mut Walk) -> Step {
        if (self.bytes + self.given.listed).saturating_sub(walk.waiting) <= bound {
            return Step::Done;
        }
        let Some((&at, &entry)) = self.order.range(walk.next..).next() else { return Step::Done };
        walk.next = at + 1;
        match entry {
            Aged::Dropped(content) => self.remove(content).map_or(Step::Done, Step::Release),
            Aged::GivenUp(key) => {
                let (bytes, chosen) = self.given.choose(key, walk.waiting != 0);
                if chosen {
                    self.order.remove(&at);
                } else {
                    walk.waiting += bytes;
                }
                Step::Shrink
            }
        }
    }
}

/// The index of one book.
#[derive(Default)]
pub(super) struct Retained {
    index: Mutex<Index>,
    /// Bytes retained at most; 0 until [`ResourceBook::bound_retained`].
    bound: AtomicU64,
    /// [`Index::bytes`], read without the lock.
    bytes: AtomicU64,
    /// The bytes of [`Index::given`], read without the lock.
    pub(super) given_bytes: AtomicU64,
    /// Shorter textures waiting for their exchange, read without the lock.
    pub(super) made: AtomicUsize,
}

impl Retained {
    /// Every change is whole before a panic could leave it.
    pub(super) fn lock(&self) -> MutexGuard<'_, Index> {
        self.index.lock().unwrap_or_else(|p| p.into_inner())
    }
}

impl<B: Backend> ResourceBook<B> {
    /// The engine released `key`, `bytes` of `content` nobody writes any
    /// more: it stays for the next ask, or is released when it is larger than
    /// the bound. Of two entries of one content the larger stays. Answers
    /// whether `key` stayed; it is the index's from now on either way.
    pub fn retain(&self, key: Key, content: Content, bytes: u64) -> Result<bool, Refusal> {
        // Live, or refused before anything changes.
        self.with(key, |_, _| ())?;
        let out = if bytes > self.retained.bound.load(Relaxed) {
            Some(key)
        } else {
            let mut index = self.retained.lock();
            let earlier = index.remove(content);
            let (stays, goes) = match earlier {
                Some(e) if e.bytes > bytes => ((e.key, e.bytes), Some(key)),
                other => ((key, bytes), other.map(|e| e.key)),
            };
            index.insert(content, stays.0, stays.1);
            self.retained.bytes.store(index.bytes, Relaxed);
            goes
        };
        if let Some(goes) = out {
            self.release(goes, QueueUse::NONE)?;
        }
        let stayed = out != Some(key);
        if stayed {
            count!(RETAINED_KEPT, bytes);
        }
        Ok(stayed)
    }

    /// The entry holding `content`, when `fits` accepts it: the caller's from
    /// now on. One that does not fit is released: the caller makes a better one.
    pub fn reuse(&self, content: Content, fits: impl FnOnce(&B::Host, &Plan) -> bool) -> Result<Option<Key>, Refusal> {
        let taken = {
            let mut index = self.retained.lock();
            let taken = index.remove(content);
            self.retained.bytes.store(index.bytes, Relaxed);
            taken
        };
        let Some(kept) = taken else { return Ok(None) };
        if self.with(kept.key, fits)? {
            count!(RETAINED_REUSED, kept.bytes);
            return Ok(Some(kept.key));
        }
        count!(RETAINED_SHORT);
        self.release(kept.key, QueueUse::NONE)?;
        Ok(None)
    }

    /// Sets the most bytes held for nobody and lets go of the oldest past
    /// them: dropped content is released, a texture with given-up levels is
    /// chosen to be made shorter ([`Self::next_shrink`]). One that has to wait
    /// for room counts as gone, so no younger content goes in its place.
    /// Answers how much dropped content went. Called off the engine's threads.
    pub fn bound_retained(&self, bound: u64) -> Result<usize, Refusal> {
        self.retained.bound.store(bound, Relaxed);
        let mut gone = 0;
        let mut walk = Walk::default();
        loop {
            // One at a time: an ask waits for one map change, not for a sweep.
            let step = {
                let mut index = self.retained.lock();
                let step = index.step(bound, &mut walk);
                self.retained.bytes.store(index.bytes, Relaxed);
                step
            };
            match step {
                Step::Release(kept) => {
                    count!(RETAINED_PUSHED_OUT, kept.bytes);
                    self.release(kept.key, QueueUse::NONE)?;
                    gone += 1;
                }
                Step::Shrink => {}
                Step::Done => return Ok(gone),
            }
        }
    }

    /// Bytes retained now (no lock).
    pub fn retained_bytes(&self) -> u64 {
        self.retained.bytes.load(Relaxed)
    }

    /// Entries retained now.
    pub fn retained_len(&self) -> usize {
        self.retained.lock().kept.len()
    }
}
