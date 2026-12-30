//! What the title's own barriers are for (partial telemetry tier): every
//! record and every `Barrier` call of a statistics generation, sorted by what
//! the list itself proves, and the work that stands beside each label wait
//! and write inside its native list part. Written to `gpu-barriers.tsv`.
//! Plain arithmetic over the records; nothing reads it to decide anything.
//!
//! A list proves only what it recorded. Shaders index the descriptor heap, so
//! whether a resource was written or read by the work between two barriers is
//! not known here: such a record is `depend` or `uav-order`, never redundant.
//!
//! Records (`Record`):
//!
//! - `chain`: no work since the list's previous barrier on the same resource
//!   and range, so the two could be one; `round-trip` when the second one
//!   also undoes the first.
//! - `activate`: from `UNDEFINED` or `NO_ACCESS` (the first use of a texture
//!   the console places in shared memory).
//! - `read-read`: neither side writes and the layout stays; `read-layout`:
//!   neither side writes, the layout changes.
//! - `uav-order`: unordered access on both sides.
//! - `depend`: one side writes.
//!
//! Calls (`Call`), each in one class: `idle` had no work since the list's
//! previous call (the two are one drain), `first` stands before any work of
//! its list, `spare` holds only chain, round-trip and read-read records after
//! work (a drain nothing asks for), `uav-only` only those and ordering ones,
//! `needed` anything else. `wide` counts, besides, the calls whose sync before
//! names a graphics stage when the list ran only dispatches since its last one.
//!
//! One presented frame in [`LIST_EVERY`] is also written whole, record by
//! record, to `gpu-barrier-list.tsv` ([`Line`]). A read-to-read record there is
//! not useless by itself: it may carry an earlier wait on to another stage.

use std::collections::{BTreeMap, HashMap};

use super::unmarked::Ops;

const UNORDERED: u32 = 0x10;
/// `D3D12_BARRIER_ACCESS` bits that write: render target, unordered, depth
/// write, stream output, copy and resolve destination, structure write.
const WRITES: u32 = 0x8 | UNORDERED | 0x20 | 0x100 | 0x400 | 0x1000 | 0x8000;
const NO_ACCESS: u32 = 0x8000_0000;
const UNDEFINED: u32 = u32::MAX;
/// `D3D12_BARRIER_SYNC` bits that name graphics work: all, draw, index input,
/// vertex, pixel, depth, render target, all shading.
const GRAPHICS: u32 = 0x1 | 0x2 | 0x4 | 0x8 | 0x10 | 0x20 | 0x40 | 0x1000;

/// One barrier as the title built it. A buffer has no layout and no range.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Shape {
    pub resource: usize,
    pub sync: [u32; 2],
    pub access: [u32; 2],
    pub layout: [u32; 2],
    pub range: [u32; 6],
    pub flags: u32,
}

/// Presented frames per listed frame; a multiple of `work::STATS_EVERY`.
pub const LIST_EVERY: u64 = 2048;

/// Whether the lists of presented frame `presented` keep their records.
pub fn listed_frame(presented: u64) -> bool {
    presented != 0 && presented % LIST_EVERY == 0
}

/// One record of a listed frame and where its call stands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Line {
    /// The native list part (`frame_on::open`).
    pub part: u64,
    /// The call's number in the list, the work commands before it and the
    /// kinds of work since the call before.
    pub call: u32,
    pub work: u32,
    pub since: Ops,
    pub phase: u32,
    /// The engine pass open on the list: marker cell and value.
    pub marker: Option<(u8, u32)>,
    pub row: Row,
    pub shape: Shape,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Row {
    Chain,
    RoundTrip,
    Activate,
    ReadRead,
    ReadLayout,
    UavOrder,
    Depend,
    CallIdle,
    CallFirst,
    CallSpare,
    CallUavOnly,
    CallNeeded,
    CallWide,
    /// A list of barriers alone; units: its calls.
    ListBare,
    /// A wait on this label; units: work of the part before it.
    LabelWait(u8),
    /// A write of this label; units: work of the part after it.
    LabelWrite(u8),
}

