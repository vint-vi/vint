//! Where the direct queue's time outside the engine passes goes, in the full
//! measuring tier: the pure part (the per-list part cursor, the time split of
//! one list and one execute, the period ledger and the report text). The
//! device part is `lists_on`.
//!
//! A **part** is one native list a console list records into: the whole
//! generation, or one side of a label cut. In detail generations
//! ([`super::program::detail_frame`]) a part gets four timestamps, all at its
//! boundaries and none per call:
//!
//! - `START` where it opens (after the reset or the cut),
//! - `FIRST` at its first title pass marker, draw, dispatch, indirect execute
//!   or texture copy (where an engine pass can open),
//! - `CLOSE` where it closes, before the measuring build's own close work
//!   (the program block's end stamp, statistics end and resolves),
//! - `END` after that work, the list's last command.
//!
//! So a part splits into its **prologue** (`START..FIRST`: barriers, clears,
//! resolves, buffer copies, label barriers recorded before the first
//! call), its **body** (`FIRST..CLOSE`) and the **close tail**
//! (`CLOSE..END`: the measuring build's own resolves); a part with no first
//! call is **passless** (`START..CLOSE`). Each part also counts the commands
//! it recorded by [`Op`] (and those before its first call), so prologues and
//! passless parts are classified by what they hold.
//!
//! An `ExecuteCommandLists` of a timed queue runs `[timer begin, lists..,
//! timer end]` (`gpu_time::on`). Matched to the parts it carried, the
//! execute's busy time splits into the **lead-in** (timer begin to the first
//! part's `START`: one list switch and the timer's begin list), the **gaps**
//! between consecutive parts (`END` to the next `START`: the list switch),
//! the **lead-out** (last part's `END` to the timer end: one switch and the
//! timer's end list) and **foreign** stretches (lists that are not detail
//! parts: the uploader's batch, present work, lists of another generation).
//! Lead-in plus lead-out per execute is the cost the timer lists add.
//!
//! A timestamp is a bottom-of-pipe write: it lands when every earlier command
//! of the queue finished, so each stretch is completion to completion.

use std::collections::HashMap;
use std::fmt::Write as _;

use super::program::ms_per_frame;

/// What a part recorded (counted per part in detail generations).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum Op {
    /// A title barrier call (`Barrier` groups or legacy `ResourceBarrier`).
    Barrier,
    /// A render-target or depth clear.
    Clear,
    /// A `ResolveSubresource`.
    Resolve,
    /// A buffer copy or `CopyResource`.
    Copy,
    /// A texture copy (`CopyTextureRegion` slots): opens a pass.
    TextureCopy,
    Draw,
    Dispatch,
    Indirect,
    /// The title's pass-marker write: opens a pass.
    Marker,
    /// The title's own GPU timestamp write (one query and one resolve).
    Query,
    /// Work the backend inserts: depth companion copies, readback copies,
    /// ordered label barriers.
    Own,
}

/// Op kinds.
pub const OPS: usize = 11;
/// The op names, in [`Op`] order.
pub const OP_NAMES: [&str; OPS] =
    ["barrier", "clear", "resolve", "copy", "texcopy", "draw", "dispatch", "indirect", "marker", "query", "own"];

impl Op {
    /// Whether the op is where an engine pass can open (`program::Cursor`).
    pub fn opens(self) -> bool {
        matches!(self, Op::TextureCopy | Op::Draw | Op::Dispatch | Op::Indirect | Op::Marker)
    }
}

/// Counts per [`Op`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ops(pub [u32; OPS]);

impl Ops {
    /// The set of op kinds present, one bit per [`Op`].
    pub fn mask(&self) -> u16 {
        self.0.iter().enumerate().filter(|(_, n)| **n > 0).fold(0, |m, (i, _)| m | 1 << i)
    }
}

/// The name of an op set: kinds joined by `+`, `empty` for none.
pub fn mask_name(mask: u16) -> String {
    if mask == 0 {
        return "empty".to_owned();
    }
    let names: Vec<&str> = (0..OPS).filter(|i| mask & (1 << i) != 0).map(|i| OP_NAMES[i]).collect();
    names.join("+")
}

