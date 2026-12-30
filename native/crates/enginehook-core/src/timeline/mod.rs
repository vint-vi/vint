//! The order in which the engine queues' work is handed to the host, with the
//! title's labels as points on the queues' clocks.
//!
//! The title syncs its queues with labels: a list waits until a label is at
//! least a value, another list, perhaps submitted later, writes it. Here a
//! label write is a [`Point`] on the writing queue's clock, and an item whose
//! label nobody has written yet is held on the CPU, with everything behind it
//! on its queue. So every wait handed to the host names a signal handed
//! before it (**I1**, checked where the wait is handed), and the host's queues
//! can hold no cycle. A cycle of the title is a set of held heads, which
//! [`Timeline::held_text`] names.
//!
//! [`Timeline::push`] puts an item in its queue's FIFO, [`Timeline::pump`]
//! hands whatever is ready, from whichever thread; the caller holds one mutex
//! over both. No host type and no host call is here: [`Host`] has them.

mod report;
mod stamp;
mod table;

use std::collections::VecDeque;

use crate::point::{Point, QueueId};

pub use report::{Chain, End, Held, KEPT_TOLD, Kept, KeptItem, Wanted};
pub use stamp::{CLOCKS, ENGINE_QUEUES, Stamp};
pub use table::{KEPT, LABELS, LabelTable, Write};

/// A wait above the clock's issued value (I1).
pub const WAIT_UNISSUED: &str = "timeline-wait-unissued";
/// A queue writes a label lower than it did before.
pub const LABEL_REGRESS: &str = "timeline-label-regress";
/// A label index past [`LABELS`].
pub const LABEL_RANGE: &str = "timeline-label-range";
/// An item or a point of a queue the timeline does not order.
pub const QUEUE: &str = "timeline-queue";
/// More inner signals in one execute than [`ROOM`] holds.
pub const EXECUTE_SEGMENTS: &str = "timeline-execute-segments";
/// An outside item that is not the direct queue's, has no work or GPU work,
/// writes a label or ends an execute.
pub const OUTSIDE_SHAPE: &str = "timeline-outside-shape";
/// An upload clock told lower than before.
pub const CLOCK_REGRESS: &str = "timeline-clock-regress";

/// The clock values of one execute: it ends at the next multiple, its inner
/// segments signal the values before that. So the end of a queue's next
/// execute is known before the execute is ([`Timeline::next_end`]).
pub const ROOM: u64 = 256;

/// The index of the direct queue.
const DIRECT: usize = 0;
/// Emptied label lists kept for reuse.
const SPARE: usize = 64;

/// A refusal: its name and the facts for the log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused {
    pub name: &'static str,
    pub detail: String,
}

#[cold]
fn refused(name: &'static str, detail: std::fmt::Arguments<'_>) -> Refused {
    Refused { name, detail: detail.to_string() }
}

/// The host's side of a queue. Calls come in the order the queue must see.
pub trait Host {
    /// What an item carries: lists to execute, a title signal, a present.
    type Work;

    /// Hands `queue` a wait for `point`, whose signal was handed before.
    fn wait(&mut self, queue: QueueId, point: Point) -> Result<(), Refused>;

    /// Hands `queue` the item's work.
    fn run(&mut self, queue: QueueId, work: Self::Work) -> Result<(), Refused>;

    /// Hands `queue` the signal of its own clock.
    fn signal(&mut self, queue: QueueId, value: u64) -> Result<(), Refused>;

    /// The value the clock of `point` has completed; a removed device is a
    /// refusal, never a value.
    fn completed(&mut self, point: Point) -> Result<u64, Refused>;

    /// `queue`'s next item waited for `label` to reach `value`: the title's own
    /// order, before the waits it became. For a host that keeps books of it.
    fn asked(&mut self, _queue: QueueId, _label: u8, _value: u64) {}

    /// `queue` was handed the work that writes `label` = `value`; its signal,
    /// if it has one, comes next. For a host that keeps books of it.
    fn wrote(&mut self, _queue: QueueId, _label: u8, _value: u64) -> Result<(), Refused> {
        Ok(())
    }

    /// Nothing more is handed for now: work the host still keeps to join it
    /// with the next goes out.
    fn handed_all(&mut self) -> Result<(), Refused> {
        Ok(())
    }
}

/// How a label wait of a queue's next item stands ([`Timeline::meets`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Met {
    /// Nobody handed a write of the value yet: the item will be held.
    Unwritten,
    /// Handed, and the queue will wait for it.
    Open,
    /// The queue already runs after it.
    Behind,
    /// Its points are completed.
    Completed,
}

