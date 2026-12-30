//! Per-pass GPU time of the measuring build: the pure part (the list cursor
//! that decides where a timestamp goes, and the ranking of finished spans).
//!
//! A **span** is a stretch of one console list between two timestamps. A new
//! span starts at each render-target bind (`OMSetRenderTargets`), at each
//! change of work kind (draw / dispatch / indirect execute) and, inside a
//! run of dispatches, at each compute pipeline change. Consecutive spans
//! share their boundary timestamp, so a list of `n` spans writes `n + 1`
//! timestamps into its block of [`PER_BLOCK`]; a list that needs more keeps
//! its last span open (`merged`). A label cut ends the open span in the
//! closing part, so the cross-queue wait between parts is never counted.
//!
//! Spans are keyed by list kind, work kind, render targets (resource size and
//! view format of each colour and the depth view) and the first pipeline the
//! span's work used. The ranking sums GPU nanoseconds per key.
//!
//! A work-kind or dispatch-pipeline split lands between two calls and makes
//! the GPU wait for the first, so only the full measuring tier records
//! spans, and only in lists that begin recording in one presented frame of
//! [`DETAIL_EVERY`](super::program::DETAIL_EVERY) (`pass_on::reserve`); the
//! report scales them to every frame (`sampled_frames=`).

use std::collections::HashMap;
use std::fmt::Write as _;

use super::Work;

/// Timestamps in one list's block.
pub const PER_BLOCK: u16 = 256;
/// The colour targets a bind covers.
pub const TARGETS: usize = 8;

/// One bound view: its resource's size and the view format.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Target {
    pub width: u32,
    pub height: u32,
    pub format: i32,
}

/// The bound render targets of a span. A handle no view create recorded is
/// a [`Target`] of size 0 and format `-1`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Targets {
    pub count: u8,
    pub colors: [Target; TARGETS],
    pub depth: Option<Target>,
}

/// What the ranking sums a span under.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct PassKey {
    pub compute_list: bool,
    pub work: Work,
    pub targets: Targets,
    /// The host pipeline of the span's first work item (0: none).
    pub pipeline: usize,
}

/// One finished span: its key, its work counts and its two timestamp
/// indices inside the list's block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PassSpan {
    pub key: PassKey,
    pub draws: u32,
    pub dispatches: u32,
    pub indirect: u32,
    pub begin: u16,
    pub end: u16,
}

impl PassSpan {
    fn has_work(&self) -> bool {
        self.key.work != Work::None
    }
}

/// The per-list state of one recording generation: which block it writes,
/// how many timestamps it wrote, the open span and the finished ones.
#[derive(Debug)]
pub struct Cursor {
    compute_list: bool,
    /// The block of this generation, once reserved.
    pub block: Option<(u32, u64)>,
    /// No block was free for this generation: it runs untimed.
    pub refused: bool,
    used: u16,
    open: Option<PassSpan>,
    targets: Targets,
    pipeline: usize,
    /// Finished spans of this generation.
    pub spans: Vec<PassSpan>,
    /// Boundaries not split for lack of timestamps in the block.
    pub merged: u32,
    /// Work items recorded with no open span (no block).
    pub untimed: u32,
    /// The generation is not a sampled one: it records no span by design.
    pub sampled_out: bool,
}

impl Cursor {
    pub fn new(compute_list: bool) -> Self {
        Self {
            compute_list,
            block: None,
            refused: false,
            used: 0,
            open: None,
            targets: Targets::default(),
            pipeline: 0,
            spans: Vec::new(),
            merged: 0,
            untimed: 0,
            sampled_out: false,
        }
    }

    /// Back to an empty generation (keeps the span vector's capacity).
    pub fn reset(&mut self) {
        self.block = None;
        self.refused = false;
        self.used = 0;
        self.open = None;
        self.targets = Targets::default();
        self.pipeline = 0;
        self.spans.clear();
        self.merged = 0;
        self.untimed = 0;
        self.sampled_out = false;
    }

    /// Whether the next event needs a block the cursor does not have yet.
    pub fn wants_block(&self) -> bool {
        self.block.is_none() && !self.refused
    }

    /// Timestamps written so far.
    pub fn used(&self) -> u16 {
        self.used
    }

    fn stamp(&mut self) -> u16 {
        let at = self.used;
        self.used += 1;
        at
    }

    fn fresh(&self, begin: u16) -> PassSpan {
        PassSpan {
            key: PassKey { compute_list: self.compute_list, work: Work::None, targets: self.targets, pipeline: 0 },
            draws: 0,
            dispatches: 0,
            indirect: 0,
            begin,
            end: begin,
        }
    }

