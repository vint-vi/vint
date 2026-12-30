//! The title's next group, submitted together with the one in front of it.
//!
//! The title's submit thread takes groups of lists from a ring, one
//! `ExecuteCommandLists2X` each. A group of a few microseconds leaves the
//! card idle behind it. When such a
//! group already stands in the ring as the very next thing the thread will
//! submit, its lists go into the plan of the group before it, as if the title
//! had sent both in one call. The title's own call for them comes right
//! after and finds them submitted ([`Ahead::claim`]).
//!
//! Nothing is held back: what is not in the ring yet is not waited for, and
//! no work, signal or wait of the title comes later than without this.

use std::sync::{Mutex, OnceLock, PoisonError};

use enginehook_telemetry::{count, counters};

use super::submission::{self, each_unit, named, Submitted, Targets, MIN_OVERLAP_WORK, SUBMIT_LISTS, SUBMIT_UNITS};
use crate::console::list::ListKind;
use crate::error::Result;
use crate::object::This;

/// The most lists of a group taken along; a longer one is not a short one.
pub const AHEAD_LISTS: usize = 4;

/// The title's call names some of the lists taken along, not all, or in
/// another order.
pub const DIFFERS: &str = "group-ahead-differs";
/// A group was taken along while the one before it was still to be claimed.
pub const UNCLAIMED: &str = "group-ahead-unclaimed";
/// A second reader of the title's ring.
pub const LOOK_BOUND: &str = "group-ahead-bound";

counters! {
    // Groups submitted with the group before them, and the title's own calls
    // that found theirs submitted: the two are equal but for the last frame.
    pub TAKEN = "console/group-ahead-taken";
    pub CLAIMED = "console/group-ahead-claimed";
    // Direct groups whose next group was not taken: none was in the ring;
    // the call was not the last one of its packet; the next packet is not a
    // plain group of the direct queue; it is not a short one, or it waits.
    pub NONE_READY = "console/group-ahead-none";
    pub NOT_LAST = "console/group-ahead-not-last";
    pub OTHER = "console/group-ahead-other";
    pub NOT_SHORT = "console/group-ahead-not-short";
    // A short group left out because D3D12 needs the end of an execute
    // between the two ([`bounded`]).
    pub BOUNDARY = "console/group-ahead-boundary";
}

/// The lists of the title's next group, in its order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NextGroup {
    lists: [This; AHEAD_LISTS],
    count: usize,
}

impl NextGroup {
    /// `None`: no list, or more than [`AHEAD_LISTS`].
    pub fn new(lists: &[This]) -> Option<Self> {
        let mut all = [std::ptr::null(); AHEAD_LISTS];
        all.get_mut(..lists.len())?.copy_from_slice(lists);
        (!lists.is_empty()).then_some(Self { lists: all, count: lists.len() })
    }

    pub fn lists(&self) -> &[This] {
        &self.lists[..self.count]
    }
}

/// What stands in the title's ring behind the group being submitted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// The very next call of the submit thread on this queue is this group.
    Next(NextGroup),
    /// No packet is there yet.
    None,
    /// The packet being submitted has more to do after this call.
    NotLast,
    /// The next packet is for another queue, no plain group, or a long one.
    Other,
}

/// Reads the title's ring for `queue`, whose submit thread is in the call
/// that submits the lists.
pub type LookAhead = fn(queue: This, lists: &[This]) -> Look;

static LOOK: OnceLock<LookAhead> = OnceLock::new();

/// Binds the reader of the title's ring; once, before the title starts.
pub fn bind_look_ahead(look: LookAhead) -> std::result::Result<(), &'static str> {
    LOOK.set(look).map_err(|_| LOOK_BOUND)
}

/// The bound reader's answer; without one nothing is ever ready.
pub(super) fn look(queue: This, lists: &[This]) -> Look {
    LOOK.get().map_or(Look::None, |look| look(queue, lists))
}

/// The group taken along and not claimed yet, and the value it was submitted
/// at. One per console queue.
#[derive(Default)]
pub(super) struct Ahead(Mutex<Option<(Submission, u64)>>);

/// The list addresses of a taken group, for comparison only.
struct Submission([usize; AHEAD_LISTS], usize);

