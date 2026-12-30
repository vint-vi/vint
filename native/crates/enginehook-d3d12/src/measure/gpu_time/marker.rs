//! GPU time per engine pass of the measuring build: the pure part (the key,
//! the ranking and the report text). The cursor that places the timestamps is
//! [`super::program::Cursor`]; the device part is `marker_on` (fed by
//! `program_on`, whose blocks carry the timestamps).
//!
//! The title writes its own pass markers on its lists (console slot
//! `Write32BitValueBottomOfPipeX`, `console/list/markers.rs`): a 32-bit value
//! (a pass-name hash, or the frame value at frame begin) into one of the 18
//! marker cells of the frame. An **engine pass** is the stretch of one list
//! from one marker write to the next (or to a label cut or the list's close),
//! keyed by the list's queue kind and the marker value that list recorded
//! last. Work recorded before a list's first marker is the pass `none`
//! (full tier) or a `phase:<n>` or `unmarked/..` row (partial tier, [`super::unmarked`],
//! whose ledger this ranking holds with the gaps between lists).
//!
//! A pass shares the program block of its list: its two timestamps are run
//! boundaries too, so no query is added beyond one per marker write. Pass
//! time minus the runs inside it is the pass's **outside-programs** time:
//! clears, barriers, copies, resolves and whatever the driver does between
//! the marker and the first call. It is summed over the passes whose runs
//! all have their time (program runs are stamped only in sampled detail
//! generations, `gpu_time::program`).
//!
//! Timestamps bracket an interval of the list, not exclusive cost: passes of
//! lists that overlap on the GPU (async compute) are each counted whole.

use std::collections::HashMap;
use std::fmt::Write as _;

use super::pass::{ms_per_s, per_s};
use super::program::{id_token, ms_per_frame};
use super::tally::{Counts, Totals as Tally};
use super::unmarked::{Head, Ledger, Stretch, What};
use super::work::Stats;
use super::Work;

/// Marker cells per frame in the title's block (`3 x 18` u32).
pub const CELLS: u64 = 18;
/// Keys one period holds; a span of a further key is summed in
/// [`PassRanking::dropped_ns`].
pub const KEYS: usize = 1024;
/// Programs named per TSV row.
pub const INSIDE: usize = 3;

/// One marker write as the list recorded it: the cell inside the frame's 18
/// and the value.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Marker {
    pub cell: u8,
    pub value: u32,
}

impl Marker {
    /// The marker written `offset` bytes into the title's block.
    pub fn at(offset: u64, value: u32) -> Self {
        Self { cell: ((offset / 4) % CELLS) as u8, value }
    }
}

/// One finished engine pass of a list: its key, its two timestamp indices in
/// the list's block and its runs (`first_run..first_run + runs` of the
/// generation's run list).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PassSpan {
    pub compute_list: bool,
    /// The marker current on the list (`None`: before its first write).
    pub marker: Option<Marker>,
    /// Opened by a marker write (not by a label cut's continuation or by
    /// work before the first marker).
    pub written: bool,
    pub begin: u16,
    pub end: u16,
    pub first_run: u32,
    pub runs: u32,
    /// The pass's pipeline-statistics query in the block (`gpu_time::work`;
    /// `None`: a compute list or no query left).
    pub stats: Option<u16>,
    /// The list's ordinal in its frame (1-based by first call; 0 unknown):
    /// splits the passes before a list's first marker.
    pub list: u8,
}

/// What the ranking sums a pass under.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PassKey {
    pub compute_list: bool,
    /// The marker value (`None`: no marker yet on the list).
    pub value: Option<u32>,
    /// The list ordinal for `value: None` (0 otherwise).
    pub list: u8,
}

impl PassKey {
    fn of(span: &PassSpan) -> Self {
        let value = span.marker.map(|m| m.value);
        Self { compute_list: span.compute_list, value, list: if value.is_none() { span.list } else { 0 } }
    }
}

/// Presented frames a period tells apart.
const FRAME_BITS: usize = 2048;

/// The presented frames a key was seen in, as a bit per frame number.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frames([u64; FRAME_BITS / 64]);

impl Default for Frames {
    fn default() -> Self {
        Self([0; FRAME_BITS / 64])
    }
}

impl Frames {
    pub fn add(&mut self, frame: u64) {
        let bit = (frame % FRAME_BITS as u64) as usize;
        self.0[bit / 64] |= 1 << (bit % 64);
    }