/// Timestamp indices inside a part's slot.
pub const START: u16 = 0;
pub const FIRST: u16 = 1;
pub const CLOSE: u16 = 2;
pub const END: u16 = 3;
/// Timestamps per part.
pub const PER_PART: u16 = 4;

/// The part cursor of one console list (recording thread only).
#[derive(Debug, Default)]
pub struct Part {
    /// The part's slot and ticket, while it is a detail part.
    pub slot: Option<(u32, u64)>,
    /// The first call was seen (its timestamp written).
    pub first: bool,
    /// Every op of the part, and those before its first call.
    pub ops: Ops,
    pub before: Ops,
}

impl Part {
    /// A new part on `slot` (the caller wrote its `START`).
    pub fn open(&mut self, slot: (u32, u64)) {
        *self = Part { slot: Some(slot), ..Part::default() };
    }

    /// The part ends (its slot is handed on).
    pub fn take(&mut self) -> Option<(u32, u64)> {
        self.slot.take()
    }

    /// One recorded op: answers whether to write the part's `FIRST` now.
    pub fn note(&mut self, op: Op) -> bool {
        if self.slot.is_none() {
            return false;
        }
        let i = op as usize;
        self.ops.0[i] = self.ops.0[i].saturating_add(1);
        if self.first {
            return false;
        }
        if op.opens() {
            self.first = true;
            return true;
        }
        self.before.0[i] = self.before.0[i].saturating_add(1);
        false
    }
}

/// A closed part as its slot keeps it until read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PartRecord {
    pub compute_list: bool,
    /// The presented frame the part opened in.
    pub frame: u64,
    pub first: bool,
    pub ops: Ops,
    pub before: Ops,
}

/// The time split of one part, in timestamp ticks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PartTimes {
    /// `START..FIRST`, or `START..CLOSE` for a passless part.
    pub prologue: u64,
    /// `FIRST..CLOSE` (0 for a passless part).
    pub body: u64,
    /// `CLOSE..END`.
    pub tail: u64,
    /// `START` and `END`, for the execute's gaps.
    pub start: u64,
    pub end: u64,
}

/// Whether the part's values arrived: `START`, `CLOSE`, `END` (and `FIRST`
/// when it was written) are non-zero.
pub fn part_ready(values: &[u64], first: bool) -> bool {
    values.len() >= usize::from(PER_PART)
        && values[usize::from(START)] != 0
        && values[usize::from(CLOSE)] != 0
        && values[usize::from(END)] != 0
        && (!first || values[usize::from(FIRST)] != 0)
}

/// The split of a part whose values arrived; `None` when they are out of
/// order (a torn read).
pub fn part_times(values: &[u64], first: bool) -> Option<PartTimes> {
    if !part_ready(values, first) {
        return None;
    }
    let (start, close, end) = (values[usize::from(START)], values[usize::from(CLOSE)], values[usize::from(END)]);
    if close < start || end < close {
        return None;
    }
    let (prologue, body) = if first {
        let at = values[usize::from(FIRST)];
        if at < start || close < at {
            return None;
        }
        (at - start, close - at)
    } else {
        (close - start, 0)
    };
    Some(PartTimes { prologue, body, tail: end - close, start, end })
}

/// The stretches of one execute outside its parts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Stretch {
    LeadIn,
    Gap,
    LeadOut,
    Foreign,
}

/// The stretches of one timed execute from its timer `(begin, end)` and its
/// lists in order: `Some((start, end))` for a detail part whose values
/// arrived, `None` for any other list. Out-of-order values give nothing for
/// that stretch.
pub fn stretches(timer: (u64, u64), items: &[Option<(u64, u64)>]) -> Vec<(Stretch, u64)> {
    #[derive(Clone, Copy, PartialEq)]
    enum Prev {
        Timer,
        Known,
        Unknown,
    }
    let mut out = Vec::with_capacity(items.len() + 1);
    let (mut at, mut prev) = (timer.0, Prev::Timer);
    for item in items {
        match item {
            Some((start, end)) => {
                let kind = match prev {
                    Prev::Timer => Stretch::LeadIn,
                    Prev::Known => Stretch::Gap,
                    Prev::Unknown => Stretch::Foreign,
                };
                if *start >= at {
                    out.push((kind, start - at));
                }
                at = *end;
                prev = Prev::Known;
            }
            None => prev = Prev::Unknown,
        }
    }
    let kind = if prev == Prev::Known { Stretch::LeadOut } else { Stretch::Foreign };
    if timer.1 >= at {
        out.push((kind, timer.1 - at));
    }
    out
}

