//! GPU time of the partial measuring tier's list parts outside the title's
//! markers: the pure part (what a part recorded, the ledger and its rows).
//! The device part is `frame_on`.
//!
//! A **part** is one native list: a whole console list, or one side of a
//! label cut. Every part already has an open and a close timestamp
//! (`gpu_time::stamps`). Its **head** is the stretch from its open to its
//! first timed marker write, or to its close when it has none. No timestamp
//! is added for it:
//!
//! - after a label cut the head still belongs to the pass that was current at
//!   the cut, so it is summed under that marker ([`Head::carried`]);
//! - when the thread was inside one of the title's **render phases** at every
//!   piece of work it recorded there, it is that phase's (`phase:<n>`,
//!   [`Phases`]). The title sets the phase of a recording thread when it begins
//!   a draw list and clears it when it ends one, so this is the engine's own
//!   word; most of these lists never write a marker;
//! - otherwise it is **unmarked**, summed by its programs and the kinds of work
//!   it holds ([`Ops`]).
//!
//! What an unmarked label says: `<first>` ran everything; `<first>..<last>`
//! ran first and last, with any number of others in between; `<first>..*` is a
//! mixed head with mesh executes, whose last program is whichever material the
//! scene drew last and would split one list into a row per scene. The time is
//! the whole head's: only in the first form is it that program's own. Heads of
//! different lists that share the label share the row.
//!
//! The time between two parts of one execute (`list-gap`, or `foreign-lists`
//! where a list with no part ran in between) comes from the same timestamps.
//! With the marked passes these rows cover a queue's busy time; what is
//! missing (lost timestamps, blocks that ran out, reads that fall in the next
//! period) is the report's `unexplained` row.
//!
//! The recording side is one load and one test per command ([`PartNote::note`])
//! and two of each per pipeline bind; the first draw or dispatch after a bind
//! in an open head also reads the title's phase.

use std::cell::Cell;
use std::collections::HashMap;

use super::marker::{Frames, Marker, PassRow, PassTotals};
use super::program::id_token;
use super::tally::{Counts, Totals as Tally};
use super::work::Stats;

/// The kinds of work a part's head recorded, one bit each.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Ops(pub u16);

impl Ops {
    pub const DRAW: Ops = Ops(1 << 0);
    /// A mesh indirect execute.
    pub const MESH: Ops = Ops(1 << 1);
    pub const DISPATCH: Ops = Ops(1 << 2);
    /// An indirect execute that is not a mesh one.
    pub const INDIRECT: Ops = Ops(1 << 3);
    /// Acceleration-structure builds and copies with their decode.
    pub const ACCEL: Ops = Ops(1 << 4);
    pub const COPY: Ops = Ops(1 << 5);
    pub const CLEAR: Ops = Ops(1 << 6);
    pub const RESOLVE: Ops = Ops(1 << 7);
    pub const BARRIER: Ops = Ops(1 << 8);
    /// The title's own timestamp writes.
    pub const QUERY: Ops = Ops(1 << 9);
    /// Work the backend inserts (`console/list/pass_time.rs`, `Cmd::Own`).
    pub const OWN: Ops = Ops(1 << 10);
    /// A marker write that found no timestamp: the rest of the part is in
    /// this head although it has a marker.
    pub const MARKER: Ops = Ops(1 << 11);
    /// Every bit: the head is over, nothing more is noted.
    const SETTLED: Ops = Ops(u16::MAX);

