//! The uploader's recording lanes:
//! a PC title's per-thread recording context. A lane holds, per upload value
//! and per [`Engine`] (copy or direct queue), the segments (lists)
//! recorded, on the lane's allocators of that engine
//! ([`super::upload_allocators`]); a record
//! holds its lane for that one record only. The submit visits every lane,
//! closes its open list and takes every segment of the submitted value; the
//! lane keeps them, with their scratch, until the upload fence passes the
//! value.
//!
//! Generic over the list and allocator so the bookkeeping is tested on the
//! CPU (`tests_upload_lanes`); the uploader instantiates it with native lists.

use std::collections::VecDeque;

use enginehook_contract::refusal::Refusal;
use enginehook_telemetry::{count, counters};

use super::upload_allocators::{Allocators, MakeAllocator};
use super::upload::{BATCH_BYTES, Scratch};
use super::upload_order::{DIRECT_AFTER_COPY, Engine, ORDER_LATE, Order, Section, Verdict};
#[cfg(test)]
use super::upload_region::Region;

counters! {
    // Records that closed their segment and opened a new one: a resource
    // they name was last recorded on a later-ordered segment of another lane.
    pub UPLOAD_SPLIT = "upload/split";
    // Copy segments that start an `ExecuteCommandLists` call of their own: a
    // resource recorded again at one value, one of the two writing it.
    pub UPLOAD_CUT = "upload/copy-cuts";
    // Records that found their lane holding the previous value's segments
    // (a submit had raised the value and not visited the lane yet).
    pub UPLOAD_PARKED = "upload/parked";
}

/// How many lanes the uploader records on.
pub(super) const LANES: usize = 16;

/// A recording list as a lane holds it.
pub(super) trait LaneList {
    /// What the submit executes (a cloned interface).
    type Handle;
    fn close(&mut self) -> Result<(), Refusal>;
    fn handle(&self) -> Self::Handle;
}

/// Creates (or recycles) what a lane records with, per [`Engine`].
pub(super) trait Make<L, A>: MakeAllocator<A> {
    /// A list of `engine` open on `on`: `spare` (its work completed) reset,
    /// or a new one.
    fn list(&self, engine: Engine, on: &A, spare: Option<L>) -> Result<L, Refusal>;
}

struct Part<L> {
    ticket: u64,
    /// It starts an `ExecuteCommandLists` call of its own (copy only).
    cut: bool,
    list: L,
}

/// One engine's segments of one value.
struct Stream<L> {
    /// Which of the lane's allocators the value records on, once it does.
    allocator: Option<usize>,
    parts: Vec<Part<L>>,
    /// The last part's list is still open.
    open: bool,
}

impl<L> Default for Stream<L> {
    fn default() -> Self {
        Self { allocator: None, parts: Vec::new(), open: false }
    }
}

/// The lane's segments of one upload value, per engine.
struct Work<L> {
    value: u64,
    streams: [Stream<L>; 2],
    keep: Vec<Scratch>,
    staged: u64,
}

struct Retired<L> {
    value: u64,
    /// Per engine.
    lists: [Vec<L>; 2],
    /// Scratch the work wrote, dropped once the fence passed.
    #[allow(dead_code)]
    keep: Vec<Scratch>,
}

pub(super) struct Lane<L, A> {
    /// The values recorded and not taken yet, ascending: the current one
    /// and those a submit or a held record raised the open value past. On the
    /// held lane: a value per record on the CPU.
    work: Vec<Work<L>>,
    retired: VecDeque<Retired<L>>,
    /// Per engine.
    allocators: [Allocators<A>; 2],
    /// Per engine: reset-ready lists.
    spare: [Vec<L>; 2],
    /// What the upload queue had completed when the current value opened.
    completed: u64,
}

impl<L, A> Default for Lane<L, A> {
    fn default() -> Self {
        Self { work: Vec::new(), retired: VecDeque::new(), allocators: Default::default(), spare: [Vec::new(), Vec::new()], completed: 0 }
    }
}

/// Every list a submit takes, per engine, as `(value, ticket, handle, cut)`
/// (`cut`: the list starts an execute call of its own), `value` the one they
/// run at: a submit takes every value recorded up to its own and executes them
/// value by value.
pub(super) type Taken<H> = [Vec<(u64, u64, H, bool)>; 2];

impl<L: LaneList, A> Lane<L, A> {
    /// Returns the lists of the values the upload queue completed; their
    /// scratch drops here.
    fn reap(&mut self, completed: u64) {
        self.completed = self.completed.max(completed);
        while self.retired.front().is_some_and(|r| r.value <= completed) {
            let done = self.retired.pop_front().expect("front checked");
            for (spare, lists) in self.spare.iter_mut().zip(done.lists) {
                spare.extend(lists);
            }
        }
    }