/// A row of the ledger: what a stretch is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Kind {
    /// The prologue of a part with a first call, by the ops before it.
    Prologue,
    /// A part with no first call, by its ops.
    Passless,
    Body,
    /// The measuring build's close work.
    CloseTail,
    Stretch(Stretch),
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Prologue => "prologue",
            Kind::Passless => "passless",
            Kind::Body => "body",
            Kind::CloseTail => "close-tail",
            Kind::Stretch(Stretch::LeadIn) => "timer-lead-in",
            Kind::Stretch(Stretch::Gap) => "list-gap",
            Kind::Stretch(Stretch::LeadOut) => "timer-lead-out",
            Kind::Stretch(Stretch::Foreign) => "foreign",
        }
    }
}

/// One ledger row's key: queue (`true` compute), kind, op set (prologue and
/// passless rows only).
pub type Key = (bool, Kind, u16);

/// One ledger row's totals.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    /// Stretches (parts for part rows).
    pub n: u64,
    pub ns: u64,
    pub max_ns: u64,
    /// The ops of the stretch (prologue: those before the first call;
    /// passless: all).
    pub ops: [u64; OPS],
}

/// The period's sums.
#[derive(Debug, Default)]
pub struct Ledger {
    pub rows: HashMap<Key, Totals>,
    /// Detail frames that gave parts.
    pub frames: Vec<u64>,
    /// Parts given up unread, refused for lack of a slot, or torn.
    pub lost: u64,
    pub refused: u64,
    pub torn: u64,
    /// Timed executes matched to parts, and their lists.
    pub executes: [u64; 2],
    pub lists: [u64; 2],
}

impl Ledger {
    fn add(&mut self, key: Key, ns: u64, ops: Option<&Ops>) {
        let t = self.rows.entry(key).or_default();
        t.n += 1;
        t.ns += ns;
        t.max_ns = t.max_ns.max(ns);
        if let Some(ops) = ops {
            for (sum, n) in t.ops.iter_mut().zip(ops.0) {
                *sum += u64::from(n);
            }
        }
    }

    /// One read part; `ns` converts ticks.
    pub fn part(&mut self, rec: &PartRecord, times: &PartTimes, ns: impl Fn(u64) -> u64) {
        if !self.frames.contains(&rec.frame) {
            self.frames.push(rec.frame);
        }
        let q = rec.compute_list;
        if rec.first {
            self.add((q, Kind::Prologue, rec.before.mask()), ns(times.prologue), Some(&rec.before));
            self.add((q, Kind::Body, 0), ns(times.body), None);
        } else {
            self.add((q, Kind::Passless, rec.ops.mask()), ns(times.prologue), Some(&rec.ops));
        }
        self.add((q, Kind::CloseTail, 0), ns(times.tail), None);
    }

    /// The stretches of one execute on queue `compute`.
    pub fn execute(&mut self, compute: bool, lists: usize, stretches: &[(Stretch, u64)], ns: impl Fn(u64) -> u64) {
        let q = usize::from(compute);
        self.executes[q] += 1;
        self.lists[q] += lists as u64;
        for (kind, ticks) in stretches {
            self.add((compute, Kind::Stretch(*kind), 0), ns(*ticks), None);
        }
    }

    /// The rows by queue, kind, then time (most first).
    pub fn sorted(&self) -> Vec<(Key, Totals)> {
        let mut rows: Vec<(Key, Totals)> = self.rows.iter().map(|(k, t)| (*k, *t)).collect();
        rows.sort_by(|a, b| (a.0 .0, a.0 .1).cmp(&(b.0 .0, b.0 .1)).then(b.1.ns.cmp(&a.1.ns)).then(a.0 .2.cmp(&b.0 .2)));
        rows
    }

    /// Nanoseconds of every row of `kind` on queue `compute`.
    pub fn kind_ns(&self, compute: bool, kind: Kind) -> u64 {
        self.rows.iter().filter(|(k, _)| k.0 == compute && k.1 == kind).map(|(_, t)| t.ns).sum()
    }

