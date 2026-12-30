//! Per-program GPU time of the full measuring tier: the pure part (the list
//! cursor that decides where a timestamp goes, the ranking and the report
//! text). The device part is `program_on`.
//!
//! A **run** is a stretch of one console list in which every draw, dispatch
//! or indirect execute used the same bound pipeline and the same work kind.
//! A pipeline or work-kind change starts a new run, so the time between two
//! boundaries belongs to the one program that was bound for all of its calls.
//! The timestamp is recorded right before the new run's first call, so the
//! barriers and state changes in between count against the program **before**
//! them, and the last run holds everything up to the list's close. A timestamp at every pipeline change lands between
//! draws and serializes them on the GPU, so run boundaries are stamped only
//! in **detail** generations: lists that begin recording in one presented
//! frame of [`DETAIL_EVERY`] (`program_on::reserve`). Other generations
//! track their runs on the CPU only (their call counts feed the engine
//! passes) and stamp nothing for them; the program report sums the detail
//! generations and scales them to every frame, labelled as sampled.
//!
//! In a detail generation a run is bracketed by two timestamps; consecutive
//! runs share their boundary timestamp. A list that needs more timestamps
//! than its block of [`PER_BLOCK`] holds leaves later changes unsplit: those
//! calls are counted in `overflow`, never attributed to the open run. A label
//! cut ends the open run in the closing part, so the cross-queue wait
//! between parts is never counted.
//!
//! Runs are summed per host pipeline while they are read; the report merges
//! the host pipelines that name the same stage ids into one program row.
//!
//! The same block also carries the **engine passes** ([`super::marker`]): the
//! stretch of the list between two of the title's own pass-marker writes,
//! every generation. A marker write ends the open run and the open pass at
//! one timestamp and opens the next pass there; the run that follows starts
//! at its own first call, so the clears, copies and barriers recorded before
//! it are pass time outside every program.
//!
//! And the **mesh runs** ([`super::mesh`]), every generation: one timestamp
//! where a run of consecutive mesh executes begins and one where it ends (at
//! the next other call, marker, label cut or the close). An ending mesh run
//! shares its timestamp with the boundary that ends it.

use std::collections::HashMap;
use std::fmt::Write as _;

use super::marker::{Marker, PassSpan};
use super::mesh::{MeshRun, MeshSpan};
use super::tally::Recorder;
use super::unmarked::{Head, MarkedHead};
use super::pass::{ms_per_s, per_s};
use super::Work;

/// Timestamps in one list's block.
pub const PER_BLOCK: u16 = 512;
/// One presented frame in this many records its program runs.
pub const DETAIL_EVERY: u64 = 60;
/// The timestamp index of a run tracked on the CPU only.
pub const UNTIMED: u16 = u16::MAX;
/// The pseudo pipeline of the time spent on raytracing acceleration-structure
/// builds and copies and the backend's injected decode passes (full tier).
pub const ACCEL_BUILD: usize = usize::MAX - 1;
/// The pseudo pipeline of the time spent on copies (full tier).
pub const COPY: usize = usize::MAX - 2;

/// The row id of a pseudo pipeline ([`ACCEL_BUILD`], [`COPY`]).
pub fn pseudo_name(host: usize) -> Option<&'static str> {
    match host {
        ACCEL_BUILD => Some("accel-build"),
        COPY => Some("copy"),
        _ => None,
    }
}

/// Whether lists that begin recording after `presented` frames are a detail
/// generation.
pub fn detail_frame(presented: u64) -> bool {
    presented % DETAIL_EVERY == 0
}

/// The detail frames among the presented frames `from..to`.
pub fn detail_frames(from: u64, to: u64) -> u64 {
    to.div_ceil(DETAIL_EVERY).saturating_sub(from.div_ceil(DETAIL_EVERY))
}

/// Whether a block's resolved values arrived: its first and last.
pub fn block_ready_values(values: &[u64]) -> bool {
    super::pass::block_ready(values)
}