    const NAMES: [&'static str; 12] =
        ["draw", "mesh", "dispatch", "indirect", "accel", "copy", "clear", "resolve", "barrier", "query", "own", "marker-untimed"];
    /// The kinds that run a bound pipeline.
    const PROGRAM: u16 = Self::DRAW.0 | Self::MESH.0 | Self::DISPATCH.0 | Self::INDIRECT.0;
    /// The kinds named only where nothing else ran: nearly every part has a
    /// barrier, so naming it would only split the rows.
    const MINOR: u16 = Self::BARRIER.0 | Self::QUERY.0 | Self::OWN.0;
    /// The kinds that say nothing about where the title's work was recorded.
    const NO_PLACE: u16 = Self::MINOR | Self::MARKER.0;

    /// The ops a row is keyed by.
    fn key(self) -> Ops {
        if self.0 & !Self::MINOR != 0 {
            Ops(self.0 & !Self::MINOR)
        } else {
            self
        }
    }

    /// The kinds joined by `+`, `empty` for none.
    pub fn name(self) -> String {
        let names: Vec<&str> = Self::NAMES.iter().enumerate().filter(|(i, _)| self.0 & (1 << i) != 0).map(|(_, n)| *n).collect();
        if names.is_empty() {
            "empty".to_owned()
        } else {
            names.join("+")
        }
    }
}

/// The render phases the work of a head was recorded in: the title's own
/// per-thread phase number (its draw-list index, 0 outside every phase), read
/// at the first work of each kind and at the first after every pipeline bind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Phases {
    /// The first phase met (0: none).
    phase: u32,
    /// Some work was outside every phase.
    outside: bool,
    /// Some work was in another phase than `phase`.
    several: bool,
}

impl Phases {
    pub(super) fn add(&mut self, phase: u32) {
        match (phase, self.phase) {
            (0, _) => self.outside = true,
            (new, 0) => self.phase = new,
            (new, seen) => self.several |= new != seen,
        }
    }

    /// The one phase all of the work was in.
    pub fn whole(self) -> Option<u32> {
        (self.phase != 0 && !self.outside && !self.several).then_some(self.phase)
    }
}

/// What the head of a part is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Head {
    /// The marker current at the label cut the part follows.
    pub carried: Option<Marker>,
    pub phases: Phases,
    /// The host pipeline of the first draw or dispatch (0: none).
    pub first: usize,
    /// The host pipeline of the last one.
    pub last: usize,
    /// A pipeline other than `first` ran too.
    pub mixed: bool,
    pub ops: Ops,
}

/// A head that ends at a marker write: its part on the list kind's ring and
/// the timestamp of that write in the generation's program block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MarkedHead {
    pub part: u64,
    pub end: u16,
    pub head: Head,
}

/// A console list's open part (recording thread only).
#[derive(Debug)]
pub struct PartNote {
    ops: Cell<Ops>,
    /// The kinds [`Self::note`] passes over: those seen, less the program
    /// kinds after each pipeline bind; [`Ops::SETTLED`] when the head is over.
    skip: Cell<Ops>,
    phases: Cell<Phases>,
    first: Cell<usize>,
    last: Cell<usize>,
    mixed: Cell<bool>,
    bound: Cell<usize>,
    carried: Cell<Option<Marker>>,
}

impl Default for PartNote {
    /// No part is open: nothing is noted.
    fn default() -> Self {
        Self {
            ops: Cell::default(),
            skip: Cell::new(Ops::SETTLED),
            phases: Cell::default(),
            first: Cell::new(0),
            last: Cell::new(0),
            mixed: Cell::new(false),
            bound: Cell::new(0),
            carried: Cell::new(None),
        }
    }
}

impl PartNote {
    /// A new recording generation: no pipeline is bound.
    pub fn reset(&self) {
        self.bound.set(0);
    }

    /// A part opens while `marker` is current on the recording: `Some` only
    /// after a label cut. Its work is that pass's, so none of it is noted.
    pub fn open(&self, marker: Option<Marker>) {
        self.begin();
        if marker.is_some() {
            self.skip.set(Ops::SETTLED);
        }
        self.carried.set(marker);
    }

    /// An empty head.
    fn begin(&self) {
        self.ops.set(Ops::default());
        self.skip.set(Ops::default());
        self.phases.set(Phases::default());
        self.first.set(0);
        self.last.set(0);
        self.mixed.set(false);
    }

    /// A pipeline bind.
    #[inline(always)]
    pub fn pipeline(&self, host: usize) {
        self.bound.set(host);
        let skip = self.skip.get();
        if skip != Ops::SETTLED {
            self.skip.set(Ops(skip.0 & !Ops::PROGRAM));
        }
    }

    /// The pipeline of the last bind (0: none yet).
    pub fn bound(&self) -> usize {
        self.bound.get()
    }

