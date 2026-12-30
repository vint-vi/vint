//! The measuring build's engine-pass report (module doc of
//! `gpu_time::marker`): the period's ranking, read from the program blocks
//! by the reader thread (`reader_on`), and the report written once per [`REPORT`] (one
//! `gpu-engine-pass` log line and `gpu-passes.tsv`). Nothing here runs per
//! call: the hot path is the program cursor's one timestamp per marker write.
//! Both telemetry tiers report it; the partial tier opens passes at marker
//! writes only, so its passes carry no call counts; it adds the time outside
//! the markers from the list parts' own timestamps (`gpu_time::unmarked`).

use std::io::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use super::marker::{by_time, report_line, tsv, Coverage, PassRanking, PassSpan, RunTime, TSV_HEADER};
use super::program::Run;
use super::tally::{Done, Owner};
use super::{interval, ticks_to_ns, GPU_COMPUTE, GPU_DIRECT};
use enginehook_telemetry::ab::Pass;

/// How often the report is written.
const REPORT: Duration = Duration::from_secs(1);
/// Passes in the log line.
const TOP: usize = 12;
/// Rows per `gpu-passes.tsv` period; more are summed in its `rest` row.
const TSV_TOP: usize = 512;

/// Presented frames since start (the frame a closing list is counted in).
static PRESENTED: AtomicU64 = AtomicU64::new(0);
/// The run's `gpu-passes.tsv`, once the app named it.
static FILE: OnceLock<PathBuf> = OnceLock::new();

/// One presented frame.
pub fn frame() {
    PRESENTED.fetch_add(1, Ordering::Relaxed);
}

/// Presented frames since start.
pub fn presented() -> u64 {
    PRESENTED.load(Ordering::Relaxed)
}

/// Names the file the report appends to; once. Truncated with its header.
pub fn set_file(path: PathBuf) {
    if FILE.set(path.clone()).is_ok() {
        let _ = std::fs::write(&path, TSV_HEADER);
    }
}

/// The period's ranking and where it started.
pub(super) struct Period {
    ranking: PassRanking,
    since: Instant,
    period: u64,
    frames_at: u64,
    direct_at: u64,
    compute_at: u64,
}

impl Period {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            ranking: PassRanking::default(),
            since: now,
            period: 0,
            frames_at: presented(),
            direct_at: GPU_DIRECT.totals().units,
            compute_at: GPU_COMPUTE.totals().units,
        }
    }

    /// Marker writes closing generations found no timestamp for.
    pub(super) fn overflow(&mut self, writes: u64) {
        self.ranking.overflow += writes;
    }

    /// Passes of a block given up before its values arrived.
    pub(super) fn lost(&mut self, passes: usize) {
        self.ranking.lost += passes as u64;
    }

    /// The passes of one read block: `values` are its resolved timestamps,
    /// `frame` the presented frame its list closed in, `block` the program
    /// block (where the passes' statistics are).
    pub(super) fn add(&mut self, values: &[u64], runs: &[Run], passes: &[PassSpan], frame: u64, frequency: u64, block: u32) {
        let at = |i: u16| values.get(usize::from(i)).copied().unwrap_or(0);
        for pass in passes {
            let Some(ticks) = interval(at(pass.begin), at(pass.end)) else {
                self.ranking.lost += 1;
                continue;
            };
            let first = pass.first_run as usize;
            let inside = runs.get(first..first + pass.runs as usize).unwrap_or(&[]);
            let times = inside.iter().map(|run| RunTime {
                pipeline: run.pipeline,
                work: run.work,
                calls: run.calls,
                ns: run.timed().then(|| interval(at(run.begin), at(run.end))).flatten().map(|t| ticks_to_ns(t, frequency)),
            });
            let ns = ticks_to_ns(ticks, frequency);
            self.ranking.add(pass, ns, frame, times);
            // Work recorded after present `frame` is the next frame's.
            enginehook_telemetry::ab::pass(frame + 1, pass.marker.map(|m| Pass::Marker(m.value)), ns);
            if let Some(stats) = pass.stats.and_then(|at| super::work_on::stats(block, at)) {
                self.ranking.add_stats(pass, ns, &stats);
            }
        }
    }

    /// The mesh executes the stretches of one read block counted
    /// (`gpu_time::tally`), after [`Self::add`] summed its passes. A head also
    /// has its own statistics, over its part's timestamps.
    pub(super) fn segments(&mut self, _values: &[u64], passes: &[PassSpan], done: &Done, _frequency: u64, _block: u32) {
        for segment in &done.segments {
            let programs = done.programs_of(segment);
            match &segment.owner {
                Owner::Pass(index) => {
                    if let Some(pass) = passes.get(*index as usize) {
                        self.ranking.add_counts(pass, &segment.counts, programs);
                    }
                }
                #[cfg(not(feature = "telemetry-full"))]
                Owner::Head { part, end, head } => {
                    use super::frame_on::{closed, opened, Opened};
                    let end = match end {
                        Some(at) => _values.get(usize::from(*at)).copied().unwrap_or(0),
                        None => closed(false, *part),
                    };
                    let ns = match opened(false, *part) {
                        Opened::At(open) => interval(open, end).map(|t| ticks_to_ns(t, _frequency)),
                        _ => None,
                    };
                    let stats = segment.stats.and_then(|at| super::work_on::stats(_block, at));
                    self.ranking.add_head(head, &segment.counts, programs, ns.zip(stats));
                }
                // The full tier has no heads.
                #[cfg(feature = "telemetry-full")]
                Owner::Head { .. } => {}
            }
        }
    }

    /// The heads of one read block (`gpu_time::unmarked`): from each part's
    /// open timestamp to the marker write that ended it.
    #[cfg(not(feature = "telemetry-full"))]
    pub(super) fn heads(&mut self, values: &[u64], passes: &[PassSpan], heads: &[super::unmarked::MarkedHead], frame: u64, frequency: u64) {
        use super::unmarked::{Stretch, What};
        let compute_list = passes.first().is_some_and(|p| p.compute_list);
        for h in heads {
            let end = values.get(usize::from(h.end)).copied().unwrap_or(0);
            let ticks = match super::frame_on::opened(compute_list, h.part) {
                super::frame_on::Opened::At(open) => interval(open, end),
                _ => None,
            };
            let Some(ns) = ticks.map(|t| ticks_to_ns(t, frequency)) else {
                self.ranking.lost += 1;
                continue;
            };
            let head = Stretch { what: What::Head(h.head), ns, n: 1, max_ns: ns, frame };
            self.stretches(compute_list, &[head]);
        }
    }

    /// The full tier has no heads.
    #[cfg(feature = "telemetry-full")]
    pub(super) fn heads(&mut self, _: &[u64], _: &[PassSpan], _: &[super::unmarked::MarkedHead], _: u64, _: u64) {}

    /// Stretches read from the list parts' own timestamps (partial tier).
    #[cfg(not(feature = "telemetry-full"))]
    pub(super) fn stretches(&mut self, compute_list: bool, stretches: &[super::unmarked::Stretch]) {
        for s in stretches {
            self.ranking.add_stretch(compute_list, s);
            enginehook_telemetry::ab::pass(s.frame + 1, trial_pass(&s.what), s.ns);
        }
    }

    /// Unmarked stretches of the period on direct lists.
    #[cfg(all(test, not(feature = "telemetry-full")))]
    pub(super) fn unmarked_direct(&self) -> u64 {
        self.ranking.unmarked.count(false)
    }

    /// Writes the report once per [`REPORT`] and starts the next period.
    pub(super) fn tick(&mut self, now: Instant) {
        let elapsed = now.duration_since(self.since);
        if elapsed < REPORT {
            return;
        }
        let (frames, direct, compute) = (presented(), GPU_DIRECT.totals().units, GPU_COMPUTE.totals().units);
        let coverage = Coverage {
            direct_busy_ns: direct.wrapping_sub(self.direct_at),
            compute_busy_ns: compute.wrapping_sub(self.compute_at),
            presented: frames.wrapping_sub(self.frames_at),
            stats_frames: super::work::stats_frames(self.frames_at, frames),
        };
        self.period += 1;
        report(&self.ranking, self.period, elapsed.as_nanos() as u64, &coverage);
        self.ranking.clear();
        self.since = now;
        (self.frames_at, self.direct_at, self.compute_at) = (frames, direct, compute);
    }
}