/// One finished run: its pipeline, work kind, call count and the two
/// timestamp indices inside the list's block ([`UNTIMED`] for a run of a
/// generation that is not a detail one).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    pub pipeline: usize,
    pub work: Work,
    pub calls: u32,
    pub begin: u16,
    pub end: u16,
    /// The title's render phase at the run's first call (0: none or unread;
    /// [`Cursor::phase`]).
    pub phase: u32,
}

impl Run {
    /// Whether the run has timestamps.
    pub fn timed(&self) -> bool {
        self.begin != UNTIMED
    }
}

/// The per-list state of one recording generation.
#[derive(Debug, Default)]
pub struct Cursor {
    /// The block of this generation, once reserved.
    pub block: Option<(u32, u64)>,
    /// No block was free for this generation: it runs untimed.
    pub refused: bool,
    /// The refusal was the missing heap (not a full one).
    pub no_heap: bool,
    /// The generation stamps its program runs (module doc).
    pub detail: bool,
    used: u16,
    open: Option<Run>,
    pipeline: usize,
    /// The title's render phase for the runs that begin now: set before each
    /// call of a detail generation (`gpu_time::places`).
    pub phase: u32,
    /// Finished runs of this generation (capacity is kept across resets).
    pub runs: Vec<Run>,
    /// Calls not attributed for lack of timestamps in the block.
    pub overflow: u32,
    /// Calls of a detail generation recorded with no block at all.
    pub untimed: u32,
    /// The list records for an async compute queue (kept across resets).
    pub compute_list: bool,
    /// The marker the title last wrote on this generation.
    marker: Option<Marker>,
    open_pass: Option<PassSpan>,
    /// Finished engine passes of this generation.
    pub passes: Vec<PassSpan>,
    /// Marker writes that found no timestamp left in the block.
    pub pass_overflow: u32,
    /// Mesh executes of this generation ([`super::mesh`]), timed or not.
    pub mesh: Vec<MeshSpan>,
    /// The open run of consecutive mesh executes, and the finished ones.
    mesh_open: Option<MeshRun>,
    pub mesh_runs: Vec<MeshRun>,
    /// The generation brackets its passes with statistics queries (a direct
    /// list whose block has a statistics heap; `gpu_time::work`).
    pub stats_on: bool,
    /// The generation counts its mesh executes and takes statistics queries:
    /// a direct list that began recording in a statistics frame
    /// (`gpu_time::work`; set by the list's reset).
    pub counting: bool,
    /// Statistics queries used in the block.
    pub stats_used: u16,
    /// Query operations the list still has to record, in order.
    stats_ops: [StatsOp; 2],
    stats_n: u8,
    /// Mesh group-count samples used in the block.
    pub samples_used: u16,
    /// The list's ordinal in its frame (1-based; 0 unknown).
    pub ordinal: u8,
    /// The heads of this generation's parts that a timed marker write ended
    /// (partial tier).
    pub heads: Vec<MarkedHead>,
    /// The mesh executes of each stretch of a statistics generation
    /// (`gpu_time::tally`).
    pub tally: Recorder,
}

/// One statistics query operation a cursor asks its list to record.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StatsOp {
    #[default]
    None,
    Begin(u16),
    End(u16),
}

impl Cursor {
    pub fn new() -> Self {
        Self::default()
    }

    /// The cursor of a list of the given kind.
    pub fn for_list(compute_list: bool) -> Self {
        Self { compute_list, ..Self::default() }
    }

    /// Back to an empty generation (keeps the vectors' capacity).
    pub fn reset(&mut self) {
        self.block = None;
        self.refused = false;
        self.no_heap = false;
        self.detail = false;
        self.used = 0;
        self.open = None;
        self.pipeline = 0;
        self.phase = 0;
        self.runs.clear();
        self.overflow = 0;
        self.untimed = 0;
        self.marker = None;
        self.open_pass = None;
        self.passes.clear();
        self.pass_overflow = 0;
        self.mesh.clear();
        self.mesh_open = None;
        self.mesh_runs.clear();
        self.stats_on = false;
        self.counting = false;
        self.stats_used = 0;
        self.stats_n = 0;
        self.samples_used = 0;
        self.ordinal = 0;
        self.heads.clear();
        self.tally.reset();
    }