    /// One recorded command of kind `op`; `phase` reads the title's render
    /// phase on this thread.
    #[inline(always)]
    pub fn note(&self, op: Ops, phase: impl FnOnce() -> u32) {
        if self.skip.get().0 & op.0 == 0 {
            self.note_new(op, if op.0 & Ops::NO_PLACE == 0 { Some(phase()) } else { None });
        }
    }

    fn note_new(&self, op: Ops, phase: Option<u32>) {
        let seen = self.ops.get().0;
        if op.0 & Ops::PROGRAM != 0 {
            let bound = self.bound.get();
            if seen & Ops::PROGRAM == 0 {
                self.first.set(bound);
            }
            self.last.set(bound);
            self.mixed.set(self.mixed.get() || bound != self.first.get());
        }
        if let Some(phase) = phase {
            let mut phases = self.phases.get();
            phases.add(phase);
            self.phases.set(phases);
        }
        self.ops.set(Ops(seen | op.0));
        self.skip.set(Ops(self.skip.get().0 | op.0));
    }

    /// A marker write, `timed` when its pass got a timestamp: the head it
    /// ends, if it is the part's first timed one. An untimed write leaves the
    /// head open, no longer the carried pass's.
    pub fn marker(&self, timed: bool) -> Option<Head> {
        if self.skip.get() == Ops::SETTLED && self.carried.get().is_none() {
            return None;
        }
        if timed {
            return self.close();
        }
        if self.carried.take().is_some() {
            self.begin();
        }
        self.note(Ops::MARKER, || 0);
        None
    }

    /// The part closes: its head, if no marker write ended it.
    pub fn close(&self) -> Option<Head> {
        let (skip, carried) = (self.skip.replace(Ops::SETTLED), self.carried.take());
        match carried {
            Some(_) => Some(Head { carried, ..Head::default() }),
            None if skip == Ops::SETTLED => None,
            None => Some(Head {
                carried,
                phases: self.phases.get(),
                first: self.first.get(),
                last: self.last.get(),
                mixed: self.mixed.get(),
                ops: self.ops.get(),
            }),
        }
    }
}

/// What an unmarked stretch is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    /// A head outside every marker, all of it in one render phase.
    Phase(u32),
    /// Any other head outside every marker: its programs and [`Ops::key`].
    Head(Programs, Ops),
    /// From one part's close to the next part's open in one execute.
    ListGap,
    /// The same with a list that is not a part in between.
    ForeignLists,
}

/// The host pipelines an unmarked row is named by (module doc).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Programs {
    /// The only one (0: none ran).
    One(usize),
    /// The first and the last of several.
    Ends(usize, usize),
    /// The first of several, with mesh executes among them.
    First(usize),
}

impl Kind {
    fn of(head: &Head) -> Self {
        if let Some(phase) = head.phases.whole() {
            return Kind::Phase(phase);
        }
        let programs = match (head.mixed, head.ops.0 & Ops::MESH.0 != 0) {
            (false, _) => Programs::One(head.first),
            (true, false) => Programs::Ends(head.first, head.last),
            (true, true) => Programs::First(head.first),
        };
        Kind::Head(programs, head.ops.key())
    }
}

/// One read stretch, on its way to the ledger: a head (carried or not) or an
/// execute's gaps summed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stretch {
    pub what: What,
    pub ns: u64,
    pub n: u32,
    pub max_ns: u64,
    /// The presented frame it was submitted in.
    pub frame: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Head(Head),
    ListGap,
    ForeignLists,
}

/// The gaps of one execute, summed while its parts are read in order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Gaps {
    last: u64,
    foreign: bool,
    /// `[list-gap, foreign-lists]`: ticks, count and longest.
    pub sums: [(u64, u32, u64); 2],
}

impl Gaps {
    /// The next list of the execute: a part's `(open, close)`, or `None` for
    /// a list that is not a part or whose values are lost.
    pub fn next(&mut self, part: Option<(u64, u64)>) {
        let Some((open, close)) = part else {
            self.foreign = true;
            return;
        };
        if let Some(ticks) = super::gap(self.last, open) {
            let sum = &mut self.sums[usize::from(self.foreign)];
            *sum = (sum.0 + ticks, sum.1 + 1, sum.2.max(ticks));
        }
        self.last = close;
        self.foreign = false;
    }
}