    pub fn merge(&mut self, other: &Frames) {
        for (a, b) in self.0.iter_mut().zip(other.0.iter()) {
            *a |= *b;
        }
    }

    pub fn count(&self) -> u64 {
        self.0.iter().map(|w| u64::from(w.count_ones())).sum()
    }
}

/// One run inside a pass as the scan hands it over: its host pipeline, work
/// kind, calls and GPU nanoseconds (`None`: its timestamps were torn).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RunTime {
    pub pipeline: usize,
    pub work: Work,
    pub calls: u32,
    pub ns: Option<u64>,
}

/// The totals of one key over a period.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PassTotals {
    /// GPU nanoseconds between the pass's two timestamps.
    pub ns: u64,
    /// GPU nanoseconds of the runs inside.
    pub program_ns: u64,
    /// GPU nanoseconds of the passes whose runs all have their time (the
    /// base of [`Self::outside_ns`]).
    pub timed_ns: u64,
    /// Passes a marker write opened.
    pub calls: u64,
    /// Timed stretches (a label cut splits a pass in two).
    pub spans: u64,
    /// The longest single stretch.
    pub max_ns: u64,
    /// Draw, dispatch and indirect-execute calls inside.
    pub draws: u64,
    pub dispatches: u64,
    pub indirect: u64,
    /// The marker cells the value was written to, one bit each.
    pub cells: u32,
    pub frames: Frames,
    /// GPU nanoseconds per host pipeline inside.
    pub inside: HashMap<usize, u64>,
    /// Pipeline statistics of the stretches that had a query, their GPU
    /// nanoseconds and count (`gpu_time::work`).
    pub stats: Stats,
    pub stats_ns: u64,
    pub stats_spans: u64,
    /// The mesh executes of its stretches in statistics generations.
    pub tally: Tally,
}

impl PassTotals {
    /// Pass time outside every program.
    pub fn outside_ns(&self) -> u64 {
        self.timed_ns.saturating_sub(self.program_ns)
    }

    fn merge(&mut self, other: &PassTotals) {
        self.ns += other.ns;
        self.program_ns += other.program_ns;
        self.timed_ns += other.timed_ns;
        self.calls += other.calls;
        self.spans += other.spans;
        self.max_ns = self.max_ns.max(other.max_ns);
        self.draws += other.draws;
        self.dispatches += other.dispatches;
        self.indirect += other.indirect;
        self.cells |= other.cells;
        self.frames.merge(&other.frames);
        for (pipeline, ns) in &other.inside {
            *self.inside.entry(*pipeline).or_default() += ns;
        }
        self.stats.add(&other.stats);
        self.stats_ns += other.stats_ns;
        self.stats_spans += other.stats_spans;
        self.tally.merge(&other.tally);
    }
}

/// The finished engine passes of one period, summed per key.
#[derive(Debug, Default)]
pub struct PassRanking {
    by_key: HashMap<PassKey, PassTotals>,
    /// Spans of keys past [`KEYS`] and their GPU nanoseconds.
    pub dropped: u64,
    pub dropped_ns: u64,
    /// [`Self::dropped_ns`] on direct and on compute lists.
    dropped_queue: [u64; 2],
    /// The time outside every marker (partial tier).
    pub unmarked: Ledger,
    /// Marker writes with no timestamp left in the list's block.
    pub overflow: u64,
    /// Spans whose timestamps never arrived or were torn.
    pub lost: u64,
}

/// One row of the report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PassRow {
    pub compute_list: bool,
    /// `0x<value>`, `none#<list>` (no marker yet on the frame's list
    /// `<list>`; `none` when unknown) or `varying` (the
    /// values seen once in the period, e.g. the frame value, summed).
    pub marker: String,
    pub totals: PassTotals,
}

impl PassRanking {
    /// Adds one finished pass of `ns` GPU nanoseconds closed in presented
    /// frame `frame`, with its runs.
    pub fn add(&mut self, span: &PassSpan, ns: u64, frame: u64, runs: impl Iterator<Item = RunTime>) {
        let key = PassKey::of(span);
        if self.by_key.len() >= KEYS && !self.by_key.contains_key(&key) {
            self.dropped += 1;
            self.dropped_ns += ns;
            self.dropped_queue[usize::from(key.compute_list)] += ns;
            return;
        }
        let t = self.by_key.entry(key).or_default();
        t.ns += ns;
        t.calls += u64::from(span.written);
        t.spans += 1;
        t.max_ns = t.max_ns.max(ns);
        if let Some(m) = span.marker {
            t.cells |= 1 << (u32::from(m.cell) % 32);
        }
        t.frames.add(frame);
        let mut all_timed = true;
        for run in runs {
            let calls = u64::from(run.calls);
            match run.work {
                Work::Draw => t.draws += calls,
                Work::Dispatch => t.dispatches += calls,
                Work::Indirect => t.indirect += calls,
                Work::None => {}
            }
            match run.ns {
                Some(run_ns) => {
                    t.program_ns += run_ns;
                    *t.inside.entry(run.pipeline).or_default() += run_ns;
                }
                None => all_timed = false,
            }
        }
        if all_timed {
            t.timed_ns += ns;
        }
    }

