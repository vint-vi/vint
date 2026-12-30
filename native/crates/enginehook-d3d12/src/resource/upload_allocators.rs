//! The command allocators of one uploader lane and [`Engine`]: one that takes the
//! lists of value after value, and a second one to change over to while the
//! card still reads the first.
//!
//! D3D12 lets any number of closed lists share an allocator; only its `Reset`
//! needs every one of them finished. So a value never needs an allocator of
//! its own, and a thread that opens one never waits: with nothing finished it
//! records on where it is.
//!
//! Under the lane's lock; generic over the allocator like the lane itself.

use enginehook_contract::refusal::Refusal;
use enginehook_telemetry::{count, counters};

use super::upload_order::Engine;

counters! {
    // Values that recorded on an allocator whose earlier lists the card had
    // not finished (before: an allocator each).
    pub UPLOAD_ALLOCATOR_SHARED = "upload/allocator-shared";
}

/// Allocators of a lane and engine: one records, the other's lists finish.
pub(super) const ALLOCATORS: usize = 2;
/// Lists on the first allocator before a busy lane makes the second.
const SHARE: u32 = 8;
/// Lists on one allocator without one moment at which the card had finished
/// them: at 100 values a second, over ten minutes of a card that stands still.
pub(super) const MAX_LISTS: u32 = 1 << 16;
/// [`MAX_LISTS`] reached: nothing gives this memory back any more.
pub(super) const ALLOCATOR_BOUND: Refusal = Refusal::new("upload-allocator-bound");

/// Makes and resets the allocators.
pub(super) trait MakeAllocator<A> {
    fn allocator(&self, engine: Engine) -> Result<A, Refusal>;
    /// Every list recorded on `allocator` has finished.
    fn reset(&self, allocator: &A) -> Result<(), Refusal>;
}

struct Slot<A> {
    allocator: A,
    /// Lists opened on it since its reset.
    lists: u32,
    /// Values recorded on it that no submit took yet.
    unsubmitted: u32,
    /// The newest upload value that covers its lists.
    last: u64,
}

impl<A> Slot<A> {
    fn finished(&self, completed: u64) -> bool {
        self.unsubmitted == 0 && self.last <= completed
    }
}

pub(super) struct Allocators<A> {
    slots: [Option<Slot<A>>; ALLOCATORS],
    current: usize,
}

impl<A> Default for Allocators<A> {
    fn default() -> Self {
        Self { slots: [const { None }; ALLOCATORS], current: 0 }
    }
}

impl<A> Allocators<A> {
    /// The allocator (its index) a new value records on; `completed` is what
    /// the upload queue finished. The value holds it until [`Self::taken`].
    pub fn open(&mut self, make: &impl MakeAllocator<A>, engine: Engine, completed: u64) -> Result<usize, Refusal> {
        let (now, other) = (self.current, 1 - self.current);
        let finished = |slot: &Option<Slot<A>>| slot.as_ref().is_some_and(|s| s.finished(completed));
        let at = if finished(&self.slots[now]) {
            now
        } else if finished(&self.slots[other]) {
            other
        } else {
            match &self.slots[now] {
                Some(slot) if self.slots[other].is_some() || slot.lists < SHARE => {
                    count!(UPLOAD_ALLOCATOR_SHARED);
                    self.slots[now].as_mut().expect("matched").unsubmitted += 1;
                    return Ok(now);
                }
                full => {
                    let at = if full.is_some() { other } else { now };
                    self.slots[at] = Some(Slot { allocator: make.allocator(engine)?, lists: 0, unsubmitted: 1, last: 0 });
                    self.current = at;
                    return Ok(at);
                }
            }
        };
        let slot = self.slots[at].as_mut().expect("a finished slot");
        make.reset(&slot.allocator)?;
        (slot.lists, slot.unsubmitted) = (0, 1);
        self.current = at;
        Ok(at)
    }

    /// The allocator at `at`, for one more list; the list before it is closed.
    pub fn list_on(&mut self, at: usize) -> Result<&A, Refusal> {
        let slot = self.slots[at].as_mut().expect("an opened slot");
        if slot.lists >= MAX_LISTS {
            return Err(ALLOCATOR_BOUND);
        }
        slot.lists += 1;
        Ok(&slot.allocator)
    }

    /// The submit of `value` took the lists of a value [`Self::open`]ed at `at`.
    pub fn taken(&mut self, at: usize, value: u64) {
        let slot = self.slots[at].as_mut().expect("an opened slot");
        slot.unsubmitted -= 1;
        slot.last = slot.last.max(value);
    }
}

#[cfg(test)]
#[path = "tests_upload_allocators.rs"]
mod tests;