#[derive(Clone, Debug, Default)]
struct Totals {
    ns: u64,
    n: u64,
    max_ns: u64,
    frames: Frames,
    /// Statistics generations: invocations, the time they cover and its
    /// stretches, and the mesh executes.
    stats: Stats,
    stats_ns: u64,
    stats_spans: u64,
    tally: Tally,
}

/// The unmarked stretches of one period, per queue kind.
#[derive(Debug, Default)]
pub struct Ledger {
    by_key: HashMap<(bool, Kind), Totals>,
}

impl Ledger {
    /// Adds `s` of a compute (or direct) queue; a carried head is not
    /// unmarked and is the caller's (`PassRanking::add_stretch`).
    pub fn add(&mut self, compute_list: bool, s: &Stretch) {
        let kind = match s.what {
            What::Head(head) => Kind::of(&head),
            What::ListGap => Kind::ListGap,
            What::ForeignLists => Kind::ForeignLists,
        };
        let t = self.by_key.entry((compute_list, kind)).or_default();
        t.ns += s.ns;
        t.n += u64::from(s.n);
        t.max_ns = t.max_ns.max(s.max_ns);
        t.frames.add(s.frame);
    }

    /// What an unmarked head of a direct list counted, with its statistics
    /// and the nanoseconds they cover.
    pub fn add_work(&mut self, head: &Head, counts: &Counts, programs: &[(usize, u32)], stats: Option<(u64, Stats)>) {
        let t = self.by_key.entry((false, Kind::of(head))).or_default();
        t.tally.add(counts, programs);
        if let Some((ns, stats)) = stats {
            t.stats.add(&stats);
            t.stats_ns += ns;
            t.stats_spans += 1;
        }
    }

    /// Nanoseconds of every stretch on lists of the given kind.
    pub fn queue_ns(&self, compute_list: bool) -> u64 {
        self.by_key.iter().filter(|(k, _)| k.0 == compute_list).map(|(_, t)| t.ns).sum()
    }

    /// Stretches on lists of the given kind.
    pub fn count(&self, compute_list: bool) -> u64 {
        self.by_key.iter().filter(|(k, _)| k.0 == compute_list).map(|(_, t)| t.n).sum()
    }

    /// Appends the rows: `phase:<n>`, `unmarked/<ops>[/<programs>]` (module
    /// doc), `list-gap` and `foreign-lists`; `name` maps a host pipeline to its stage ids, and
    /// pipelines with the same ids are one row.
    pub fn rows(&self, name: &impl Fn(usize) -> String, out: &mut Vec<PassRow>) {
        let mut merged: HashMap<(bool, String), PassTotals> = HashMap::new();
        let id = |host| id_token(&name(host));
        for ((compute_list, kind), t) in &self.by_key {
            let marker = match kind {
                Kind::Phase(phase) => format!("phase:{phase}"),
                Kind::Head(Programs::One(0), ops) => format!("unmarked/{}", ops.name()),
                Kind::Head(Programs::One(only), ops) => format!("unmarked/{}/{}", ops.name(), id(*only)),
                Kind::Head(Programs::Ends(first, last), ops) => format!("unmarked/{}/{}..{}", ops.name(), id(*first), id(*last)),
                Kind::Head(Programs::First(first), ops) => format!("unmarked/{}/{}..*", ops.name(), id(*first)),
                Kind::ListGap => "list-gap".to_owned(),
                Kind::ForeignLists => "foreign-lists".to_owned(),
            };
            let row = merged.entry((*compute_list, marker)).or_default();
            row.ns += t.ns;
            row.calls += t.n;
            row.spans += t.n;
            row.max_ns = row.max_ns.max(t.max_ns);
            row.frames.merge(&t.frames);
            row.stats.add(&t.stats);
            row.stats_ns += t.stats_ns;
            row.stats_spans += t.stats_spans;
            row.tally.merge(&t.tally);
        }
        out.extend(merged.into_iter().map(|((compute_list, marker), totals)| PassRow { compute_list, marker, totals }));
    }
}

#[cfg(test)]
#[path = "tests_unmarked.rs"]
mod tests;
