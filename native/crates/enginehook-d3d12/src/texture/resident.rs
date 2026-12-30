//! What a streamed texture holds: which mips a producer (an upload or a stored
//! load) wrote, on whose proof, of which asset, and the texture it takes over
//! from. Lives in the host texture, the one owner, and is dropped with it.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock, PoisonError};

use enginehook_contract::proof::Proof;
use enginehook_core::resources::{Content, Key};

/// The mips a producer wrote, every array slice of each, with the proof of
/// their own producers alone: a mip that stands does not wait for one still on
/// its way beside it. A mip is marked only after its producer's proof is known,
/// so a mip found here is complete once [`Resident::covers`]' proof is reached.
/// Only streamed textures have marks: they are made at the first one.
/// With them goes the name of the asset the mips are from ([`Content`]).
#[derive(Default)]
pub struct Resident {
    marks: OnceLock<Box<Marks>>,
}

#[derive(Default)]
struct Marks {
    held: Mutex<Held>,
    content: OnceLock<Content>,
    /// Another texture holds everything this one does.
    superseded: AtomicBool,
}

#[derive(Default)]
struct Held {
    /// Mips written together, and by whom. No mip is in two of them.
    parts: Vec<(u32, Proof)>,
    /// [`Resident::take_over`].
    before: Option<Key>,
}

impl Marks {
    fn held(&self) -> MutexGuard<'_, Held> {
        // Every change is whole before a panic could leave it.
        self.held.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl Resident {
    /// The mask of mips `first..first + count` (mips past 31 never mark).
    pub fn mask(first: u32, count: u32) -> u32 {
        if first >= 32 || count == 0 {
            return 0;
        }
        let end = first.saturating_add(count).min(32);
        let high = if end == 32 { u32::MAX } else { (1u32 << end) - 1 };
        high & !((1u32 << first) - 1)
    }

    fn marks(&self) -> &Marks {
        self.marks.get_or_init(Box::default)
    }

    /// Producers proven by `proof` wrote `mask` (every slice). A mip written
    /// before keeps its first producers too.
    pub fn mark(&self, mask: u32, proof: Proof) {
        let mut held = self.marks().held();
        let mut new = mask;
        let mut again = Vec::new();
        for (mips, by) in &mut held.parts {
            let twice = *mips & mask;
            if twice != 0 {
                *mips &= !twice;
                new &= !twice;
                again.push((twice, by.and(proof)));
            }
        }
        held.parts.retain(|&(mips, _)| mips != 0);
        held.parts.append(&mut again);
        if new != 0 {
            // Two at most, as a rule: what was copied in and what was loaded.
            held.parts.reserve_exact(1);
            held.parts.push((new, proof));
        }
    }

    /// The proof that completes `mask` when every mip of it is resident: that
    /// of the producers of these mips.
    pub fn covers(&self, mask: u32) -> Option<Proof> {
        let held = self.marks.get()?.held();
        let (mips, proof) = held
            .parts
            .iter()
            .filter(|(mips, _)| mips & mask != 0)
            .fold((0, Proof::NONE), |(all, proof), &(mips, by)| (all | mips, proof.and(by)));
        (mask != 0 && mips & mask == mask).then_some(proof)
    }

    /// Published in a slot in place of the texture `before` (`None`: the slot
    /// held none), which lives until this is told `None`.
    pub fn take_over(&self, before: Option<Key>) {
        self.marks().held().before = before;
    }

    /// The texture this one takes over from, while the slot still has both.
    pub fn before(&self) -> Option<Key> {
        self.marks.get()?.held().before
    }

    /// The mips are those of the asset `content`. A second, different name
    /// leaves the texture without one: it holds no single asset.
    pub fn name(&self, content: Content) {
        if *self.marks().content.get_or_init(|| content) != content {
            self.supersede();
        }
    }

    /// Nobody needs this texture's content any more: another holds it.
    pub fn supersede(&self) {
        if let Some(marks) = self.marks.get() {
            marks.superseded.store(true, Ordering::Release);
        }
    }

    /// The asset whose mips it holds, when it is worth keeping.
    pub fn content(&self) -> Option<Content> {
        let marks = self.marks.get()?;
        if marks.superseded.load(Ordering::Acquire) || marks.held().parts.is_empty() {
            return None;
        }
        marks.content.get().copied()
    }
}

#[cfg(test)]
mod tests {
    use enginehook_contract::plan::LoadLane;

    use super::*;

    fn load(value: u64) -> Proof {
        Proof::load(LoadLane::Textures, value)
    }

    /// The levels a slot already shows do not wait for the ones a later raise
    /// is still loading beside them.
    #[test]
    fn a_mip_waits_for_its_own_producers_alone() {
        let r = Resident::default();
        r.mark(Resident::mask(4, 5), Proof::copy(3));
        r.mark(Resident::mask(2, 2), load(9));
        assert_eq!(r.covers(Resident::mask(4, 5)), Some(Proof::copy(3)));
        assert_eq!(r.covers(Resident::mask(8, 1)), Some(Proof::copy(3)));
        assert_eq!(r.covers(Resident::mask(2, 1)), Some(load(9)));
        assert_eq!(r.covers(Resident::mask(3, 2)), Some(load(9).and(Proof::copy(3))), "across the two");
        assert_eq!(r.covers(Resident::mask(1, 2)), None);
        assert_eq!(r.covers(0), None);
    }

    #[test]
    fn a_mip_written_again_waits_for_both_and_its_neighbours_do_not() {
        let r = Resident::default();
        r.mark(Resident::mask(0, 4), load(1));
        r.mark(Resident::mask(3, 2), load(5).and(Proof::copy(2)));
        assert_eq!(r.covers(Resident::mask(0, 3)), Some(load(1)));
        assert_eq!(r.covers(Resident::mask(3, 1)), Some(load(5).and(Proof::copy(2))));
        assert_eq!(r.covers(Resident::mask(4, 1)), Some(load(5).and(Proof::copy(2))));
        r.mark(Resident::mask(0, 5), load(7));
        assert_eq!(r.covers(Resident::mask(0, 5)), Some(load(7).and(Proof::copy(2))));
        assert!(r.marks().held().parts.len() <= 32);
    }

    #[test]
    fn a_texture_nobody_wrote_holds_no_content() {
        let r = Resident::default();
        r.name(Content(7));
        assert_eq!(r.content(), None);
        r.mark(1, load(1));
        assert_eq!(r.content(), Some(Content(7)));
        r.supersede();
        assert_eq!(r.content(), None);
    }

    #[test]
    fn it_names_the_texture_it_takes_over_from_until_told() {
        let r = Resident::default();
        assert_eq!(r.before(), None);
        let old = Key { index: 0, generation: 3 };
        r.take_over(Some(old));
        assert_eq!(r.before(), Some(old));
        r.take_over(None);
        assert_eq!(r.before(), None);
    }
}
