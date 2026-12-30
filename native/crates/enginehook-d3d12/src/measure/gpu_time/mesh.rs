//! GPU time of the one-dimensional mesh record of the full measuring tier:
//! the pure part (the
//! execute and run records, the per-argument-buffer totals and the report
//! text). The device part is `mesh_on`; the timestamps live in the list's
//! program block ([`super::program::Cursor::mesh_begin`]).
//!
//! A **run** is a stretch of consecutive mesh `ExecuteIndirect`s on one list
//! with no other draw, dispatch, indirect execute, pass marker or label cut
//! between them (binds, root arguments and the title's barriers may lie
//! between; the record build of each execute is inside). One timestamp
//! opens a run before its first execute and one closes it at the next other
//! command or at the list's close, so the executes inside run as the title
//! records them: a timestamp between two executes would wait for the first
//! to finish and serialize them. Run time is the GPU time of the whole
//! stretch, not a per-execute cost. Executes are counted (with their buffer,
//! offset and sampled group count) whether their run was timed or not.
//!
//! Calls are summed per argument buffer (the title's `ID3D12Resource`): the
//! two engine sites use different buffers (32-byte records; 16-byte records).
//! The OR of the offsets gives each buffer's common alignment, a hint of its
//! record stride. A run is summed under the buffer of its first execute; a run
//! over several buffers is `mixed`.

use std::collections::HashMap;
use std::fmt::Write as _;

use super::program::ms_per_frame;
use super::work::{ArgBuffer, Histogram};

/// Argument buffers one period holds; a call on a further buffer is summed
/// in [`MeshRanking::other`].
pub const KEYS: usize = 256;
/// Buffers in the log line.
pub const TOP: usize = 8;

/// One mesh execute of a list generation: its argument buffer, the record's
/// offset and its group-count sample index in the block (`gpu_time::work`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MeshSpan {
    pub key: usize,
    pub offset: u64,
    pub sample: Option<u16>,
}

/// One timed run of consecutive mesh executes: the first execute's buffer,
/// whether a later one used another, its executes and its two timestamp
/// indices in the block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MeshRun {
    pub key: usize,
    pub mixed: bool,
    pub executes: u32,
    pub begin: u16,
    pub end: u16,
}

/// The totals of one argument buffer (or of every buffer) over a period.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MeshTotals {
    pub calls: u64,
    /// The OR of the record offsets.
    pub offsets: u64,
    /// Sampled group counts by bucket.
    pub groups: Histogram,
    /// Calls whose group count arrived, and the sum of their counts.
    pub sampled: u64,
    pub group_sum: u64,
    /// Timed runs that began on this buffer, their executes and GPU time.
    pub runs: u64,
    pub run_executes: u64,
    pub run_ns: u64,
    pub max_run_ns: u64,
}

impl MeshTotals {
    fn add(&mut self, offset: u64, groups: Option<u32>) {
        if let Some(x) = groups {
            self.sampled += 1;
            self.group_sum += u64::from(x);
            self.groups.add(u64::from(x), None);
        }
        self.calls += 1;
        self.offsets |= offset;
    }

    fn add_run(&mut self, executes: u32, ns: u64) {
        self.runs += 1;
        self.run_executes += u64::from(executes);
        self.run_ns += ns;
        self.max_run_ns = self.max_run_ns.max(ns);
    }

    fn merge(&mut self, t: &MeshTotals) {
        self.calls += t.calls;
        self.offsets |= t.offsets;
        self.groups.merge(&t.groups);
        self.sampled += t.sampled;
        self.group_sum += t.group_sum;
        self.runs += t.runs;
        self.run_executes += t.run_executes;
        self.run_ns += t.run_ns;
        self.max_run_ns = self.max_run_ns.max(t.max_run_ns);
    }

    /// The largest power of two every offset is a multiple of (0: every
    /// offset was 0).
    pub fn alignment(&self) -> u64 {
        if self.offsets == 0 {
            0
        } else {
            1 << self.offsets.trailing_zeros()
        }
    }

    /// Mean executes per timed run.
    pub fn executes_per_run(&self) -> f64 {
        mean(self.run_executes, self.runs)
    }
}