/// What a run's trial calls the row of a stretch: the pass it continues over a
/// label cut, or its render phase.
#[cfg(not(feature = "telemetry-full"))]
fn trial_pass(what: &super::unmarked::What) -> Option<Pass> {
    let super::unmarked::What::Head(head) = what else { return None };
    head.carried.map(|marker| Pass::Marker(marker.value)).or_else(|| head.phases.whole().map(Pass::Phase))
}

#[cfg(all(test, not(feature = "telemetry-full")))]
mod trial_tests {
    use super::super::marker::Marker;
    use super::super::unmarked::{Head, Phases, What};
    use super::*;

    #[test]
    fn a_trial_finds_a_stretch_by_its_pass_or_its_phase() {
        let mut phases = Phases::default();
        phases.add(58);
        assert_eq!(trial_pass(&What::Head(Head { phases, ..Head::default() })), Some(Pass::Phase(58)));
        let carried = Some(Marker { cell: 0, value: 0x1f });
        assert_eq!(trial_pass(&What::Head(Head { carried, ..Head::default() })), Some(Pass::Marker(0x1f)));
        phases.add(11);
        assert_eq!(trial_pass(&What::Head(Head { phases, ..Head::default() })), None, "work of two phases is no phase's");
        assert_eq!(trial_pass(&What::ListGap), None);
    }
}

fn report(ranking: &PassRanking, period: u64, elapsed: u64, coverage: &Coverage) {
    let mut rows = ranking.rows();
    enginehook_contract::elog!(perf, info, "{}", report_line(ranking, &rows, TOP, coverage, elapsed));
    #[cfg(not(feature = "telemetry-full"))]
    {
        super::exposed_on::report();
        super::executes_on::report();
        super::stops::report();
        super::barriers_on::report(period, coverage.stats_frames);
    }
    let marked = rows.len();
    let name = |host| super::pass_on::pipeline_name(host);
    ranking.unmarked.rows(&name, &mut rows);
    super::work_on::report(&rows, marked, period, elapsed, coverage.presented, coverage.stats_frames);
    by_time(&mut rows);
    let Some(path) = FILE.get() else { return };
    let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) else {
        return;
    };
    let text = tsv(period, ranking, &rows, TSV_TOP, coverage, elapsed, &name);
    // A failed write loses a measurement, not the frame.
    let _ = file.write_all(text.as_bytes());
}