    fn push_op(&mut self, op: StatsOp) {
        // At most an end and a begin are pending between two drains.
        if usize::from(self.stats_n) < self.stats_ops.len() {
            self.stats_ops[usize::from(self.stats_n)] = op;
            self.stats_n += 1;
        }
    }

    /// The statistics query operations to record now, in order (drains them).
    pub fn take_stats(&mut self) -> [StatsOp; 2] {
        let ops = self.stats_ops;
        self.stats_ops = [StatsOp::None; 2];
        self.stats_n = 0;
        ops
    }

    /// Whether the next call needs a block the cursor does not have yet.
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

    /// The block's room for run and pass boundaries: an open mesh run keeps
    /// one timestamp for its end.
    fn limit(&self) -> u16 {
        PER_BLOCK - u16::from(self.mesh_open.is_some())
    }

    /// A boundary timestamp here with room kept for one end after it:
    /// `here` (already written by an ending mesh run) or a new one.
    fn boundary(&mut self, here: Option<u16>) -> Option<u16> {
        match here {
            Some(at) => (self.used < self.limit()).then_some(at),
            None => (self.used + 2 <= self.limit()).then(|| self.stamp()),
        }
    }

    /// Ends the open mesh run: its end timestamp (its room was kept).
    fn mesh_close(&mut self) -> Option<u16> {
        let mut run = self.mesh_open.take()?;
        run.end = self.stamp();
        self.mesh_runs.push(run);
        Some(run.end)
    }

    /// A pipeline bind: remembered for the next call.
    pub fn pipeline(&mut self, host: usize) {
        self.pipeline = host;
    }

    /// The marker the title last wrote on this generation.
    pub fn current(&self) -> Option<Marker> {
        self.marker
    }

    /// The host pipeline of the last bind (0: none yet).
    pub fn bound(&self) -> usize {
        self.pipeline
    }

    /// One call of kind `work` that is not a mesh execute: it ends the open
    /// mesh run. The timestamp to write, if any.
    pub fn work(&mut self, work: Work) -> Option<u16> {
        let here = self.mesh_close();
        self.call(work, here).or(here)
    }

    /// A mesh execute as a call of its run and pass (its mesh run is
    /// [`Self::mesh_begin`]): the timestamp to write, if any.
    pub fn work_mesh(&mut self) -> Option<u16> {
        self.call(Work::Indirect, None)
    }

    /// Non-dispatch GPU work of `pseudo` ([`ACCEL_BUILD`], [`COPY`]): ends
    /// the open run (and an open mesh run) at one timestamp and opens a run
    /// of its own there, so its time is never counted in the program before
    /// it. The timestamp to write, if any.
    pub fn other(&mut self, pseudo: usize) -> Option<u16> {
        let here = self.mesh_close();
        self.call_as(pseudo, Work::None, here).or(here)
    }

    fn call(&mut self, work: Work, here: Option<u16>) -> Option<u16> {
        self.call_as(self.pipeline, work, here)
    }

    fn call_as(&mut self, pipeline: usize, work: Work, here: Option<u16>) -> Option<u16> {
        if let Some(run) = self.open.as_mut().filter(|run| run.pipeline == pipeline && run.work == work) {
            run.calls += 1;
            return None;
        }
        if self.block.is_none() {
            self.untimed += u32::from(self.detail);
            return None;
        }
        if !self.detail {
            // A run tracked on the CPU only; the pass opens at its first call.
            let at = if self.open_pass.is_none() { self.boundary(here) } else { None };
            if let Some(done) = self.open.take() {
                self.runs.push(done);
            }
            self.open = Some(Run { pipeline, work, calls: 1, begin: UNTIMED, end: UNTIMED, phase: self.phase });
            if let Some(at) = at {
                self.open_pass = Some(self.fresh_pass(at, false));
            }
            return at;
        }
        let Some(at) = self.boundary(here) else {
            self.overflow += 1;
            return None;
        };
        if let Some(mut done) = self.open.take() {
            done.end = at;
            self.runs.push(done);
        }
        self.open = Some(Run { pipeline, work, calls: 1, begin: at, end: at, phase: self.phase });
        if self.open_pass.is_none() {
            // Work before the list's first marker, or after a label cut:
            // the pass (re)opens with the run, not by a write.
            self.open_pass = Some(self.fresh_pass(at, false));
        }
        Some(at)
    }