impl Row {
    fn name(self) -> String {
        match self {
            Row::Chain => "record/chain".into(),
            Row::RoundTrip => "record/round-trip".into(),
            Row::Activate => "record/activate".into(),
            Row::ReadRead => "record/read-read".into(),
            Row::ReadLayout => "record/read-layout".into(),
            Row::UavOrder => "record/uav-order".into(),
            Row::Depend => "record/depend".into(),
            Row::CallIdle => "call/idle".into(),
            Row::CallFirst => "call/first".into(),
            Row::CallSpare => "call/spare".into(),
            Row::CallUavOnly => "call/uav-only".into(),
            Row::CallNeeded => "call/needed".into(),
            Row::CallWide => "call/wide".into(),
            Row::ListBare => "list/barriers-only".into(),
            Row::LabelWait(label) => format!("label-wait/{label}"),
            Row::LabelWrite(label) => format!("label-write/{label}"),
        }
    }
}

/// Events and units per (compute queue, render phase, row).
pub type Totals = BTreeMap<(bool, u32, Row), (u64, u64)>;

struct Last {
    work: u32,
    access: u32,
    layout: u32,
}

/// One recording of one list.
#[derive(Default)]
pub struct ListCensus {
    compute: bool,
    /// Work commands so far, and at the part's start and the last call.
    work: u32,
    part_at: u32,
    call_at: Option<u32>,
    calls: u32,
    /// The render phase of the last call.
    phase: u32,
    /// Kinds of work since the last call.
    since: Ops,
    last: HashMap<(usize, [u32; 6]), Last>,
    /// The part's label writes: phase, label, work at the write.
    writes: Vec<(u32, u8, u32)>,
    rows: Totals,
    /// The records of a listed frame, the part and the marker they stand in.
    lines: Option<Vec<Line>>,
    place: (u64, Option<(u8, u32)>),
}

impl ListCensus {
    pub fn begin(&mut self, compute: bool) {
        *self = Self { compute, ..Self::default() };
    }

    /// Keeps every record of this generation (a listed frame).
    pub fn keep_lines(&mut self) {
        self.lines = Some(Vec::new());
    }

    /// The native part and the engine pass the next call stands in.
    pub fn place(&mut self, part: u64, marker: Option<(u8, u32)>) {
        self.place = (part, marker);
    }

    /// The records kept, and whether the list is a compute one.
    pub fn take_lines(&mut self) -> Option<(bool, Vec<Line>)> {
        self.lines.take().map(|lines| (self.compute, lines))
    }

    fn add(&mut self, phase: u32, row: Row, units: u64) {
        let at = self.rows.entry((self.compute, phase, row)).or_default();
        at.0 += 1;
        at.1 += units;
    }

    /// One recorded command; a barrier or a query is no work.
    pub fn command(&mut self, op: Ops) {
        if op != Ops::BARRIER && op != Ops::QUERY {
            self.work += 1;
            self.since.0 |= op.0;
        }
    }

    fn sort(&mut self, b: &Shape) -> Row {
        let last = Last { work: self.work, access: b.access[0], layout: b.layout[0] };
        let earlier = self.last.insert((b.resource, b.range), last);
        if let Some(earlier) = earlier.filter(|e| e.work == self.work) {
            let undone = earlier.access == b.access[1] && earlier.layout == b.layout[1];
            return if undone { Row::RoundTrip } else { Row::Chain };
        }
        // Access 0 is `COMMON`: any access, writes among them.
        let writes = |access: u32| access == 0 || access & WRITES != 0;
        if b.layout[0] == UNDEFINED || b.access[0] == NO_ACCESS {
            Row::Activate
        } else if b.access == [UNORDERED; 2] && b.layout[0] == b.layout[1] {
            Row::UavOrder
        } else if writes(b.access[0]) || writes(b.access[1]) {
            Row::Depend
        } else if b.layout[0] == b.layout[1] {
            Row::ReadRead
        } else {
            Row::ReadLayout
        }
    }