    /// Adds one stretch read from the list parts' own timestamps: the head of
    /// a label cut's far side to the pass it continues, anything else to the
    /// unmarked ledger.
    pub fn add_stretch(&mut self, compute_list: bool, s: &Stretch) {
        let What::Head(Head { carried: marker @ Some(_), .. }) = s.what else {
            self.unmarked.add(compute_list, s);
            return;
        };
        self.add(&head_span(compute_list, marker), s.ns, s.frame, std::iter::empty());
    }

    /// The pipeline statistics of one pass [`Self::add`] just summed (a key
    /// past [`KEYS`] is ignored, as its time was).
    pub fn add_stats(&mut self, span: &PassSpan, ns: u64, stats: &Stats) {
        if let Some(t) = self.by_key.get_mut(&PassKey::of(span)) {
            t.stats.add(stats);
            t.stats_ns += ns;
            t.stats_spans += 1;
        }
    }

    /// The mesh executes a pass counted (`gpu_time::tally`), `programs` being
    /// the pipelines they ran; a key past [`KEYS`] is ignored, as its time was.
    pub fn add_counts(&mut self, span: &PassSpan, counts: &Counts, programs: &[(usize, u32)]) {
        if let Some(t) = self.by_key.get_mut(&PassKey::of(span)) {
            t.tally.add(counts, programs);
        }
    }

    /// What the head of a direct list part counted, and its statistics over
    /// `ns` (its time is added by [`Self::add_stretch`]): to the pass it
    /// continues, else to the unmarked ledger.
    pub fn add_head(&mut self, head: &Head, counts: &Counts, programs: &[(usize, u32)], stats: Option<(u64, Stats)>) {
        if head.carried.is_none() {
            self.unmarked.add_work(head, counts, programs, stats);
            return;
        }
        let span = head_span(false, head.carried);
        self.add_counts(&span, counts, programs);
        if let Some((ns, stats)) = stats {
            self.add_stats(&span, ns, &stats);
        }
    }

    /// GPU nanoseconds of every pass on lists of the given kind.
    pub fn queue_ns(&self, compute_list: bool) -> u64 {
        self.by_key.iter().filter(|(k, _)| k.compute_list == compute_list).map(|(_, t)| t.ns).sum()
    }

    /// GPU nanoseconds every row of the given queue kind stands for: the
    /// passes, the dropped keys and the unmarked ledger.
    pub fn accounted_ns(&self, compute_list: bool) -> u64 {
        self.queue_ns(compute_list) + self.dropped_queue[usize::from(compute_list)] + self.unmarked.queue_ns(compute_list)
    }

    /// GPU nanoseconds of every pass (dropped keys included).
    pub fn total_ns(&self) -> u64 {
        self.by_key.values().map(|t| t.ns).sum::<u64>() + self.dropped_ns
    }

    /// Timed stretches of every key.
    pub fn spans(&self) -> u64 {
        self.by_key.values().map(|t| t.spans).sum()
    }

    /// Distinct marker values (and `none`) per queue kind.
    pub fn keys(&self) -> usize {
        self.by_key.len()
    }