    /// Begins the next statistics query of the block, if there is one.
    fn begin_stats(&mut self) -> Option<u16> {
        if !self.stats_on || self.stats_used >= super::work::STATS_PER_BLOCK {
            return None;
        }
        let at = self.stats_used;
        self.stats_used += 1;
        self.push_op(StatsOp::Begin(at));
        Some(at)
    }

    /// One mesh execute of a statistics generation with `pipeline` bound,
    /// before it is recorded. Outside every pass the first one of a part's
    /// head (`heads`: the partial tier) begins the head's statistics query.
    pub fn mesh_tally(&mut self, pipeline: usize, heads: bool) {
        if heads && self.open_pass.is_none() && self.tally.head_stats.is_none() {
            self.tally.head_stats = self.begin_stats();
        }
        self.tally.mesh(pipeline);
    }

    /// The open head, if any, ends here with its statistics query.
    fn end_head(&mut self) {
        if let Some(at) = self.tally.end_head() {
            self.push_op(StatsOp::End(at));
        }
    }

    /// Names the head the last boundary ended: list part `part`, ended by the
    /// marker write at timestamp `end` or by the part's close.
    pub fn name_head(&mut self, part: u64, end: Option<u16>, head: Head) {
        self.tally.name_head(part, end, head);
    }

    fn fresh_pass(&mut self, begin: u16, written: bool) -> PassSpan {
        let stats = self.begin_stats();
        PassSpan {
            compute_list: self.compute_list,
            marker: self.marker,
            written,
            begin,
            end: begin,
            first_run: self.runs.len() as u32,
            runs: 0,
            stats,
            list: self.ordinal,
        }
    }

    /// Ends the open run and the open pass at timestamp `at`.
    fn finish(&mut self, at: u16) {
        if let Some(mut done) = self.open.take() {
            if done.timed() {
                done.end = at;
            }
            self.runs.push(done);
        }
        if let Some(mut pass) = self.open_pass.take() {
            pass.end = at;
            pass.runs = self.runs.len() as u32 - pass.first_run;
            if let Some(at) = pass.stats {
                self.push_op(StatsOp::End(at));
            }
            self.tally.end_pass(self.passes.len() as u32);
            self.passes.push(pass);
        } else {
            self.end_head();
        }
    }

    /// Whether an open run or pass waits for an end timestamp.
    fn ends_pending(&self) -> bool {
        self.open_pass.is_some() || self.open.is_some_and(|run| run.timed())
    }

    /// The title's marker write `marker`: the timestamp to write, if any.
    /// The open mesh run and the open pass end there and the marker's pass
    /// begins. With no timestamp left for the new pass the open one still
    /// ends (its room was kept) and the rest of the list is counted, never
    /// attributed.
    pub fn marker(&mut self, marker: Marker) -> Option<u16> {
        self.marker = Some(marker);
        let here = self.mesh_close();
        let need = if here.is_some() { 1 } else { 2 };
        let room = self.block.is_some() && self.used + need <= self.limit();
        if !self.ends_pending() && !room {
            if self.block.is_some() {
                self.pass_overflow += 1;
            }
            if let Some(done) = self.open.take() {
                self.runs.push(done);
            }
            return here;
        }
        let at = here.unwrap_or_else(|| self.stamp());
        self.finish(at);
        if room {
            self.open_pass = Some(self.fresh_pass(at, true));
        } else {
            self.pass_overflow += 1;
        }
        Some(at)
    }