/// One entry of a queue's FIFO.
#[derive(Debug)]
pub struct Item<W> {
    /// Label waits before the work, `(label, value)`.
    pub waits: Vec<(u8, u64)>,
    /// The update value the CPU must have signalled first (0: none).
    pub update: u64,
    /// The work; `None` for a segment whose lists hold no host command.
    pub work: Option<W>,
    /// The work runs on the GPU (a title signal and a present call do not).
    pub gpu: bool,
    /// Label writes after the work.
    pub writes: Vec<(u8, u64)>,
    /// The last segment of a title execute: signals the execute's value.
    pub ends: bool,
    /// A present call. The work is not for the host: [`Timeline::pump`] gives
    /// it to its caller, who does it without the mutex and then calls
    /// [`Timeline::outside_done`].
    pub outside: bool,
}

struct Queued<W> {
    item: Item<W>,
    /// The clock value it signals (0: no signal).
    value: u64,
}

struct Queue<W> {
    fifo: VecDeque<Queued<W>>,
    /// The last value handed in a signal.
    issued: u64,
    /// The end of the last execute put in the FIFO, and the inner values
    /// given since.
    promised: u64,
    inner: u64,
    /// GPU work was put in the FIFO that no signal behind it covers yet.
    unsignalled: bool,
    /// The same of the work handed.
    dirty: bool,
    /// The first signal handed after all the GPU work handed so far.
    worked: u64,
    /// What the queue's next work runs after.
    after: Stamp,
    /// The needs taken since the last GPU work.
    since: Stamp,
    /// An outside item is with the caller.
    outside: bool,
}

/// See the module text.
pub struct Timeline<W> {
    queues: [Queue<W>; ENGINE_QUEUES],
    labels: LabelTable,
    /// Last issued value of the clocks that are not engine queues.
    issued: Stamp,
    /// The uploads every item handed from now on waits for.
    visible: Stamp,
    /// The completed values last read.
    completed: Stamp,
    /// The last update value the CPU signalled.
    update: u64,
    /// Emptied label lists, for [`Self::list`].
    spare: Vec<Vec<(u8, u64)>>,
}

impl<W> Default for Timeline<W> {
    fn default() -> Self {
        Self::new()
    }
}

impl<W> Timeline<W> {
    pub fn new() -> Self {
        Self {
            queues: std::array::from_fn(|_| Queue {
                fifo: VecDeque::new(),
                issued: 0,
                promised: 0,
                inner: 0,
                unsignalled: false,
                dirty: false,
                worked: 0,
                after: Stamp::EMPTY,
                since: Stamp::EMPTY,
                outside: false,
            }),
            labels: LabelTable::new(),
            issued: Stamp::EMPTY,
            visible: Stamp::EMPTY,
            completed: Stamp::EMPTY,
            update: 0,
            spare: Vec::new(),
        }
    }

    /// An empty label list for an [`Item`], reusing the room of a handed one.
    pub fn list(&mut self) -> Vec<(u8, u64)> {
        self.spare.pop().unwrap_or_default()
    }

    /// Puts `item` at the end of `queue`'s FIFO; [`Self::pump`] hands it. The
    /// answer is the clock value `item` will signal, if it signals.
    pub fn push(&mut self, queue: QueueId, item: Item<W>) -> Result<Option<u64>, Refused> {
        let q = engine(queue)?;
        if let Some((label, _)) = item.waits.iter().chain(&item.writes).find(|(label, _)| usize::from(*label) >= LABELS) {
            return Err(refused(LABEL_RANGE, format_args!("queue={queue} label={label}")));
        }
        if item.outside && (q != DIRECT || item.ends || item.gpu || item.work.is_none() || !item.writes.is_empty()) {
            return Err(refused(OUTSIDE_SHAPE, format_args!("queue={queue}")));
        }
        let state = &mut self.queues[q];
        state.unsignalled |= item.gpu;
        // A write with no work since the last signal needs no signal of its
        // own: its waiters wait for what it stands for (`hand`).
        let value = if item.ends {
            state.promised += ROOM;
            state.inner = 0;
            state.promised
        } else if state.unsignalled && !item.writes.is_empty() {
            state.inner += 1;
            if state.inner == ROOM {
                return Err(refused(EXECUTE_SEGMENTS, format_args!("queue={queue} signals={ROOM}")));
            }
            state.promised + state.inner
        } else {
            0
        };
        if value != 0 {
            state.unsignalled = false;
        }
        state.fifo.push_back(Queued { item, value });
        Ok((value != 0).then_some(value))
    }

