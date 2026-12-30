//! The held heads of a timeline: what each waits for, and whether anything
//! submitted so far can still let it go. Cold: a report, nothing decides on it.

use std::fmt::Write as _;

use super::stamp::{ENGINE_QUEUES, queue_at};
use super::{Item, Timeline};
use crate::point::QueueId;

/// What a held head waits for first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wanted {
    /// A label at a value nobody handed a write of.
    Label(u8, u64),
    /// The CPU's update signal.
    Update(u64),
}

/// The held item of one queue: its head, or in a cycle the item further back
/// that keeps the write the link before it wants.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Held {
    pub queue: QueueId,
    pub wanted: Wanted,
    /// The label's last write: its value and its queue.
    pub last: Option<(u64, QueueId)>,
    /// Items in the queue's FIFO, and those of them in front of this one.
    pub items: usize,
    pub ahead: usize,
}

/// Where a chain of held heads ends.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    /// Nobody has submitted a write of the last link's label value.
    NotSubmitted,
    /// The CPU has not signalled the update value.
    Update,
    /// The queue's items go on once its outside item, or a pump, is done.
    Moving(QueueId),
    /// The queue named again: the title's queues wait for one another.
    Cycle(QueueId),
}

/// The held heads from one queue on, each waiting for the next one's queue.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Chain {
    pub links: Vec<Held>,
    pub end: End,
}

/// The first items told of each queue.
pub const KEPT_TOLD: usize = 4;

/// What was submitted on one queue and is still on the CPU.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Kept {
    pub queue: QueueId,
    pub items: usize,
    /// The highest value they will signal.
    pub ends_at: u64,
    /// The first [`KEPT_TOLD`] items.
    pub first: Vec<KeptItem>,
}

/// One of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptItem {
    /// The value it will signal; 0: it signals none.
    pub value: u64,
    /// What it carries, in the caller's words.
    pub work: String,
    /// What it waits for and nobody handed yet; none: it waits for those in
    /// front of it only.
    pub wants: Vec<Wanted>,
    pub writes: Vec<(u8, u64)>,
}

/// How far the queues get ([`Timeline::reach`]).
struct Reach {
    /// Per queue the items that go.
    items: [usize; ENGINE_QUEUES],
    /// Per queue when its head goes: 0 not held, `None` never.
    went: [Option<u32>; ENGINE_QUEUES],
}

impl<W> Timeline<W> {
    /// What `item` waits for and nobody handed yet.
    fn open<'a>(&'a self, item: &'a Item<W>) -> impl Iterator<Item = Wanted> + 'a {
        let update = (item.update > self.update).then_some(Wanted::Update(item.update));
        self.blocked(item).map(|(label, value)| Wanted::Label(label, value)).chain(update)
    }