    /// Opens a span (needs room for its begin and its end).
    fn begin(&mut self) -> Option<u16> {
        if self.block.is_none() || self.used + 2 > PER_BLOCK {
            return None;
        }
        let at = self.stamp();
        self.open = Some(self.fresh(at));
        Some(at)
    }

    /// Ends the open span and opens the next at the same timestamp, room
    /// permitting; otherwise the open span goes on (`merged`).
    fn split(&mut self) -> Option<u16> {
        if self.used + 2 > PER_BLOCK {
            self.merged += 1;
            return None;
        }
        let at = self.stamp();
        if let Some(mut done) = self.open.take() {
            done.end = at;
            self.spans.push(done);
        }
        self.open = Some(self.fresh(at));
        Some(at)
    }

    /// A render-target bind: the timestamp to write, if any.
    pub fn targets(&mut self, targets: Targets) -> Option<u16> {
        self.targets = targets;
        match self.open {
            Some(ref mut span) if !span.has_work() => {
                span.key.targets = targets;
                None
            }
            Some(_) => self.split(),
            None => self.begin(),
        }
    }

    /// A pipeline bind: remembered for the next work item.
    pub fn pipeline(&mut self, host: usize) {
        self.pipeline = host;
    }

    /// One work item of kind `work`: the timestamp to write, if any.
    pub fn work(&mut self, work: Work) -> Option<u16> {
        let stamp = match self.open {
            None => {
                let at = self.begin();
                if at.is_none() {
                    self.untimed += 1;
                    return None;
                }
                at
            }
            Some(span) if span.has_work() && (span.key.work != work || (work == Work::Dispatch && span.key.pipeline != self.pipeline)) => {
                self.split()
            }
            Some(_) => None,
        };
        let pipeline = self.pipeline;
        if let Some(span) = self.open.as_mut() {
            if !span.has_work() {
                span.key.work = work;
                span.key.pipeline = pipeline;
            }
            match work {
                Work::Draw => span.draws += 1,
                Work::Dispatch => span.dispatches += 1,
                Work::Indirect => span.indirect += 1,
                Work::None => {}
            }
        }
        stamp
    }

    /// Ends the open span (a label cut or the list's close): the timestamp
    /// to write, if a span was open. Its room was kept at its begin.
    pub fn end(&mut self) -> Option<u16> {
        let mut done = self.open.take()?;
        let at = self.stamp();
        done.end = at;
        self.spans.push(done);
        Some(at)
    }
}

/// Whether a block's resolved values arrived: its first and last of `used`.
pub fn block_ready(values: &[u64]) -> bool {
    matches!((values.first(), values.last()), (Some(first), Some(last)) if *first != 0 && *last != 0)
}

/// The totals of one key over a period.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PassTotals {
    pub ns: u64,
    pub spans: u64,
    pub draws: u64,
    pub dispatches: u64,
    pub indirect: u64,
}

/// The finished spans of one period, summed per key.
#[derive(Debug, Default)]
pub struct Ranking {
    by_key: HashMap<PassKey, PassTotals>,
    /// GPU nanoseconds per work kind: none, draw, dispatch, indirect.
    work_ns: [u64; 4],
    pub merged: u64,
    pub untimed: u64,
    pub lost: u64,
}

fn work_index(work: Work) -> usize {
    match work {
        Work::None => 0,
        Work::Draw => 1,
        Work::Dispatch => 2,
        Work::Indirect => 3,
    }
}

impl Ranking {
    /// Adds one finished span of `ns` GPU nanoseconds.
    pub fn add(&mut self, span: &PassSpan, ns: u64) {
        let totals = self.by_key.entry(span.key).or_default();
        totals.ns += ns;
        totals.spans += 1;
        totals.draws += u64::from(span.draws);
        totals.dispatches += u64::from(span.dispatches);
        totals.indirect += u64::from(span.indirect);
        self.work_ns[work_index(span.key.work)] += ns;
    }

    /// The `n` keys with the most GPU time, most first.
    pub fn top(&self, n: usize) -> Vec<(PassKey, PassTotals)> {
        let mut all: Vec<_> = self.by_key.iter().map(|(k, t)| (*k, *t)).collect();
        all.sort_by(|a, b| b.1.ns.cmp(&a.1.ns).then(b.1.spans.cmp(&a.1.spans)));
        all.truncate(n);
        all
    }

    /// GPU nanoseconds of work kind `work`.
    pub fn work_ns(&self, work: Work) -> u64 {
        self.work_ns[work_index(work)]
    }