    /// Hands every item that is ready, until no queue's head is. `Some`: the
    /// direct queue came to its outside item, to do without the mutex; the
    /// other queues went on. Then [`Self::outside_done`] and `pump` again.
    pub fn pump<H: Host<Work = W>>(&mut self, host: &mut H) -> Result<Option<W>, Refused> {
        let mut outside = None;
        loop {
            let mut moved = false;
            for q in 0..ENGINE_QUEUES {
                while self.ready(q) {
                    moved = true;
                    // Only the direct queue has one, and it stops there.
                    outside = self.hand(q, host)?.or(outside);
                }
            }
            if !moved {
                host.handed_all()?;
                return Ok(outside);
            }
        }
    }

    /// The caller did the outside item [`Self::pump`] gave it.
    pub fn outside_done(&mut self) {
        self.queues[DIRECT].outside = false;
    }

    /// The CPU signalled the update value `value`.
    pub fn update_signalled(&mut self, value: u64) {
        self.update = self.update.max(value);
    }

    /// The signal of `point`, on a clock that is no engine queue's, was
    /// handed. `visible`: everything handed to an engine queue from now on
    /// waits for it; otherwise the title learns of it by a status. `on`: the
    /// engine queue the signal went to, which runs after it by its own order
    /// and is handed no wait for it.
    pub fn upload_issued(&mut self, point: Point, visible: bool, on: Option<QueueId>) -> Result<(), Refused> {
        let Some((clock, value)) = stamp::clock_of(point).filter(|(clock, _)| *clock >= ENGINE_QUEUES) else {
            return Err(refused(QUEUE, format_args!("upload point {point:?}")));
        };
        if value < self.issued.at(clock) {
            return Err(refused(CLOCK_REGRESS, format_args!("point={point:?} issued={}", self.issued.at(clock))));
        }
        if let Some(queue) = on {
            let state = &mut self.queues[engine(queue)?];
            state.after.raise(clock, value);
            // A label written with no work behind it stands for the upload
            // too: its reader learns `after` and must have waited for it.
            state.since.raise(clock, value);
        }
        self.issued.set(clock, value);
        if visible {
            self.visible.raise(clock, value);
        }
        Ok(())
    }

    /// The last value `queue`'s clock was handed in a signal.
    pub fn issued(&self, queue: QueueId) -> Result<u64, Refused> {
        Ok(self.queues[engine(queue)?].issued)
    }

    /// The value the last execute put in `queue`'s FIFO ends at.
    pub fn promised(&self, queue: QueueId) -> Result<u64, Refused> {
        Ok(self.queues[engine(queue)?].promised)
    }

    /// The value the next execute of `queue` will end at: what only a list
    /// still to be submitted reads is free when the clock reaches it.
    pub fn next_end(&self, queue: QueueId) -> Result<u64, Refused> {
        Ok(self.promised(queue)? + ROOM)
    }

    /// Whether `queue` has items not handed.
    pub fn holds(&self, queue: QueueId) -> Result<bool, Refused> {
        let state = &self.queues[engine(queue)?];
        Ok(state.outside || !state.fifo.is_empty())
    }

    /// How a wait of `queue`'s next item for `label` to reach `value` stands.
    /// `Behind` and `Completed` stay true whatever is submitted meanwhile, so
    /// items the queue still holds make no difference to them.
    pub fn meets<H: Host<Work = W>>(&mut self, queue: QueueId, label: u8, value: u64, host: &mut H) -> Result<Met, Refused> {
        let q = engine(queue)?;
        if value == 0 {
            return Ok(Met::Behind);
        }
        let Some(needs) = self.labels.resolve(label, value).map(|write| write.needs) else {
            return Ok(Met::Unwritten);
        };
        let after = self.queues[q].after;
        if needs.clocks().all(|(clock, at)| at <= after.at(clock)) {
            return Ok(Met::Behind);
        }
        for (clock, at) in needs.clocks() {
            if at > after.at(clock) && !self.passed(clock, at, host)? {
                return Ok(Met::Open);
            }
        }
        Ok(Met::Completed)
    }