    /// The queues whose FIFO holds a write that gives `wanted`, each with the
    /// first item that does.
    fn writers(&self, wanted: Wanted) -> impl Iterator<Item = (usize, usize)> + '_ {
        let writes = move |item: &Item<W>| match wanted {
            Wanted::Label(label, value) => item.writes.iter().any(|&(l, v)| l == label && v >= value),
            Wanted::Update(_) => false,
        };
        (0..ENGINE_QUEUES).filter_map(move |q| Some((q, self.queues[q].fifo.iter().position(|queued| writes(&queued.item))?)))
    }

    /// How far every queue gets once all that nobody submitted yet has come.
    fn reach(&self) -> Reach {
        let mut reach = Reach { items: [0; ENGINE_QUEUES], went: [None; ENGINE_QUEUES] };
        let mut tick = 0;
        for (q, state) in self.queues.iter().enumerate() {
            if state.outside || state.fifo.is_empty() || self.ready(q) {
                reach.went[q] = Some(tick);
            }
        }
        loop {
            let mut moved = false;
            for q in 0..ENGINE_QUEUES {
                while let Some(queued) = self.queues[q].fifo.get(reach.items[q]) {
                    let comes = |wanted| {
                        let mut writers = self.writers(wanted).peekable();
                        writers.peek().is_none() || writers.any(|(w, at)| at < reach.items[w])
                    };
                    if !self.open(&queued.item).all(comes) {
                        break;
                    }
                    tick += 1;
                    reach.went[q].get_or_insert(tick);
                    reach.items[q] += 1;
                    moved = true;
                }
            }
            if !moved {
                return reach;
            }
        }
    }

    /// Whether nothing submitted so far can let `queue`'s head go: it waits
    /// in a cycle of the title, or for one. A write submitted later on a
    /// queue that is not held still can.
    pub fn locked(&self, queue: QueueId) -> bool {
        super::stamp::engine(queue).is_some_and(|q| self.reach().went[q].is_none())
    }

    /// One chain per queue with a held head.
    pub fn held(&self) -> Vec<Chain> {
        let reach = self.reach();
        (0..ENGINE_QUEUES).filter(|&q| reach.went[q] != Some(0)).map(|q| self.chain(q, &reach)).collect()
    }

    fn chain(&self, from: usize, reach: &Reach) -> Chain {
        let locked = reach.went[from].is_none();
        let (mut links, mut q) = (Vec::new(), from);
        loop {
            if links.iter().any(|held: &Held| held.queue == queue_at(q)) {
                return Chain { links, end: End::Cycle(queue_at(q)) };
            }
            // Of a locked queue the item it gets no further than, else its
            // head.
            let ahead = if locked { reach.items[q] } else { 0 };
            let state = &self.queues[q];
            let item = state.fifo.get(ahead).filter(|_| locked || reach.went[q] != Some(0));
            // The next queue: the one that never gets to the write, or the
            // one whose head goes first.
            let next = |wanted| match locked {
                true => self.writers(wanted).next().filter(|_| self.writers(wanted).all(|(w, at)| at >= reach.items[w])),
                false => self.writers(wanted).min_by_key(|&(w, _)| reach.went[w].unwrap_or(u32::MAX)),
            };
            let Some(wanted) = item.and_then(|queued| self.open(&queued.item).find(|&wanted| !locked || next(wanted).is_some())) else {
                return Chain { links, end: End::Moving(queue_at(q)) };
            };
            let last = match wanted {
                Wanted::Label(label, _) => self.labels.newest(label).map(|write| (write.value, queue_at(write.queue))),
                Wanted::Update(_) => None,
            };
            links.push(Held { queue: queue_at(q), wanted, last, items: state.fifo.len(), ahead });
            match (next(wanted), wanted) {
                (Some((writer, _)), _) => q = writer,
                (None, Wanted::Update(_)) => return Chain { links, end: End::Update },
                (None, Wanted::Label(..)) => return Chain { links, end: End::NotSubmitted },
            }
        }
    }

    /// Every queue with items on the CPU, `name` telling an item's work.
    pub fn kept(&self, name: impl Fn(Option<&W>) -> String) -> Vec<Kept> {
        let told = |queued: &super::Queued<W>| KeptItem {
            value: queued.value,
            work: name(queued.item.work.as_ref()),
            wants: self.open(&queued.item).collect(),
            writes: queued.item.writes.clone(),
        };
        let filled = self.queues.iter().enumerate().filter(|(_, state)| !state.fifo.is_empty());
        filled
            .map(|(q, state)| Kept {
                queue: queue_at(q),
                items: state.fifo.len(),
                ends_at: state.fifo.iter().map(|queued| queued.value).max().unwrap_or(0),
                first: state.fifo.iter().take(KEPT_TOLD).map(told).collect(),
            })
            .collect()
    }

    /// The held heads as the lines of a `timeline-held` report; empty when
    /// none is held.
    pub fn held_text(&self) -> String {
        let mut out = String::new();
        for chain in self.held() {
            for (at, held) in chain.links.iter().enumerate() {
                let gap = if at == 0 { "" } else { "  " };
                let _ = write!(out, "timeline-held: {gap}{} holds {} items on the CPU: number {} ", held.queue, held.items, held.ahead + 1);
                let _ = match (held.wanted, held.last) {
                    (Wanted::Label(label, value), Some((last, by))) => {
                        writeln!(out, "wants label{label}>={value}, last written {last} by {by}")
                    }
                    (Wanted::Label(label, value), None) => writeln!(out, "wants label{label}>={value}, never written"),
                    (Wanted::Update(value), _) => writeln!(out, "wants the CPU's update signal {value}, now {}", self.update),
                };
            }
            let _ = match chain.end {
                End::NotSubmitted => writeln!(out, "timeline-held:   end: no submitted work writes it"),
                End::Update => writeln!(out, "timeline-held:   end: the CPU has not signalled it"),
                End::Moving(queue) => writeln!(out, "timeline-held:   end: {queue} is being handed its items"),
                End::Cycle(queue) => writeln!(out, "timeline-held:   end: {queue} again, the title's queues wait for one another"),
            };
        }
        out
    }
}