    /// The rows by GPU time, most first. A value written once in the whole
    /// period is not a pass name (the frame value changes every frame): those
    /// are summed into one `varying` row per queue kind (a label cut may have
    /// split its pass into several stretches).
    pub fn rows(&self) -> Vec<PassRow> {
        let mut rows = Vec::new();
        let mut varying: [Option<PassTotals>; 2] = [None, None];
        for (key, t) in &self.by_key {
            match key.value {
                Some(_) if t.calls <= 1 => {
                    varying[usize::from(key.compute_list)].get_or_insert_with(Default::default).merge(t);
                }
                Some(value) => rows.push(PassRow { compute_list: key.compute_list, marker: format!("{value:#010x}"), totals: t.clone() }),
                None if key.list == 0 => rows.push(PassRow { compute_list: key.compute_list, marker: "none".to_owned(), totals: t.clone() }),
                None => rows.push(PassRow { compute_list: key.compute_list, marker: format!("none#{}", key.list), totals: t.clone() }),
            }
        }
        for (compute_list, totals) in varying.into_iter().enumerate() {
            if let Some(totals) = totals {
                rows.push(PassRow { compute_list: compute_list == 1, marker: "varying".to_owned(), totals });
            }
        }
        by_time(&mut rows);
        rows
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

/// The far side of a label cut as a stretch of `marker`'s pass.
fn head_span(compute_list: bool, marker: Option<Marker>) -> PassSpan {
    PassSpan { compute_list, marker, written: false, begin: 0, end: 0, first_run: 0, runs: 0, stats: None, list: 0 }
}

/// Sorts rows by GPU time, most first.
pub fn by_time(rows: &mut [PassRow]) {
    rows.sort_by(|a, b| {
        b.totals.ns.cmp(&a.totals.ns).then_with(|| a.marker.cmp(&b.marker)).then(a.compute_list.cmp(&b.compute_list))
    });
}

fn queue_name(compute_list: bool) -> &'static str {
    if compute_list {
        "compute"
    } else {
        "direct"
    }
}

/// The [`INSIDE`] programs with the most GPU time inside a pass, as
/// `(id token, nanoseconds)`; `name` maps a host pipeline to its stage ids.
pub fn inside_top(t: &PassTotals, name: &impl Fn(usize) -> String) -> Vec<(String, u64)> {
    let mut merged: HashMap<String, u64> = HashMap::new();
    for (pipeline, ns) in &t.inside {
        *merged.entry(id_token(&name(*pipeline))).or_default() += ns;
    }
    let mut all: Vec<_> = merged.into_iter().collect();
    all.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    all.truncate(INSIDE);
    all
}

fn per_frame(n: u64, frames: u64) -> f64 {
    if frames == 0 {
        return 0.0;
    }
    n as f64 / frames as f64
}

fn share(part: u64, whole: u64) -> f64 {
    if whole == 0 {
        return 0.0;
    }
    100.0 * part as f64 / whole as f64
}

/// What the report line compares the passes with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Coverage {
    /// GPU nanoseconds the direct queue's timed executes took (`gpu/direct`).
    pub direct_busy_ns: u64,
    /// The same for the async compute queues (`gpu/compute`).
    pub compute_busy_ns: u64,
    /// Presented frames of the period (the per-frame divisor).
    pub presented: u64,
    /// Those whose direct passes carried statistics queries
    /// (`work::stats_frame`; the statistics' per-frame divisor).
    pub stats_frames: u64,
}

/// The one `gpu-engine-pass` line of a period: the totals, then the `top`
/// rows as `<D|C>:<marker>=<ms/frame>ms,<draws>d,<dispatches>c,<indirect>i`
/// per presented frame (`D` direct list, `C` compute list).
pub fn report_line(r: &PassRanking, rows: &[PassRow], top: usize, c: &Coverage, elapsed_ns: u64) -> String {
    let (direct, compute) = (r.queue_ns(false), r.queue_ns(true));
    let frames = c.presented;
    let mut out = format!(
        "gpu-engine-pass ms_per_frame={:.3} direct_ms_per_frame={:.3} compute_ms_per_frame={:.3} direct_busy_ms_per_frame={:.3} compute_busy_ms_per_frame={:.3} cover_direct={:.1} cover_compute={:.1} accounted_direct={:.1} accounted_compute={:.1} keys={} dropped={} overflow={} lost={} spans_per_s={:.0} frames={frames} seconds={:.2} top=",
        ms_per_frame(r.total_ns(), frames),
        ms_per_frame(direct, frames),
        ms_per_frame(compute, frames),
        ms_per_frame(c.direct_busy_ns, frames),
        ms_per_frame(c.compute_busy_ns, frames),
        share(direct, c.direct_busy_ns),
        share(compute, c.compute_busy_ns),
        share(r.accounted_ns(false), c.direct_busy_ns),
        share(r.accounted_ns(true), c.compute_busy_ns),
        r.keys(),
        r.dropped,
        r.overflow,
        r.lost,
        per_s(r.spans(), elapsed_ns),
        elapsed_ns as f64 / 1e9,
    );
    if rows.is_empty() {
        out.push_str("none");
    }
    for (i, row) in rows.iter().take(top).enumerate() {
        let t = &row.totals;
        let _ = write!(
            out,
            "{}{}:{}={:.3}ms,{:.0}d,{:.0}c,{:.0}i",
            if i > 0 { " " } else { "" },
            if row.compute_list { 'C' } else { 'D' },
            row.marker,
            ms_per_frame(t.ns, frames),
            per_frame(t.draws, frames),
            per_frame(t.dispatches, frames),
            per_frame(t.indirect, frames),
        );
    }
    out
}

