//! The full measuring tier's mesh-record report (module doc of
//! `gpu_time::mesh`): the period's ranking, fed by the reader thread (`reader_on`)
//! with the mesh executes and runs of each read block, and the report written
//! once per [`REPORT`] (one `gpu-mesh-indirect` log line and
//! `gpu-mesh.tsv`). Nothing here runs per call: the hot path is the program
//! cursor's two timestamps per run of consecutive mesh executes.

use std::io::Write as _;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use super::marker_on::presented;
use super::mesh::{report_line, shape_line, shape_tsv_row, tsv_row, MeshRanking, MeshRun, MeshSpan, SHAPE_TSV_HEADER, TOP, TSV_HEADER};
use super::{interval, ticks_to_ns};

/// How often the report is written.
const REPORT: Duration = Duration::from_secs(1);
/// Buffers per `gpu-mesh.tsv` period.
const TSV_TOP: usize = 32;

/// The run's `gpu-mesh.tsv`, once the app named it.
static FILE: OnceLock<PathBuf> = OnceLock::new();
/// The run's `gpu-mesh-shape.tsv` (`gpu_time::work`), once named.
static SHAPE_FILE: OnceLock<PathBuf> = OnceLock::new();

/// Names the shape file; once. Truncated with its header.
pub fn set_shape_file(path: PathBuf) {
    if SHAPE_FILE.set(path.clone()).is_ok() {
        let _ = std::fs::write(&path, SHAPE_TSV_HEADER);
    }
}

/// Names the file the report appends to; once. Truncated with its header.
pub fn set_file(path: PathBuf) {
    if FILE.set(path.clone()).is_ok() {
        let _ = std::fs::write(&path, TSV_HEADER);
    }
}

/// The period's ranking and where it started.
pub(super) struct MeshPeriod {
    ranking: MeshRanking,
    since: Instant,
    period: u64,
    frames_at: u64,
}

impl MeshPeriod {
    pub(super) fn new(now: Instant) -> Self {
        Self { ranking: MeshRanking::default(), since: now, period: 0, frames_at: presented() }
    }

    /// Executes a generation recorded with no timestamps at all.
    pub(super) fn untimed(&mut self, spans: &[MeshSpan]) {
        for span in spans {
            self.ranking.add(span);
        }
    }

    /// Executes and runs of a block given up before its values arrived.
    pub(super) fn lost(&mut self, spans: &[MeshSpan], runs: &[MeshRun]) {
        self.ranking.lost += runs.len() as u64;
        self.untimed(spans);
    }

    /// Runs of generations whose block was given up while they recorded.
    pub(super) fn lost_runs(&mut self, runs: u64) {
        self.ranking.lost += runs;
    }

    /// The mesh executes and runs of one read block; `values` are its
    /// resolved timestamps, `block` the program block (where the group
    /// samples are).
    pub(super) fn add(&mut self, values: &[u64], spans: &[MeshSpan], runs: &[MeshRun], frequency: u64, block: u32) {
        let at = |i: u16| values.get(usize::from(i)).copied().unwrap_or(0);
        for span in spans {
            let groups = span.sample.and_then(|i| super::work_on::sample(block, i));
            self.ranking.add_with(span, groups);
        }
        for run in runs {
            let ns = interval(at(run.begin), at(run.end)).map(|ticks| ticks_to_ns(ticks, frequency));
            self.ranking.add_run(run, ns);
        }
    }

    /// Writes the report once per [`REPORT`] and starts the next period.
    pub(super) fn tick(&mut self, now: Instant) {
        let elapsed = now.duration_since(self.since);
        if elapsed < REPORT {
            return;
        }
        let frames = presented();
        self.period += 1;
        report(&self.ranking, self.period, frames.wrapping_sub(self.frames_at), elapsed.as_nanos() as u64);
        self.ranking.clear();
        self.since = now;
        self.frames_at = frames;
    }
}

fn report(ranking: &MeshRanking, period: u64, frames: u64, elapsed: u64) {
    let args = super::work_on::take_args();
    if ranking.total().calls == 0 {
        return;
    }
    let rows = ranking.rows();
    enginehook_contract::elog!(perf, info, "{}", report_line(ranking, &rows, TOP, frames, elapsed));
    enginehook_contract::elog!(perf, info, "{}", shape_line(ranking, &rows, &args, TOP, frames));
    shape_tsv(ranking, &rows, &args, period, frames);
    let Some(path) = FILE.get() else { return };
    let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) else {
        return;
    };
    let mut text = String::new();
    for (rank, row) in rows.iter().take(TSV_TOP).enumerate() {
        text.push_str(&tsv_row(period, rank + 1, row, frames));
    }
    // A failed write loses a measurement, not the frame.
    let _ = file.write_all(text.as_bytes());
}

fn shape_tsv(ranking: &MeshRanking, rows: &[super::mesh::MeshRow], args: &[super::work::ArgBuffer], period: u64, frames: u64) {
    let Some(path) = SHAPE_FILE.get() else { return };
    let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) else {
        return;
    };
    let mut text = String::new();
    for row in rows.iter().take(TSV_TOP) {
        text.push_str(&shape_tsv_row(period, row.key, Some(&row.totals), args.iter().find(|a| a.key == row.key), frames));
    }
    for arg in args.iter().filter(|a| !rows.iter().any(|r| r.key == a.key)) {
        text.push_str(&shape_tsv_row(period, arg.key, None, Some(arg), frames));
    }
    let other = ranking.other;
    if other.calls > 0 {
        text.push_str(&shape_tsv_row(period, 0, Some(&other), None, frames));
    }
    // A failed write loses a measurement, not the frame.
    let _ = file.write_all(text.as_bytes());
}