/// The mesh executes and runs of one period, summed per argument buffer.
#[derive(Debug, Default)]
pub struct MeshRanking {
    by_key: HashMap<usize, MeshTotals>,
    /// Calls and runs on buffers past [`KEYS`].
    pub other: MeshTotals,
    /// Runs whose block was given up before its values arrived, or whose
    /// timestamps were torn (their executes are counted, not timed).
    pub lost: u64,
    /// Timed runs over more than one buffer.
    pub mixed: u64,
}

/// One row of the report.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MeshRow {
    pub key: usize,
    pub totals: MeshTotals,
}

impl MeshRanking {
    fn totals(&mut self, key: usize) -> &mut MeshTotals {
        if self.by_key.len() >= KEYS && !self.by_key.contains_key(&key) {
            return &mut self.other;
        }
        self.by_key.entry(key).or_default()
    }

    /// Adds one execute.
    pub fn add(&mut self, span: &MeshSpan) {
        self.add_with(span, None);
    }

    /// Adds one execute with its sampled group count, if it arrived.
    pub fn add_with(&mut self, span: &MeshSpan, groups: Option<u32>) {
        self.totals(span.key).add(span.offset, groups);
    }

    /// Adds one timed run of `ns` GPU nanoseconds (`None`: torn, lost).
    pub fn add_run(&mut self, run: &MeshRun, ns: Option<u64>) {
        let Some(ns) = ns else {
            self.lost += 1;
            return;
        };
        self.mixed += u64::from(run.mixed);
        self.totals(run.key).add_run(run.executes, ns);
    }

    /// Every buffer summed.
    pub fn total(&self) -> MeshTotals {
        let mut all = self.other;
        for t in self.by_key.values() {
            all.merge(t);
        }
        all
    }

    /// Argument buffers seen.
    pub fn keys(&self) -> usize {
        self.by_key.len()
    }