    /// Opens a new segment of `engine` on the current value (its allocator
    /// chosen on first use); `cut`: it starts an execute call of its own.
    fn part(&mut self, make: &impl Make<L, A>, order: &Order, engine: Engine, cut: bool) -> Result<(), Refusal> {
        let e = engine.index();
        let work = self.work.last_mut().expect("a current value");
        let stream = &mut work.streams[e];
        let at = match stream.allocator {
            Some(at) => at,
            None => *stream.allocator.insert(self.allocators[e].open(make, engine, self.completed)?),
        };
        let list = make.list(engine, self.allocators[e].list_on(at)?, self.spare[e].pop())?;
        let ticket = order.ticket();
        if cut {
            count!(UPLOAD_CUT);
            order.cut(work.value, ticket);
        }
        stream.parts.push(Part { ticket, cut, list });
        stream.open = true;
        Ok(())
    }

    fn close_open(stream: &mut Stream<L>) -> Result<(), Refusal> {
        if stream.open {
            stream.open = false;
            stream.parts.last_mut().expect("an open part").list.close()?;
        }
        Ok(())
    }

    fn close_all(work: &mut Work<L>) -> Result<(), Refusal> {
        for stream in &mut work.streams {
            Self::close_open(stream)?;
        }
        Ok(())
    }

    /// The list of `engine` a record at `value` records into (opening the
    /// value's work or a new segment as the record's `section` requires),
    /// with its segment's ticket. `completed` is read only when a value
    /// opens.
    #[allow(clippy::too_many_arguments)]
    pub fn list_for(
        &mut self,
        make: &impl Make<L, A>,
        order: &Order,
        section: &mut Section<'_>,
        value: u64,
        engine: Engine,
        completed: impl FnOnce() -> u64,
    ) -> Result<(&L, u64), Refusal> {
        let e = engine.index();
        match self.work.last().map(|w| w.value) {
            Some(current) if current > value => return Err(ORDER_LATE),
            Some(current) if current == value => {}
            last => {
                self.reap(completed());
                if last.is_some() {
                    // The previous value waits for the submit that raised
                    // the value past it; its lists are complete.
                    count!(UPLOAD_PARKED);
                    Self::close_all(self.work.last_mut().expect("checked"))?;
                }
                self.work.push(Work { value, streams: Default::default(), keep: Vec::new(), staged: 0 });
            }
        }
        if !self.work.last().is_some_and(|w| w.streams[e].open) {
            self.part(make, order, engine, false)?;
        }
        let ticket = self.work.last().and_then(|w| w.streams[e].parts.last()).expect("an open part").ticket;
        let split = match section.check(value, ticket, engine) {
            Verdict::Admit => false,
            Verdict::Late => return Err(ORDER_LATE),
            Verdict::DirectAfterCopy => return Err(DIRECT_AFTER_COPY),
            Verdict::Split => true,
        };
        // The copy queue takes no barrier: what must follow an earlier copy
        // of this value runs in a later execute call.
        let after = if engine == Engine::Copy { section.apart_after(value) } else { None };
        if split || after.is_some_and(|after| !order.cut_between(value, after, ticket)) {
            count!(UPLOAD_SPLIT);
            Self::close_open(&mut self.work.last_mut().expect("current").streams[e])?;
            // The new segment follows every cut made so far.
            let cut = after.is_some_and(|after| !order.cut_between(value, after, u64::MAX));
            self.part(make, order, engine, cut)?;
        }
        let part = self.work.last().and_then(|w| w.streams[e].parts.last()).expect("an open part");
        Ok((&part.list, part.ticket))
    }

    /// Books a finished record on the current value: its staged bytes and
    /// scratch. Answers whether the value's lists on this lane staged
    /// [`BATCH_BYTES`] (the recorder then tries a submit).
    pub fn note(&mut self, bytes: u64, scratch: Option<Scratch>) -> bool {
        let work = self.work.last_mut().expect("a recorded value");
        work.keep.extend(scratch);
        work.staged += bytes;
        work.staged >= BATCH_BYTES
    }

    /// Takes every value at or below `upto`: closes the open lists, appends
    /// `(value, ticket, handle, cut)` per list to `out` (per engine) and
    /// retires the work at `value`: the one it was recorded at, or the one it
    /// is `sent` at (a held record). The submit signals each of them.
    pub fn take(&mut self, upto: u64, sent: Option<u64>, out: &mut Taken<L::Handle>) -> Result<(), Refusal> {
        while self.work.first().is_some_and(|w| w.value <= upto) {
            let mut work = self.work.remove(0);
            Self::close_all(&mut work)?;
            let value = sent.unwrap_or(work.value);
            let [copy, direct] = work.streams;
            let mut retire = |e: usize, stream: Stream<L>| {
                if let Some(at) = stream.allocator {
                    self.allocators[e].taken(at, value);
                }
                out[e].extend(stream.parts.iter().map(|p| (value, p.ticket, p.list.handle(), p.cut)));
                stream.parts.into_iter().map(|p| p.list).collect::<Vec<_>>()
            };
            let lists = [retire(0, copy), retire(1, direct)];
            self.retired.push_back(Retired { value, lists, keep: work.keep });
        }
        Ok(())
    }

    /// Values this lane holds unsubmitted (tests and reports).
    #[cfg(test)]
    pub fn values(&self) -> Vec<u64> {
        self.work.iter().map(|w| w.value).collect()
    }

    /// Retired values not reaped yet (tests).
    #[cfg(test)]
    pub fn retired(&self) -> usize {
        self.retired.len()
    }
}

#[cfg(test)]
#[path = "tests_upload_lanes.rs"]
mod tests;