    /// One mesh execute on argument buffer `key` at `offset`, after its
    /// [`Self::work_mesh`]: counted, and joined to the open mesh run or
    /// opening one. The timestamp to write where a run begins (none when
    /// the block has no room for the run's begin, its end and the open
    /// pass's end).
    pub fn mesh_begin(&mut self, key: usize, offset: u64) -> Option<u16> {
        let sample = (self.block.is_some() && self.samples_used < super::work::SAMPLES_PER_BLOCK).then(|| {
            let at = self.samples_used;
            self.samples_used += 1;
            at
        });
        self.mesh.push(MeshSpan { key, offset, sample });
        if let Some(run) = self.mesh_open.as_mut() {
            run.executes += 1;
            run.mixed |= run.key != key;
            return None;
        }
        let pending = u16::from(self.ends_pending());
        if self.block.is_none() || self.used + 2 + pending > PER_BLOCK {
            return None;
        }
        let at = self.stamp();
        self.mesh_open = Some(MeshRun { key, mixed: false, executes: 1, begin: at, end: at });
        Some(at)
    }

    /// Ends the open mesh run, run and pass (a label cut or the list's
    /// close): the timestamp to write, if one was open. Its room was kept at
    /// its begin.
    pub fn end(&mut self) -> Option<u16> {
        let here = self.mesh_close();
        if !self.ends_pending() {
            if let Some(done) = self.open.take() {
                self.runs.push(done);
            }
            self.end_head();
            return here;
        }
        let at = here.unwrap_or_else(|| self.stamp());
        self.finish(at);
        Some(at)
    }
}

/// The totals of one host pipeline over a period.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub ns: u64,
    pub runs: u64,
    pub calls: u64,
    /// The longest single run.
    pub max_ns: u64,
}

/// The finished runs of one period, summed per host pipeline.
#[derive(Debug, Default)]
pub struct Ranking {
    by_pipeline: HashMap<usize, Totals>,
    pub overflow: u64,
    /// Calls recorded with no free block.
    pub untimed: u64,
    /// Calls recorded with no program heap at all.
    pub untimed_heap: u64,
    pub lost: u64,
}

/// One program of the report: every host pipeline with the same stage ids.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub id: String,
    pub totals: Totals,
}

impl Row {
    /// `compute` for a compute stage, `graphics` for a draw pipeline,
    /// `unknown` for a pipeline no create named.
    pub fn kind(&self) -> &'static str {
        if self.id == "accel-build" || self.id == "copy" {
            "other"
        } else if self.id.starts_with("Compute:") {
            "compute"
        } else if self.id == "none" || self.id.starts_with("pso:") {
            "unknown"
        } else {
            "graphics"
        }
    }
}

impl Ranking {
    /// Adds one finished run of `ns` GPU nanoseconds.
    pub fn add(&mut self, run: &Run, ns: u64) {
        let t = self.by_pipeline.entry(run.pipeline).or_default();
        t.ns += ns;
        t.runs += 1;
        t.calls += u64::from(run.calls);
        t.max_ns = t.max_ns.max(ns);
    }

    /// Programs by GPU time, most first; `name` maps a host pipeline to its
    /// stage ids (`"Vertex:<id> Pixel:<id>"`, `"Compute:<id>"`).
    pub fn rows(&self, name: impl Fn(usize) -> String) -> Vec<Row> {
        let mut merged: HashMap<String, Totals> = HashMap::new();
        for (pipeline, t) in &self.by_pipeline {
            let m = merged.entry(name(*pipeline)).or_default();
            m.ns += t.ns;
            m.runs += t.runs;
            m.calls += t.calls;
            m.max_ns = m.max_ns.max(t.max_ns);
        }
        let mut rows: Vec<Row> = merged.into_iter().map(|(id, totals)| Row { id, totals }).collect();
        rows.sort_by(|a, b| b.totals.ns.cmp(&a.totals.ns).then(b.totals.calls.cmp(&a.totals.calls)).then_with(|| a.id.cmp(&b.id)));
        rows
    }

    /// GPU nanoseconds of every run.
    pub fn total_ns(&self) -> u64 {
        self.by_pipeline.values().map(|t| t.ns).sum()
    }

    /// Calls of every run.
    pub fn calls(&self) -> u64 {
        self.by_pipeline.values().map(|t| t.calls).sum()
    }