    /// The buffers by run time, then calls.
    pub fn rows(&self) -> Vec<MeshRow> {
        let mut rows: Vec<MeshRow> = self.by_key.iter().map(|(key, totals)| MeshRow { key: *key, totals: *totals }).collect();
        rows.sort_by(|a, b| b.totals.run_ns.cmp(&a.totals.run_ns).then(b.totals.calls.cmp(&a.totals.calls)).then(a.key.cmp(&b.key)));
        rows
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }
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

/// The one `gpu-mesh-indirect` line of a period: the totals, then the `top`
/// buffers as `0x<buffer>=<calls/frame>c,<runs/frame>r,<run ms/frame>ms,a<align>`.
/// `run_ms_per_frame` is the GPU time of the timed runs; `timed_pct` the
/// share of executes inside them.
pub fn report_line(r: &MeshRanking, rows: &[MeshRow], top: usize, frames: u64, elapsed_ns: u64) -> String {
    let all = r.total();
    let mut out = format!(
        "gpu-mesh-indirect calls_per_frame={:.0} runs_per_frame={:.1} executes_per_run={:.1} run_ms_per_frame={:.3} timed_pct={:.1} us_per_run={:.2} max_run_us={:.1} mixed_runs={} buffers={} other_calls={} lost={} frames={frames} seconds={:.2} top=",
        per_frame(all.calls, frames),
        per_frame(all.runs, frames),
        all.executes_per_run(),
        ms_per_frame(all.run_ns, frames),
        share(all.run_executes, all.calls),
        mean(all.run_ns, all.runs) / 1e3,
        all.max_run_ns as f64 / 1e3,
        r.mixed,
        r.keys(),
        r.other.calls,
        r.lost,
        elapsed_ns as f64 / 1e9,
    );
    if rows.is_empty() {
        out.push_str("none");
    }
    for (i, row) in rows.iter().take(top).enumerate() {
        let t = &row.totals;
        let _ = write!(
            out,
            "{}{:#x}={:.0}c,{:.1}r,{:.3}ms,a{}",
            if i > 0 { " " } else { "" },
            row.key,
            per_frame(t.calls, frames),
            per_frame(t.runs, frames),
            ms_per_frame(t.run_ns, frames),
            t.alignment(),
        );
    }
    out
}

/// The header of `gpu-mesh.tsv`.
pub const TSV_HEADER: &str = "period\trank\tbuffer\talignment\tcalls_per_frame\truns_per_frame\texecutes_per_run\ttimed_pct\trun_ms_per_frame\tmax_run_us\n";

/// One `gpu-mesh.tsv` row of period `period`.
pub fn tsv_row(period: u64, rank: usize, row: &MeshRow, frames: u64) -> String {
    let t = &row.totals;
    let mut out = String::new();
    let _ = writeln!(
        out,
        "{period}\t{rank}\t{:#x}\t{}\t{:.1}\t{:.2}\t{:.1}\t{:.1}\t{:.4}\t{:.1}",
        row.key,
        t.alignment(),
        per_frame(t.calls, frames),
        per_frame(t.runs, frames),
        t.executes_per_run(),
        share(t.run_executes, t.calls),
        ms_per_frame(t.run_ns, frames),
        t.max_run_ns as f64 / 1e3,
    );
    out
}

fn mean(sum: u64, n: u64) -> f64 {
    if n == 0 {
        return 0.0;
    }
    sum as f64 / n as f64
}

/// The one `gpu-mesh-shape` line: the group-count histogram (calls per frame
/// per bucket), then the `top` buffers with their group mean and their title
/// barriers into indirect-argument access (`args`, matched by buffer).
pub fn shape_line(r: &MeshRanking, rows: &[MeshRow], args: &[ArgBuffer], top: usize, frames: u64) -> String {
    let all = r.total();
    let mut out = format!(
        "gpu-mesh-shape calls_per_frame={:.0} sampled_pct={:.1} groups_mean={:.2} groups={} top=",
        per_frame(all.calls, frames),
        share(all.sampled, all.calls),
        mean(all.group_sum, all.sampled),
        all.groups.text(frames),
    );
    if rows.is_empty() {
        out.push_str("none");
    }
    for (i, row) in rows.iter().take(top).enumerate() {
        let t = &row.totals;
        let _ = write!(
            out,
            "{}{:#x}={:.0}c,g{:.2},{}",
            if i > 0 { " " } else { "" },
            row.key,
            per_frame(t.calls, frames),
            mean(t.group_sum, t.sampled),
            t.groups.text(frames),
        );
        match args.iter().find(|a| a.key == row.key) {
            Some(a) => {
                let _ = write!(
                    out,
                    ",b{:.1},run{:.1},maxrun{},from{{{}}}",
                    per_frame(a.barriers, frames),
                    mean(a.executes, a.barriers),
                    a.max_run,
                    a.from_text(frames)
                );
            }
            None => out.push_str(",b0"),
        }
    }
    out
}

/// The header of `gpu-mesh-shape.tsv`: one row per argument buffer seen by a
/// mesh execute or by a title barrier into indirect-argument access.
pub const SHAPE_TSV_HEADER: &str = "period\tbuffer\tcalls_per_frame\tsampled\tgroups_mean\tg0\tg1\tg2_3\tg4_7\tg8_15\tg16_31\tg32_63\tg64_127\tg128_255\tg256p\tbarriers_per_frame\tfrom\texecutes_per_barrier\tmax_run\truns\n";

/// One `gpu-mesh-shape.tsv` row; `totals` or `arg` may be absent.
pub fn shape_tsv_row(period: u64, key: usize, totals: Option<&MeshTotals>, arg: Option<&ArgBuffer>, frames: u64) -> String {
    let t = totals.copied().unwrap_or_default();
    let mut out = format!("{period}\t{key:#x}\t{:.1}\t{}\t{:.2}", per_frame(t.calls, frames), t.sampled, mean(t.group_sum, t.sampled));
    for b in 0..super::work::BUCKETS {
        let _ = write!(out, "\t{}", t.groups.count[b]);
    }
    let a = arg.copied().unwrap_or_default();
    let _ = write!(out, "\t{:.2}\t{}\t{:.2}\t{}\t", per_frame(a.barriers, frames), a.from_text(frames), mean(a.executes, a.barriers), a.max_run);
    let mut first = true;
    for (b, n) in a.runs.iter().enumerate().filter(|(_, n)| **n > 0) {
        let _ = write!(out, "{}{}:{n}", if first { "" } else { "," }, super::work::BUCKET_NAMES[b]);
        first = false;
    }
    out.push('\n');
    out
}

#[cfg(test)]
#[path = "tests_mesh.rs"]
mod tests;