    /// GPU nanoseconds of every span.
    pub fn total_ns(&self) -> u64 {
        self.work_ns.iter().sum()
    }

    /// Spans of every key.
    pub fn spans(&self) -> u64 {
        self.by_key.values().map(|t| t.spans).sum()
    }

    /// Scales the sampled generations of a period to all its frames: time,
    /// spans and work counts times `frames / detail`. Nothing when no
    /// detail frame was presented.
    pub fn scale(&mut self, frames: u64, detail: u64) {
        if detail == 0 || frames == detail {
            return;
        }
        let up = |n: u64| (u128::from(n) * u128::from(frames) / u128::from(detail)) as u64;
        for t in self.by_key.values_mut() {
            *t = PassTotals { ns: up(t.ns), spans: up(t.spans), draws: up(t.draws), dispatches: up(t.dispatches), indirect: up(t.indirect) };
        }
        for ns in &mut self.work_ns {
            *ns = up(*ns);
        }
    }

    pub fn clear(&mut self) {
        self.by_key.clear();
        self.work_ns = [0; 4];
        self.merged = 0;
        self.untimed = 0;
        self.lost = 0;
    }
}

/// Milliseconds per second of `ns` over `elapsed_ns`.
pub fn ms_per_s(ns: u64, elapsed_ns: u64) -> f64 {
    if elapsed_ns == 0 {
        return 0.0;
    }
    ns as f64 / 1e6 / (elapsed_ns as f64 / 1e9)
}

/// Events per second of `n` over `elapsed_ns`.
pub fn per_s(n: u64, elapsed_ns: u64) -> f64 {
    if elapsed_ns == 0 {
        return 0.0;
    }
    n as f64 / (elapsed_ns as f64 / 1e9)
}

fn target(out: &mut String, t: &Target) {
    if t.format < 0 {
        out.push('?');
    } else {
        let _ = write!(out, "{}x{}:fmt{}", t.width, t.height, t.format);
    }
}

/// `[WxH:fmtN,...]` of the colour targets.
pub fn colors_text(targets: &Targets) -> String {
    let mut out = String::from("[");
    for (i, t) in targets.colors.iter().take(usize::from(targets.count)).enumerate() {
        if i > 0 {
            out.push(',');
        }
        target(&mut out, t);
    }
    out.push(']');
    out
}

/// `WxH:fmtN` of the depth view, `none` without one.
pub fn depth_text(targets: &Targets) -> String {
    match &targets.depth {
        Some(t) => {
            let mut out = String::new();
            target(&mut out, t);
            out
        }
        None => "none".to_owned(),
    }
}

fn work_name(work: Work) -> &'static str {
    match work {
        Work::None => "other",
        Work::Draw => "draw",
        Work::Dispatch => "dispatch",
        Work::Indirect => "indirect",
    }
}

/// One `gpu-pass` line.
pub fn pass_line(rank: usize, key: &PassKey, t: &PassTotals, elapsed_ns: u64, pipeline: &str) -> String {
    format!(
        "gpu-pass rank={rank} ms_per_s={:.2} spans_per_s={:.1} draws={:.0} dispatches={:.0} indirect={:.0} list={} work={} targets={} depth={} first_pipeline={}",
        ms_per_s(t.ns, elapsed_ns),
        per_s(t.spans, elapsed_ns),
        per_s(t.draws, elapsed_ns),
        per_s(t.dispatches, elapsed_ns),
        per_s(t.indirect, elapsed_ns),
        if key.compute_list { "compute" } else { "direct" },
        work_name(key.work),
        colors_text(&key.targets),
        depth_text(&key.targets),
        pipeline,
    )
}

/// The `gpu-pass-total` line.
pub fn total_line(r: &Ranking, elapsed_ns: u64) -> String {
    format!(
        "gpu-pass-total ms_per_s={:.2} draw_ms={:.2} dispatch_ms={:.2} indirect_ms={:.2} other_ms={:.2} spans_per_s={:.1} merged={} untimed={} lost={} seconds={:.1}",
        ms_per_s(r.total_ns(), elapsed_ns),
        ms_per_s(r.work_ns(Work::Draw), elapsed_ns),
        ms_per_s(r.work_ns(Work::Dispatch), elapsed_ns),
        ms_per_s(r.work_ns(Work::Indirect), elapsed_ns),
        ms_per_s(r.work_ns(Work::None), elapsed_ns),
        per_s(r.spans(), elapsed_ns),
        r.merged,
        r.untimed,
        r.lost,
        elapsed_ns as f64 / 1e9,
    )
}

#[cfg(test)]
#[path = "tests_pass.rs"]
mod tests;
