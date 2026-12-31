//! What proves a piece of content written: the uploads of each route and the
//! loads of each DirectStorage queue it is made of, nothing else. The
//! title's status waits exactly this, and the book retires a resource by it:
//! no producer's value is compared with another's clock.

use std::fmt;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::plan::LoadLane;

/// Set in the value of an upload that ran on the direct route. The two routes
/// of the uploader count the same values, each on a fence of its own, so a
/// value says which of the two proves it. Such values are kept, tested for 0
/// and compared with those of the same route only.
pub const DIRECT_ROUTE: u64 = 1 << 63;

/// The producers of a piece of content, each at the value that proves it
/// (0: that producer wrote nothing of it).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Proof {
    /// The value of the copy route whose records must have run.
    pub copy: u64,
    /// The value of the direct route whose records must have run, without
    /// [`DIRECT_ROUTE`].
    pub direct: u64,
    /// At each lane's index, the value of its queue that must be proven.
    pub loads: [u64; LoadLane::COUNT],
}

impl Proof {
    /// Nothing to wait for.
    pub const NONE: Proof = Proof { copy: 0, direct: 0, loads: [0; LoadLane::COUNT] };

    /// The records of the copy route at `value`.
    pub fn copy(value: u64) -> Proof {
        Proof { copy: value, ..Proof::NONE }
    }

    /// The upload `value` as its record answered it, on whichever route
    /// ([`DIRECT_ROUTE`]).
    pub fn upload(value: u64) -> Proof {
        if value & DIRECT_ROUTE == 0 {
            Proof::copy(value)
        } else {
            Proof { direct: value & !DIRECT_ROUTE, ..Proof::NONE }
        }
    }

    /// The load at `value` of the queue `lane`.
    pub fn load(lane: LoadLane, value: u64) -> Proof {
        let mut proof = Proof::NONE;
        proof.loads[lane.index()] = value;
        proof
    }

    pub fn is_none(&self) -> bool {
        *self == Proof::NONE
    }

    /// The proof of both: every producer at its newer value.
    #[must_use]
    pub fn and(self, other: Proof) -> Proof {
        let mut loads = self.loads;
        for (at, value) in loads.iter_mut().zip(other.loads) {
            *at = (*at).max(value);
        }
        Proof { copy: self.copy.max(other.copy), direct: self.direct.max(other.direct), loads }
    }

    /// Whether producers that reached `self` have proven `other`.
    pub fn covers(&self, other: &Proof) -> bool {
        self.copy >= other.copy && self.direct >= other.direct && self.loads.iter().zip(other.loads).all(|(done, value)| *done >= value)
    }
}

impl fmt::Display for Proof {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "copy {}, direct {}", self.copy, self.direct)?;
        for lane in LoadLane::ALL {
            if lane == LoadLane::TextureBc && self.loads[lane.index()] == 0 {
                continue;
            }
            write!(f, ", {} {}", lane.name(), self.loads[lane.index()])?;
        }
        Ok(())
    }
}

/// A [`Proof`] read and written by several threads, field by field: a reader
/// sees every field a writer stored before the flag that led it here.
#[derive(Default)]
pub struct ProofCell {
    copy: AtomicU64,
    direct: AtomicU64,
    loads: [AtomicU64; LoadLane::COUNT],
}

impl ProofCell {
    pub fn read(&self) -> Proof {
        Proof {
            copy: self.copy.load(Ordering::Acquire),
            direct: self.direct.load(Ordering::Acquire),
            loads: self.loads.each_ref().map(|v| v.load(Ordering::Acquire)),
        }
    }

    /// Replaces the proof (one writer).
    pub fn write(&self, proof: Proof) {
        self.copy.store(proof.copy, Ordering::Release);
        self.direct.store(proof.direct, Ordering::Release);
        for (at, value) in self.loads.iter().zip(proof.loads) {
            at.store(value, Ordering::Release);
        }
    }

    /// Adds `proof` ([`Proof::and`]).
    pub fn raise(&self, proof: Proof) {
        self.copy.fetch_max(proof.copy, Ordering::AcqRel);
        self.direct.fetch_max(proof.direct, Ordering::AcqRel);
        for (at, value) in self.loads.iter().zip(proof.loads) {
            at.fetch_max(value, Ordering::AcqRel);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_proof_names_only_the_producers_of_its_content() {
        let texture = Proof::load(LoadLane::Textures, 7);
        let done = Proof { loads: [7, 0, 0], ..Proof::NONE };
        assert!(done.covers(&texture), "neither the copies nor the buffers are asked");
        assert!(!done.covers(&Proof::load(LoadLane::Buffers, 1)));
        // VINT, 2026-12-31. A BC unit can still be outstanding when the
        // zlib queue has passed a much higher value.
        let bc = Proof::load(LoadLane::TextureBc, 1);
        assert!(!done.covers(&bc));
        assert!(done.and(bc).covers(&texture.and(bc)));
        assert!(!done.covers(&texture.and(Proof::copy(3))));
        assert!(Proof::NONE.covers(&Proof::NONE) && Proof::NONE.is_none() && !texture.is_none());
    }

    #[test]
    fn two_proofs_together_take_the_newer_value_of_each_producer() {
        let a = Proof { copy: 5, direct: 2, loads: [1, 9, 5] };
        let b = Proof { copy: 4, direct: 6, loads: [3, 2, 4] };
        assert_eq!(a.and(b), Proof { copy: 5, direct: 6, loads: [3, 9, 5] });
        let cell = ProofCell::default();
        cell.raise(a);
        cell.raise(b);
        assert_eq!(cell.read(), a.and(b));
        cell.write(b);
        assert_eq!(cell.read(), b);
        assert_eq!(b.to_string(), "copy 4, direct 6, textures 3, buffers 2, textures-bc 4");
    }

    #[test]
    fn an_upload_is_proven_by_the_clock_of_its_own_route() {
        let (copy, direct) = (Proof::upload(9), Proof::upload(9 | DIRECT_ROUTE));
        assert_eq!((copy, direct), (Proof::copy(9), Proof { direct: 9, ..Proof::NONE }));
        assert!(!Proof::copy(20).covers(&direct) && !direct.covers(&copy), "no route speaks for the other");
        assert!(copy.and(direct).covers(&direct));
        assert!(Proof::upload(0).is_none());
    }
}
