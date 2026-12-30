//! One DirectStorage status slot: a single atomic word and its proof.
//!
//! `IsComplete` / `GetHResult` are polled by title threads while the queue's
//! wave (another thread) lands the reads and a title thread may enqueue the
//! slot again. The slot's whole state lives in one word, so every transition
//! is one compare-exchange on the state the decision was taken on:
//!
//! - bit 63: enqueued and not complete;
//! - bits 47..=62: the enqueue generation (one step per `EnqueueStatus`);
//! - bit 0: landed: its reads are in place and the content waits for the
//!   proof beside the word (clear: the reads have not landed).
//!
//! The wave stores the proof before it sets the landed bit, so a poller that
//! saw the bit reads that proof. A poller that read `(pending, generation,
//! landed)` and saw the proof reached completes the slot only if the word is
//! still the same. A slot enqueued again in between carries the next
//! generation: the exchange fails, whatever mix of two proofs the poller
//! read, and the new request stays pending until its own wave.

use std::sync::atomic::{AtomicU64, Ordering};

use enginehook_contract::proof::{Proof, ProofCell};

const PENDING: u64 = 1 << 63;
const GENERATION_SHIFT: u32 = 47;
const GENERATION: u64 = 0xFFFF << GENERATION_SHIFT;
const LANDED: u64 = 1;

/// What a slot says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Never enqueued, or landed and proven.
    Complete,
    /// Enqueued; its reads have not landed.
    Unlanded,
    /// Landed; the content is complete once this proof is reached.
    Landed(Proof),
}

pub struct SlotWord {
    word: AtomicU64,
    proof: ProofCell,
}

fn next_generation(word: u64) -> u64 {
    (word & GENERATION).wrapping_add(1 << GENERATION_SHIFT) & GENERATION
}

impl SlotWord {
    /// A slot never enqueued: complete.
    pub fn new() -> Self {
        Self { word: AtomicU64::new(0), proof: ProofCell::default() }
    }

    pub fn state(&self) -> State {
        let word = self.word.load(Ordering::Acquire);
        match (word & PENDING != 0, word & LANDED != 0) {
            (false, _) => State::Complete,
            (true, false) => State::Unlanded,
            (true, true) => State::Landed(self.proof.read()),
        }
    }

    /// `EnqueueStatus`: pending, not landed, the next generation.
    pub fn enqueue(&self) {
        self.update(|word| Some(PENDING | next_generation(word)));
    }

    /// The wave: every read before the slot landed and nothing waits for
    /// a proof.
    pub fn complete(&self) {
        self.word.fetch_and(GENERATION, Ordering::AcqRel);
    }

    /// The wave: every read before the slot landed and stored loads before it
    /// are complete once `proof` is reached. A slot that is not pending keeps
    /// its state.
    pub fn complete_after(&self, proof: Proof) {
        if self.word.load(Ordering::Acquire) & PENDING == 0 {
            return;
        }
        // Proof first: a poller that sees the landed bit reads it whole.
        self.proof.write(proof);
        self.update(|word| (word & PENDING != 0).then_some(word | LANDED));
    }

    /// A poll: `true` when the slot is complete. A landed slot completes
    /// here once `reached(proof)`, by one exchange on the word the decision
    /// was read from. `completed_now` runs when this poll is the one that
    /// completed the slot.
    pub fn poll(&self, reached: impl FnOnce(&Proof) -> bool, completed_now: impl FnOnce()) -> bool {
        let word = self.word.load(Ordering::Acquire);
        if word & PENDING == 0 {
            return true;
        }
        if word & LANDED == 0 || !reached(&self.proof.read()) {
            return false;
        }
        self.finish(word, completed_now)
    }

    /// Completes the slot iff its word is still `seen` (pending, that
    /// generation, landed); answers whether the slot is complete now.
    pub(super) fn finish(&self, seen: u64, completed_now: impl FnOnce()) -> bool {
        match self.word.compare_exchange(seen, seen & GENERATION, Ordering::AcqRel, Ordering::Acquire) {
            Ok(_) => {
                completed_now();
                true
            }
            Err(now) => now & PENDING == 0,
        }
    }

    /// Replaces the word by `next(word)` until the exchange holds, or leaves
    /// it when `next` answers `None`.
    fn update(&self, next: impl Fn(u64) -> Option<u64>) {
        let mut word = self.word.load(Ordering::Acquire);
        while let Some(new) = next(word) {
            match self.word.compare_exchange_weak(word, new, Ordering::AcqRel, Ordering::Acquire) {
                Ok(_) => return,
                Err(now) => word = now,
            }
        }
    }

    /// The raw word (a poller's read, for [`Self::finish`]).
    #[cfg(test)]
    pub(super) fn word(&self) -> u64 {
        self.word.load(Ordering::Acquire)
    }
}

impl Default for SlotWord {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
#[path = "tests_status_word.rs"]
mod tests;
