//! Levels a live texture holds and its slot gave up.
//!
//! The texture stays its slot's: only the bytes of its largest levels are
//! held for nobody, until the slot wants them again. They stand in the one age
//! list of the retained index beside dropped content. Past the bound the
//! oldest are chosen ([`ResourceBook::bound_retained`]); a worker makes the
//! shorter texture ([`ResourceBook::next_shrink`], [`ResourceBook::shrunk`]),
//! and the slot's own thread exchanges the two ([`ResourceBook::made_shrinks`],
//! [`ResourceBook::take_made`]). Whoever changes the slot takes the entry out
//! first ([`ResourceBook::take_back`]) and by that ends the shrink wherever it is.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::Ordering::Relaxed;

use enginehook_contract::plan::TexturePlan;
use enginehook_telemetry::{count, counters};

use super::retained::{Aged, Index, Retained};
use super::{Backend, Key, ResourceBook};
use crate::budget::SHRINK_IN_FLIGHT;

counters! {
    // Textures chosen to be made shorter (units: bytes they give back).
    pub GIVEN_UP_CHOSEN = "given-up/chosen-bytes";
    // Textures past the bound that found the room for replacements taken.
    pub GIVEN_UP_WAITED = "given-up/waited-for-room";
}

/// A lowering, as the adapter filed it. The index reads `bytes` and `leaves`;
/// the rest is what the shrink needs, so that nobody reads the engine for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GivenUp {
    /// The slot's index, its texture record, and its page record's address
    /// (never read: it names the page's lock).
    pub slot: u16,
    pub record: usize,
    pub page: usize,
    /// The texture the record names.
    pub raw: usize,
    /// The slot's whole chain, the mip its texture starts at, the one a
    /// shorter texture would start at, and the first the slot names.
    pub plan: TexturePlan,
    pub from: u32,
    pub top: u32,
    pub want: u32,
    /// The slot's residency states: state `s` names the mips from `streams - s`.
    pub streams: u32,
    /// Bytes given back when it is made shorter, and bytes the shorter one takes.
    pub bytes: u64,
    pub leaves: u64,
}

/// The shorter texture: its key and raw pointer (the engine's reference).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Replacement {
    pub key: Key,
    pub raw: usize,
}

/// One shrink on its way. Good only while the entry it came from stands: a
/// texture filed again is another one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Shrink {
    pub key: Key,
    pub up: GivenUp,
    at: u64,
}

/// How far an entry had come when it was taken out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Taken {
    /// Nobody had touched it.
    Listed,
    /// Chosen; its worker finds the entry gone.
    Started,
    /// The shorter texture is there: the caller's, to give back.
    Made(Replacement),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Phase {
    Listed,
    Chosen,
    Making,
    Made(Replacement),
}

#[derive(Clone, Copy)]
struct Entry {
    up: GivenUp,
    /// Its age, and what tells it from a later entry of the same texture.
    at: u64,
    phase: Phase,
}

/// The given-up part of the retained index.
#[derive(Default)]
pub(super) struct Given {
    textures: HashMap<Key, Entry>,
    /// Bytes of all entries, and of those nobody has chosen yet.
    bytes: u64,
    pub(super) listed: u64,
    /// Bytes of the replacements chosen, being made or waiting for their
    /// exchange.
    in_flight: u64,
    /// Oldest first.
    chosen: BTreeMap<u64, Key>,
    made: BTreeMap<u64, Key>,
}

impl Given {
    /// The live entry `shrink` came from.
    fn entry(&mut self, shrink: &Shrink) -> Option<&mut Entry> {
        self.textures.get_mut(&shrink.key).filter(|e| e.at == shrink.at)
    }

    /// Whether another replacement of `leaves` bytes may be made now: one
    /// larger than the whole room goes alone.
    fn has_room(&self, leaves: u64) -> bool {
        self.in_flight == 0 || self.in_flight + leaves <= SHRINK_IN_FLIGHT
    }

    /// What [`ResourceBook::bound_retained`] does with the entry of `key`:
    /// chooses it, unless it has to wait for room (`waiting`: an older one does).
    /// Answers the bytes on their way out and whether it was chosen.
    pub(super) fn choose(&mut self, key: Key, waiting: bool) -> (u64, bool) {
        let Some(leaves) = self.textures.get(&key).map(|e| e.up.leaves) else { return (0, false) };
        let room = !waiting && self.has_room(leaves);
        let e = self.textures.get_mut(&key).expect("just seen");
        if !room {
            count!(GIVEN_UP_WAITED);
            return (e.up.bytes, false);
        }
        e.phase = Phase::Chosen;
        self.listed -= e.up.bytes;
        self.in_flight += leaves;
        self.chosen.insert(e.at, key);
        count!(GIVEN_UP_CHOSEN, e.up.bytes);
        (e.up.bytes, true)
    }
}