impl Ahead {
    /// The value `entries` were submitted at with the group before them;
    /// `None` for a group nobody took along.
    pub(super) fn claim(&self, entries: &[This]) -> Result<Option<u64>> {
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let Some((Submission(lists, count), value)) = held.as_ref() else {
            return Ok(None);
        };
        let taken = &lists[..*count];
        if !entries.iter().any(|entry| taken.contains(&(*entry as usize))) {
            return Ok(None);
        }
        if !entries.iter().map(|entry| *entry as usize).eq(taken.iter().copied()) {
            return Err(named(DIFFERS));
        }
        let value = *value;
        *held = None;
        count!(CLAIMED);
        Ok(Some(value))
    }

    /// Adds the next group's lists to `targets`, the lists of `entries`, when
    /// it is there and short. What makes a list one that cannot be submitted
    /// is left for the title's own call, which names it.
    pub(super) fn take(&self, look: Look, entries: &[This], targets: &mut Targets) -> Option<NextGroup> {
        let group = match look {
            Look::Next(group) => group,
            Look::None => {
                count!(NONE_READY);
                return None;
            }
            Look::NotLast => {
                count!(NOT_LAST);
                return None;
            }
            Look::Other => {
                count!(OTHER);
                return None;
            }
        };
        let lists = group.lists();
        let room = entries.len() + lists.len() <= SUBMIT_LISTS;
        if !room || lists.iter().any(|list| entries.contains(list)) {
            count!(OTHER);
            return None;
        }
        let Ok(mut next) = submission::targets(lists, ListKind::Direct) else {
            count!(OTHER);
            return None;
        };
        let parts = |lists: &[&'static mut dyn Submitted]| lists.iter().map(|list| list.parts()).sum::<usize>();
        if !joins(next.as_mut()) || parts(targets.as_mut()) + parts(next.as_mut()) > SUBMIT_UNITS {
            count!(NOT_SHORT);
            return None;
        }
        if bounded(targets.as_mut(), next.as_mut()) {
            count!(BOUNDARY);
            return None;
        }
        targets.append(next);
        Some(group)
    }

    /// `group` was submitted at `value`, with the group before it.
    pub(super) fn keep(&self, group: NextGroup, value: u64) -> Result<()> {
        let mut held = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if held.is_some() {
            return Err(named(UNCLAIMED));
        }
        *held = Some((Submission(group.lists.map(|list| list as usize), group.count), value));
        count!(TAKEN);
        Ok(())
    }
}

/// Whether D3D12 needs the end of an execute between `front` and `next`: a
/// barrier with `SYNC_NONE` before allows its resource no earlier use in the
/// same `ExecuteCommandLists`, one with `SYNC_NONE` after no later use. The
/// lists know that they hold one, not who else uses the resource, so either
/// kind keeps the groups apart.
fn bounded(front: &[&'static mut dyn Submitted], next: &[&'static mut dyn Submitted]) -> bool {
    next.iter().any(|list| list.unsynced()[0]) || front.iter().any(|list| list.unsynced()[1])
}

/// Whether the group `lists` is one that would leave the card idle behind it
/// and may go with the group in front: ready pool lists that execute
/// something, hold less than [`MIN_OVERLAP_WORK`] and wait for nothing.
/// Without a wait no cut is made in front of them for one, and nothing of
/// the group before waits for longer because of them.
pub(super) fn joins(lists: &[&mut dyn Submitted]) -> bool {
    let fit = |list: &dyn Submitted| {
        !list.faulted() && !list.sealed() && list.submitted_value() == 0 && !list.update_waits() && list.ready().is_ok()
    };
    if !lists.iter().all(|list| fit(&**list)) {
        return false;
    }
    let (mut work, mut commands, mut waits) = (0u32, false, false);
    let read = each_unit(lists, 0..SUBMIT_UNITS, &mut |_, list, part| {
        work = work.saturating_add(list.work(part));
        commands |= list.has_commands(part);
        list.read_labels(part, &mut |sync| {
            waits |= sync.waits_any();
            Ok(())
        })
        .map_err(named)
    });
    read.is_ok() && commands && !waits && work < MIN_OVERLAP_WORK
}

#[cfg(test)]
mod tests;