    /// Scales the detail generations of a period to all its frames: time,
    /// runs and calls times `frames / detail` (the longest run unscaled).
    /// Nothing when no detail frame was presented.
    pub fn scale(&mut self, frames: u64, detail: u64) {
        if detail == 0 || frames == detail {
            return;
        }
        let up = |n: u64| (u128::from(n) * u128::from(frames) / u128::from(detail)) as u64;
        for t in self.by_pipeline.values_mut() {
            t.ns = up(t.ns);
            t.runs = up(t.runs);
            t.calls = up(t.calls);
        }
    }

    pub fn clear(&mut self) {
        self.by_pipeline.clear();
        self.overflow = 0;
        self.untimed = 0;
        self.untimed_heap = 0;
        self.lost = 0;
    }

    /// Adds the calls a closing generation could not time, by reason.
    pub fn add_untimed(&mut self, cursor: &Cursor) {
        self.overflow += u64::from(cursor.overflow);
        if cursor.no_heap {
            self.untimed_heap += u64::from(cursor.untimed);
        } else {
            self.untimed += u64::from(cursor.untimed);
        }
    }
}

/// Milliseconds per frame of `ns` over `frames`.
pub fn ms_per_frame(ns: u64, frames: u64) -> f64 {
    if frames == 0 {
        return 0.0;
    }
    ns as f64 / 1e6 / frames as f64
}

/// Microseconds per call of `ns` over `calls`.
pub fn us_per_call(ns: u64, calls: u64) -> f64 {
    if calls == 0 {
        return 0.0;
    }
    ns as f64 / 1e3 / calls as f64
}

/// The program id as one token: stage ids joined by `+`.
pub fn id_token(id: &str) -> String {
    id.split_whitespace().collect::<Vec<_>>().join("+")
}

/// One `gpu-program` line.
pub fn program_line(rank: usize, row: &Row, elapsed_ns: u64, frames: u64) -> String {
    let t = &row.totals;
    format!(
        "gpu-program rank={rank} id={} kind={} calls={} calls_per_s={:.0} ms_per_s={:.3} ms_per_frame={:.4} us_per_call={:.2} max_us={:.1}",
        id_token(&row.id),
        row.kind(),
        t.calls,
        per_s(t.calls, elapsed_ns),
        ms_per_s(t.ns, elapsed_ns),
        ms_per_frame(t.ns, frames),
        us_per_call(t.ns, t.calls),
        t.max_ns as f64 / 1e3,
    )
}

/// The `gpu-program-total` line.
pub fn total_line(r: &Ranking, programs: usize, elapsed_ns: u64, frames: u64) -> String {
    format!(
        "gpu-program-total ms_per_s={:.2} ms_per_frame={:.3} calls={} calls_per_s={:.0} programs={programs} overflow={} untimed={} untimed_heap={} lost={} frames={frames} seconds={:.1}",
        ms_per_s(r.total_ns(), elapsed_ns),
        ms_per_frame(r.total_ns(), frames),
        r.calls(),
        per_s(r.calls(), elapsed_ns),
        r.overflow,
        r.untimed,
        r.untimed_heap,
        r.lost,
        elapsed_ns as f64 / 1e9,
    )
}

/// The header of `gpu-programs.tsv`.
pub const TSV_HEADER: &str = "period\trank\tid\tkind\tcalls_per_s\tms_per_s\tms_per_frame\tus_per_call\tmax_us\n";

/// One `gpu-programs.tsv` row of period `period`.
pub fn tsv_row(period: u64, rank: usize, row: &Row, elapsed_ns: u64, frames: u64) -> String {
    let t = &row.totals;
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{period}\t{rank}\t{}\t{}\t{:.1}\t{:.3}\t{:.4}\t{:.2}\t{:.1}",
        id_token(&row.id),
        row.kind(),
        per_s(t.calls, elapsed_ns),
        ms_per_s(t.ns, elapsed_ns),
        ms_per_frame(t.ns, frames),
        us_per_call(t.ns, t.calls),
        t.max_ns as f64 / 1e3,
    );
    out
}

#[cfg(test)]
#[path = "tests_program.rs"]
mod tests;