    /// One `Barrier` call of the title.
    pub fn call(&mut self, phase: u32, barriers: impl Iterator<Item = Shape>) {
        let (mut spare, mut order, mut wide, mut any) = (true, true, false, false);
        for b in barriers {
            any = true;
            let row = self.sort(&b);
            let free = matches!(row, Row::Chain | Row::RoundTrip | Row::ReadRead);
            spare &= free;
            order &= free || row == Row::UavOrder;
            wide |= b.sync[0] & GRAPHICS != 0;
            self.add(phase, row, 0);
            if let Some(lines) = &mut self.lines {
                let (part, marker) = self.place;
                lines.push(Line { part, call: self.calls, work: self.work, since: self.since, phase, marker, row, shape: b });
            }
        }
        if !any {
            return;
        }
        let call = match self.call_at {
            Some(at) if at == self.work => Row::CallIdle,
            None if self.work == 0 => Row::CallFirst,
            _ if spare => Row::CallSpare,
            _ if order => Row::CallUavOnly,
            _ => Row::CallNeeded,
        };
        self.add(phase, call, 0);
        if wide && !self.compute && self.since == Ops::DISPATCH {
            self.add(phase, Row::CallWide, 0);
        }
        self.call_at = Some(self.work);
        self.calls += 1;
        self.phase = phase;
        self.since = Ops::default();
    }

    pub fn label_wait(&mut self, phase: u32, label: u8) {
        self.add(phase, Row::LabelWait(label), u64::from(self.work - self.part_at));
    }

    pub fn label_write(&mut self, phase: u32, label: u8) {
        self.writes.push((phase, label, self.work));
    }

    /// The native part ends (a label cut or the list's close).
    pub fn part_end(&mut self) {
        for (phase, label, at) in std::mem::take(&mut self.writes) {
            self.add(phase, Row::LabelWrite(label), u64::from(self.work - at));
        }
        self.part_at = self.work;
    }

    /// The list closes: its rows go into `totals`.
    pub fn close(&mut self, totals: &mut Totals) {
        self.part_end();
        if self.work == 0 && self.calls != 0 {
            self.add(self.phase, Row::ListBare, u64::from(self.calls));
        }
        for (key, (events, units)) in std::mem::take(&mut self.rows) {
            let at = totals.entry(key).or_default();
            at.0 += events;
            at.1 += units;
        }
    }
}

pub const TSV_HEADER: &str = "period\tstats_frames\tqueue\tphase\trow\tevents\tunits\n";

/// The rows of one period (raw sums over its `frames` statistics frames).
pub fn tsv(period: u64, frames: u64, totals: &Totals) -> String {
    totals
        .iter()
        .map(|(&(compute, phase, row), &(events, units))| {
            let queue = if compute { "compute" } else { "direct" };
            format!("{period}\t{frames}\t{queue}\t{phase}\t{}\t{events}\t{units}\n", row.name())
        })
        .collect()
}

/// `b` rows are records; `r` rows describe a resource; an `x` row is a part at
/// its execute, in queue order. Columns after `resource` are empty on `x`.
pub const LIST_HEADER: &str = "row\tframe\tqueue\tpart\tcall\twork\tsince\tphase\tmarker\tclass\tresource\tsync\taccess\tlayout\trange\tflags\n";

/// The `b` rows of one list closed at presented frame `frame`.
pub fn list_tsv(frame: u64, compute: bool, lines: &[Line]) -> String {
    use std::fmt::Write as _;
    let queue = if compute { "compute" } else { "direct" };
    let mut out = String::new();
    for l in lines {
        let marker = l.marker.map_or(String::new(), |(cell, value)| format!("{cell}:{value:#x}"));
        let ([sb, sa], [ab, aa], [lb, la], b) = (l.shape.sync, l.shape.access, l.shape.layout, &l.shape);
        let range = b.range.map(|v| (v as i32).to_string()).join(",");
        let _ = writeln!(
            out,
            "b\t{frame}\t{queue}\t{}\t{}\t{}\t{}\t{}\t{marker}\t{}\t{:#x}\t{sb:#x}>{sa:#x}\t{ab:#x}>{aa:#x}\t{}>{}\t{range}\t{}",
            l.part, l.call, l.work, l.since.name(), l.phase, l.row.name(), b.resource, lb as i32, la as i32, b.flags
        );
    }
    out
}

#[cfg(test)]
#[path = "tests_barriers.rs"]
mod tests;