    /// Whether the GPU has finished all that `label` at `value` stands for:
    /// work submitted from now on needs no wait for it.
    pub fn reached<H: Host<Work = W>>(&mut self, label: u8, value: u64, host: &mut H) -> Result<bool, Refused> {
        if value == 0 {
            return Ok(true);
        }
        let Some(needs) = self.labels.resolve(label, value).map(|write| write.needs) else {
            return Ok(false);
        };
        for (clock, at) in needs.clocks() {
            if !self.passed(clock, at, host)? {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Whether `clock` completed `value`; the host is asked only when the last
    /// value read is below it.
    fn passed<H: Host<Work = W>>(&mut self, clock: usize, value: u64, host: &mut H) -> Result<bool, Refused> {
        if value > self.completed.at(clock) {
            let completed = host.completed(stamp::point_at(clock, value))?;
            self.completed.raise(clock, completed);
        }
        Ok(value <= self.completed.at(clock))
    }

    fn ready(&self, q: usize) -> bool {
        let state = &self.queues[q];
        let goes = |item: &Item<W>| item.update <= self.update && self.blocked(item).next().is_none();
        !state.outside && state.fifo.front().is_some_and(|head| goes(&head.item))
    }

    /// The label waits of `item` nobody has written yet.
    fn blocked<'a>(&'a self, item: &'a Item<W>) -> impl Iterator<Item = (u8, u64)> + 'a {
        item.waits.iter().copied().filter(|&(label, value)| value != 0 && self.labels.resolve(label, value).is_none())
    }

    fn issued_at(&self, clock: usize) -> u64 {
        match self.queues.get(clock) {
            Some(queue) => queue.issued,
            None => self.issued.at(clock),
        }
    }

    /// Hands `queue` the waits for `needs` it does not already run after.
    fn wait_for<H: Host<Work = W>>(&mut self, q: usize, needs: &Stamp, host: &mut H) -> Result<(), Refused> {
        for (clock, value) in needs.clocks() {
            if clock == q || value <= self.queues[q].after.at(clock) {
                continue;
            }
            if self.passed(clock, value, host)? {
                continue;
            }
            let point = stamp::point_at(clock, value);
            let (queue, issued) = (stamp::queue_at(q), self.issued_at(clock));
            if value > issued {
                return Err(refused(WAIT_UNISSUED, format_args!("queue={queue} point={point:?} issued={issued}")));
            }
            host.wait(queue, point)?;
        }
        Ok(())
    }

    /// Hands the head of queue `q`, which is ready; the answer is an outside
    /// item's work.
    fn hand<H: Host<Work = W>>(&mut self, q: usize, host: &mut H) -> Result<Option<W>, Refused> {
        let queue = stamp::queue_at(q);
        let Some(Queued { mut item, value }) = self.queues[q].fifo.pop_front() else {
            return Ok(None);
        };
        let mut needs = self.visible;
        let mut learnt = Stamp::EMPTY;
        for &(label, value) in item.waits.iter().filter(|(_, value)| *value != 0) {
            host.asked(queue, label, value);
            if let Some(write) = self.labels.resolve(label, value) {
                needs.join(&write.needs);
                learnt.join(&write.after);
            }
        }
        self.wait_for(q, &needs, host)?;
        let state = &mut self.queues[q];
        state.after.join(&needs);
        state.after.join(&learnt);
        state.since.join(&needs);
        if item.outside {
            state.outside = true;
            let work = item.work.take();
            self.keep(item);
            return Ok(work);
        }
        if item.gpu {
            state.dirty = true;
            state.since = Stamp::EMPTY;
        }
        // A write with no work behind it since the last signal stands for the
        // queue's last work and the waits taken since.
        let passes = !state.dirty;
        if let Some(work) = item.work.take() {
            host.run(queue, work)?;
        }
        for &(label, value) in &item.writes {
            host.wrote(queue, label, value)?;
        }
        if value != 0 {
            if state.dirty {
                state.worked = value;
                state.dirty = false;
            }
            host.signal(queue, value)?;
            state.issued = value;
            state.after.set(q, value);
        }
        let mut write = Write { value: 0, queue: q, needs: Stamp::EMPTY, after: state.after };
        if passes {
            write.needs = state.since;
            write.needs.set(q, state.worked);
            write.after.set(q, state.worked);
        } else {
            write.needs.set(q, value);
        }
        for &(label, value) in &item.writes {
            self.labels.write(label, Write { value, ..write }).map_err(|last| {
                refused(LABEL_REGRESS, format_args!("queue={queue} label={label} value={value} last={last}"))
            })?;
        }
        self.keep(item);
        Ok(None)
    }

    /// Takes a handed item's label lists back for [`Self::list`].
    fn keep(&mut self, item: Item<W>) {
        for mut list in [item.waits, item.writes] {
            if list.capacity() != 0 && self.spare.len() < SPARE {
                list.clear();
                self.spare.push(list);
            }
        }
    }
}

fn engine(queue: QueueId) -> Result<usize, Refused> {
    stamp::engine(queue).ok_or_else(|| refused(QUEUE, format_args!("queue={queue}")))
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_model;