impl Index {
    fn file(&mut self, key: Key, up: GivenUp) {
        let at = self.age(Aged::GivenUp(key));
        self.given.bytes += up.bytes;
        self.given.listed += up.bytes;
        self.given.textures.insert(key, Entry { up, at, phase: Phase::Listed });
    }

    fn take(&mut self, key: Key) -> Option<Taken> {
        let e = self.given.textures.remove(&key)?;
        self.given.bytes -= e.up.bytes;
        Some(match e.phase {
            Phase::Listed => {
                self.order.remove(&e.at);
                self.given.listed -= e.up.bytes;
                Taken::Listed
            }
            Phase::Chosen => {
                self.given.chosen.remove(&e.at);
                self.given.in_flight -= e.up.leaves;
                Taken::Started
            }
            // Its worker still holds the replacement: `shrunk` counts it out.
            Phase::Making => Taken::Started,
            Phase::Made(new) => {
                self.given.made.remove(&e.at);
                self.given.in_flight -= e.up.leaves;
                Taken::Made(new)
            }
        })
    }
}

impl Retained {
    /// The figures read without the lock.
    fn publish(&self, index: &Index) {
        self.given_bytes.store(index.given.bytes, Relaxed);
        self.made.store(index.given.made.len(), Relaxed);
    }
}

impl<B: Backend> ResourceBook<B> {
    /// The slot of `key` gave up levels, from now on. Answers the entry this
    /// one takes the place of.
    pub fn give_up(&self, key: Key, up: GivenUp) -> Option<Taken> {
        let mut index = self.retained.lock();
        let earlier = index.take(key);
        index.file(key, up);
        self.retained.publish(&index);
        earlier
    }

    /// Nothing of `key` is given up any more: its slot wants levels again, or
    /// lets go of the texture. Ends a shrink on its way.
    pub fn take_back(&self, key: Key) -> Option<Taken> {
        let mut index = self.retained.lock();
        let taken = index.take(key);
        self.retained.publish(&index);
        taken
    }

    /// Whether a chosen texture waits for a worker.
    pub fn shrinks_waiting(&self) -> bool {
        !self.retained.lock().given.chosen.is_empty()
    }

    /// The oldest chosen texture, now the caller's to make shorter.
    pub fn next_shrink(&self) -> Option<Shrink> {
        let mut index = self.retained.lock();
        let (at, key) = index.given.chosen.pop_first()?;
        let e = index.given.textures.get_mut(&key).expect("a chosen entry stands");
        e.phase = Phase::Making;
        Some(Shrink { key, up: e.up, at })
    }

    /// The end of [`Self::next_shrink`]: the shorter texture, or `None` when
    /// the texture went away meanwhile. False: the slot changed, and `new` is
    /// the caller's to give back.
    pub fn shrunk(&self, shrink: &Shrink, new: Option<Replacement>) -> bool {
        let mut index = self.retained.lock();
        let given = &mut index.given;
        let stands = given.entry(shrink).is_some();
        if let (true, Some(new)) = (stands, new) {
            given.entry(shrink).expect("just seen").phase = Phase::Made(new);
            given.made.insert(shrink.at, shrink.key);
        } else {
            given.in_flight -= shrink.up.leaves;
            if stands {
                index.take(shrink.key);
            }
        }
        self.retained.publish(&index);
        stands && new.is_some()
    }

    /// Shorter textures waiting for their exchange (no lock).
    pub fn made_len(&self) -> usize {
        self.retained.made.load(Relaxed)
    }

    /// The oldest `most` of them. They stay entries until [`Self::take_made`].
    pub fn made_shrinks(&self, most: usize) -> Vec<(Shrink, Replacement)> {
        let index = self.retained.lock();
        let given = &index.given;
        let of = |(&at, &key): (&u64, &Key)| match given.textures.get(&key) {
            Some(Entry { up, phase: Phase::Made(new), .. }) => Some((Shrink { key, up: *up, at }, *new)),
            _ => None,
        };
        given.made.iter().filter_map(of).take(most).collect()
    }

    /// Ends the entry of `shrink`; the replacement is the caller's from now on.
    /// False: somebody took it out before.
    pub fn take_made(&self, shrink: &Shrink) -> bool {
        let mut index = self.retained.lock();
        let stands = index.given.entry(shrink).is_some();
        if stands {
            index.take(shrink.key);
        }
        self.retained.publish(&index);
        stands
    }

    /// Bytes of given-up levels held now (no lock).
    pub fn given_up_bytes(&self) -> u64 {
        self.retained.given_bytes.load(Relaxed)
    }

    /// Textures holding given-up levels now, and the bytes of the
    /// replacements on their way.
    pub fn given_up_len(&self) -> (usize, u64) {
        let index = self.retained.lock();
        (index.given.textures.len(), index.given.in_flight)
    }
}