/// The header of `gpu-passes.tsv`.
pub const TSV_HEADER: &str = "period\trank\tmarker\tqueue\tcells\tframes_seen\tpasses_per_frame\tms_per_frame\tms_per_s\tmax_ms\toutside_ms_per_frame\tprograms_ms_per_frame\tdraws_per_frame\tdispatches_per_frame\tindirect_per_frame\ttop1\ttop1_ms\ttop2\ttop2_ms\ttop3\ttop3_ms\n";

/// One `gpu-passes.tsv` row of period `period`; per-frame figures divide by
/// the period's presented frames `frames`.
pub fn tsv_row(period: u64, rank: usize, row: &PassRow, elapsed_ns: u64, frames: u64, name: &impl Fn(usize) -> String) -> String {
    let t = &row.totals;
    let mut out = String::new();
    let _ = write!(
        out,
        "{period}\t{rank}\t{}\t{}\t{:#x}\t{}\t{:.2}\t{:.4}\t{:.3}\t{:.4}\t{:.4}\t{:.4}\t{:.1}\t{:.1}\t{:.1}",
        row.marker,
        queue_name(row.compute_list),
        t.cells,
        t.frames.count(),
        per_frame(t.calls, frames),
        ms_per_frame(t.ns, frames),
        ms_per_s(t.ns, elapsed_ns),
        t.max_ns as f64 / 1e6,
        ms_per_frame(t.outside_ns(), frames),
        ms_per_frame(t.program_ns, frames),
        per_frame(t.draws, frames),
        per_frame(t.dispatches, frames),
        per_frame(t.indirect, frames),
    );
    let top = inside_top(t, name);
    for i in 0..INSIDE {
        match top.get(i) {
            Some((id, ns)) => {
                let _ = write!(out, "\t{id}\t{:.4}", ms_per_frame(*ns, frames));
            }
            None => out.push_str("\t\t"),
        }
    }
    out.push('\n');
    out
}

/// The `gpu-passes.tsv` text of one period: the first `limit` of `rows`
/// (every row of `r`, by time), then per queue kind that was busy `rest`
/// (the rows past the limit and the dropped keys, when there are any) and
/// `unexplained` (busy time minus every row; negative when more was read
/// than the busy counter got in the period). A queue's rows add up to its
/// busy time.
pub fn tsv(period: u64, r: &PassRanking, rows: &[PassRow], limit: usize, c: &Coverage, elapsed_ns: u64, name: &impl Fn(usize) -> String) -> String {
    let (shown, past) = rows.split_at(limit.min(rows.len()));
    let mut out = String::new();
    for (rank, row) in shown.iter().enumerate() {
        out.push_str(&tsv_row(period, rank + 1, row, elapsed_ns, c.presented, name));
    }
    let mut rank = shown.len();
    for (compute_list, busy) in [(false, c.direct_busy_ns), (true, c.compute_busy_ns)] {
        let accounted = r.accounted_ns(compute_list);
        let rest = past.iter().filter(|row| row.compute_list == compute_list).map(|row| row.totals.ns).sum::<u64>()
            + r.dropped_queue[usize::from(compute_list)];
        for (marker, ns, wanted) in
            [("rest", rest as i64, rest > 0), ("unexplained", busy as i64 - accounted as i64, busy > 0 || accounted > 0)]
        {
            if !wanted {
                continue;
            }
            rank += 1;
            let ms = ns as f64 / 1e6;
            let _ = write!(
                out,
                "{period}\t{rank}\t{marker}\t{}\t0x0\t0\t0.00\t{:.4}\t{:.3}\t0.0000\t0.0000\t0.0000\t0.0\t0.0\t0.0",
                queue_name(compute_list),
                if c.presented == 0 { 0.0 } else { ms / c.presented as f64 },
                if elapsed_ns == 0 { 0.0 } else { ms * 1e9 / elapsed_ns as f64 },
            );
            out.push_str(&"\t".repeat(2 * INSIDE));
            out.push('\n');
        }
    }
    out
}

#[cfg(test)]
#[path = "tests_marker.rs"]
mod tests;