    /// Stretches (or parts) of every row of `kind` on queue `compute`.
    pub fn kind_n(&self, compute: bool, kind: Kind) -> u64 {
        self.rows.iter().filter(|(k, _)| k.0 == compute && k.1 == kind).map(|(_, t)| t.n).sum()
    }

    pub fn clear(&mut self) {
        *self = Ledger::default();
    }
}

fn per_frame(n: u64, frames: u64) -> f64 {
    if frames == 0 {
        0.0
    } else {
        n as f64 / frames as f64
    }
}

const SUMMARY: [Kind; 8] = [
    Kind::Prologue,
    Kind::Passless,
    Kind::Body,
    Kind::CloseTail,
    Kind::Stretch(Stretch::LeadIn),
    Kind::Stretch(Stretch::Gap),
    Kind::Stretch(Stretch::LeadOut),
    Kind::Stretch(Stretch::Foreign),
];

/// The `gpu-lists` line of queue `compute`: per sampled frame, for each kind
/// `<kind>=<ms>ms/<n>` and the top passless and prologue op sets.
pub fn report_line(l: &Ledger, compute: bool, top: usize) -> String {
    let f = l.frames.len() as u64;
    let q = usize::from(compute);
    let mut out = format!(
        "gpu-lists queue={} sampled_frames={f} executes={:.1} lists_per_execute={:.2}",
        if compute { "compute" } else { "direct" },
        per_frame(l.executes[q], f),
        if l.executes[q] == 0 { 0.0 } else { l.lists[q] as f64 / l.executes[q] as f64 },
    );
    let mut sum = 0;
    for kind in SUMMARY {
        let ns = l.kind_ns(compute, kind);
        sum += ns;
        let _ = write!(out, " {}={:.3}ms/{:.1}", kind.name(), ms_per_frame(ns, f), per_frame(l.kind_n(compute, kind), f));
    }
    let _ = write!(out, " sum={:.3}ms lost={} refused={} torn={}", ms_per_frame(sum, f), l.lost, l.refused, l.torn);
    for kind in [Kind::Passless, Kind::Prologue] {
        let _ = write!(out, " top_{}=", kind.name());
        let rows: Vec<(Key, Totals)> = l.sorted().into_iter().filter(|(k, _)| k.0 == compute && k.1 == kind).take(top).collect();
        if rows.is_empty() {
            out.push_str("none");
        }
        for (i, (k, t)) in rows.iter().enumerate() {
            let _ = write!(
                out,
                "{}{}:{:.3}ms/{:.1}",
                if i > 0 { "," } else { "" },
                mask_name(k.2),
                ms_per_frame(t.ns, f),
                per_frame(t.n, f)
            );
        }
    }
    out
}

/// The header of `gpu-lists.tsv`.
pub fn tsv_header() -> String {
    let mut out = "period\tqueue\tkind\tops\tn_per_frame\tms_per_frame\tus_mean\tus_max".to_owned();
    for name in OP_NAMES {
        let _ = write!(out, "\t{name}_per_frame");
    }
    out.push('\n');
    out
}

/// The `gpu-lists.tsv` rows of one period.
pub fn tsv_rows(period: u64, l: &Ledger) -> String {
    let f = l.frames.len() as u64;
    let mut out = String::new();
    for ((compute, kind, mask), t) in l.sorted() {
        let ops = if matches!(kind, Kind::Prologue | Kind::Passless) { mask_name(mask) } else { "-".to_owned() };
        let _ = write!(
            out,
            "{period}\t{}\t{}\t{ops}\t{:.2}\t{:.4}\t{:.2}\t{:.1}",
            if compute { "compute" } else { "direct" },
            kind.name(),
            per_frame(t.n, f),
            ms_per_frame(t.ns, f),
            if t.n == 0 { 0.0 } else { t.ns as f64 / 1e3 / t.n as f64 },
            t.max_ns as f64 / 1e3,
        );
        for n in t.ops {
            let _ = write!(out, "\t{:.2}", per_frame(n, f));
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
#[path = "tests_lists.rs"]
mod tests;
