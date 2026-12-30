//! The measuring build's reader thread: reads the finished program blocks,
//! sums them and writes the periodic reports (`gpu-engine-pass`,
//! `gpu-exposed`, `gpu-work`; full tier also `gpu-program` and
//! `gpu-mesh-indirect`, each with its table).
//!
//! It runs every [`SCAN`], or sooner when a recording thread finds most
//! blocks in use ([`wake`]), never twice within [`GAP`]. A block is read when
//! its first and last values arrived: never a wait. A block not read within
//! [`STALE`] is given back and counted as lost.
//!
//! The report used to be written by whichever recording thread closed a list
//! at that moment, under the lock every recording thread and the submitting
//! one take: the measurement stopped the frame it measured. Here the lock is
//! taken only to move closed blocks out and to give them back
//! (`gpu_time::blocks`).

use std::io::Write as _;
#[cfg(feature = "telemetry-full")]
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::thread::Thread;
use std::time::{Duration, Instant};

use super::blocks::Picked;
use super::marker::PassSpan;
use super::marker_on::{self, Period};
use super::mesh_on::MeshPeriod;
use super::program::{block_ready_values, detail_frames, program_line, total_line, tsv_row, Ranking, DETAIL_EVERY};
#[cfg(feature = "telemetry-full")]
use super::program::Run;
use super::program_on::{base, give_back, Closed, Heap, Left, BLOCKS, FILE, FRAMES};
use super::tally::Done;
use super::unmarked::MarkedHead;
use super::{interval, ticks_to_ns};

/// How often the finished blocks are read.
const SCAN: Duration = Duration::from_millis(100);
/// The shortest gap between two reads.
const GAP: Duration = Duration::from_millis(5);
/// How often the program report is written.
const REPORT: Duration = Duration::from_secs(5);
/// The age at which an unread block is given up.
const STALE: Duration = Duration::from_secs(5);
/// Programs per log report.
const TOP: usize = 20;
/// Programs per `gpu-programs.tsv` period.
const TSV_TOP: usize = 200;

/// The reader's own state. Recording threads never take its lock.
struct Reader {
    /// Closed blocks whose values did not arrive yet.
    reading: Vec<Picked<Closed>>,
    /// Blocks to give back, and whether each was given up.
    gone: Vec<(u32, bool)>,
    left: Left,
    ranking: Ranking,
    #[cfg(feature = "telemetry-full")]
    places: super::places::Places,
    since: Instant,
    period: u64,
    passes: Period,
    mesh: MeshPeriod,
}

static READER: OnceLock<Mutex<Reader>> = OnceLock::new();
static THREAD: OnceLock<Thread> = OnceLock::new();
static ASKED: AtomicBool = AtomicBool::new(false);

/// Starts the reader of `heap`; once.
pub(super) fn start(heap: &'static Heap) {
    let now = Instant::now();
    let reader = Reader {
        reading: Vec::with_capacity(BLOCKS as usize),
        gone: Vec::with_capacity(BLOCKS as usize),
        left: Left::default(),
        ranking: Ranking::default(),
        #[cfg(feature = "telemetry-full")]
        places: super::places::Places::default(),
        since: now,
        period: 0,
        passes: Period::new(now),
        mesh: MeshPeriod::new(now),
    };
    if READER.set(Mutex::new(reader)).is_err() {
        return;
    }
    match std::thread::Builder::new().name("gpu-time-reader".to_owned()).spawn(move || run(heap)) {
        Ok(worker) => {
            let _ = THREAD.set(worker.thread().clone());
        }
        Err(e) => tracing::warn!(error = %e, "gpu time reader not started: engine passes are not reported"),
    }
}

/// Asks for a round before the period ends (one atomic load while asked).
pub(super) fn wake() {
    if !ASKED.load(Ordering::Relaxed)
        && !ASKED.swap(true, Ordering::Relaxed)
        && let Some(thread) = THREAD.get()
    {
        thread.unpark();
    }
}

fn run(heap: &'static Heap) {
    // It takes a lock recording threads wait on: off their processors.
    let _ = crate::workers::place_current(crate::workers::Work::Waited);
    loop {
        if !ASKED.load(Ordering::Relaxed) {
            std::thread::park_timeout(SCAN);
        }
        ASKED.store(false, Ordering::Relaxed);
        if let Some(reader) = READER.get() {
            reader.lock().unwrap_or_else(PoisonError::into_inner).round(heap, Instant::now());
        }
        std::thread::sleep(GAP);
    }
}

/// Unmarked stretches of the open period on direct lists.
#[cfg(all(test, not(feature = "telemetry-full")))]
pub(super) fn unmarked_direct(heap: &Heap) -> u64 {
    READER.get().map_or(0, |reader| {
        let mut reader = reader.lock().unwrap_or_else(PoisonError::into_inner);
        reader.collect(heap, Instant::now());
        reader.passes.unmarked_direct()
    })
}

impl Reader {
    /// Reads what finished and writes the reports that are due.
    fn round(&mut self, heap: &Heap, now: Instant) {
        // Nothing closed: no report either, as with a stopped title.
        if self.collect(heap, now) {
            self.report(now);
        }
    }

    /// Moves in what the recording threads left, then reads the finished
    /// blocks. Whether a list closed since the last call.
    fn collect(&mut self, heap: &Heap, now: Instant) -> bool {
        {
            let mut inner = heap.inner();
            std::mem::swap(&mut inner.left, &mut self.left);
            inner.blocks.pick(now, STALE, &mut self.reading);
        }
        self.take_left();
        let closed = self.left.closed;
        self.left.clear();
        let mut reading = std::mem::take(&mut self.reading);
        reading.retain(|p| {
            let c = &p.payload;
            let values = heap.queries.values(base(p.block) as usize, usize::from(c.used));
            if (c.used == 0 || block_ready_values(&values)) && heads_ready(&c.passes, &c.heads, &c.done) {
                self.read(&values, c, heap.frequency, p.block);
                self.gone.push((p.block, false));
                false
            } else if now.duration_since(p.closed) >= STALE {
                self.ranking.lost += c.runs.iter().filter(|run| run.timed()).count() as u64;
                self.passes.lost(c.passes.len());
                self.mesh.lost(&c.mesh, &c.mesh_runs);
                self.gone.push((p.block, true));
                false
            } else {
                true
            }
        });
        self.reading = reading;
        if !self.gone.is_empty() {
            give_back(heap, &self.gone);
            self.gone.clear();
        }
        closed
    }

    fn take_left(&mut self) {
        let left = &self.left;
        self.ranking.overflow += left.overflow;
        self.ranking.untimed += left.untimed;
        self.ranking.untimed_heap += left.untimed_heap;
        self.ranking.lost += left.lost_runs;
        self.passes.overflow(left.pass_overflow);
        self.passes.lost(left.lost_passes as usize);
        self.mesh.lost_runs(left.lost_mesh_runs);
        self.mesh.untimed(&left.mesh);
        #[cfg(not(feature = "telemetry-full"))]
        for (compute_list, stretch) in &left.stretches {
            self.passes.stretches(*compute_list, std::slice::from_ref(stretch));
        }
    }

    /// Sums one read block.
    fn read(&mut self, values: &[u64], c: &Closed, frequency: u64, block: u32) {
        self.passes.heads(values, &c.passes, &c.heads, c.frame, frequency);
        for run in c.runs.iter().filter(|run| run.timed()) {
            match interval(values[usize::from(run.begin)], values[usize::from(run.end)]) {
                Some(ticks) => self.ranking.add(run, ticks_to_ns(ticks, frequency)),
                None => self.ranking.lost += 1,
            }
        }
        #[cfg(feature = "telemetry-full")]
        add_places(&mut self.places, values, &c.runs, &c.passes, frequency);
        self.passes.add(values, &c.runs, &c.passes, c.frame, frequency, block);
        self.passes.segments(values, &c.passes, &c.done, frequency, block);
        self.mesh.add(values, &c.mesh, &c.mesh_runs, frequency, block);
    }

    fn report(&mut self, now: Instant) {
        // The program and mesh reports are the full tier's (a const condition).
        if cfg!(feature = "telemetry-full") {
            if now.duration_since(self.since) >= REPORT {
                let elapsed = now.duration_since(self.since).as_nanos() as u64;
                self.since = now;
                self.period += 1;
                let _detail = program_report(&mut self.ranking, self.period, elapsed);
                self.ranking.clear();
                #[cfg(feature = "telemetry-full")]
                {
                    report_places(&self.places, self.period, _detail);
                    self.places.clear();
                }
            }
            self.mesh.tick(now);
        }
        self.passes.tick(now);
    }
}

/// Whether the open timestamps of a block's heads were read (partial tier:
/// the frame timer reads them behind its fence, and with them the statistics
/// its resolve list wrote).
#[cfg(not(feature = "telemetry-full"))]
fn heads_ready(passes: &[PassSpan], heads: &[MarkedHead], done: &Done) -> bool {
    use super::frame_on::{opened, Opened};
    let compute = passes.first().is_some_and(|p| p.compute_list);
    heads.iter().all(|h| opened(compute, h.part) != Opened::Waiting)
        && done.segments.iter().all(|s| match s.owner {
            // Only direct lists count.
            super::tally::Owner::Head { part, .. } => opened(false, part) != Opened::Waiting,
            super::tally::Owner::Pass(_) => true,
        })
}

/// The full tier has no heads.
#[cfg(feature = "telemetry-full")]
fn heads_ready(_passes: &[PassSpan], _heads: &[MarkedHead], _done: &Done) -> bool {
    true
}

/// The program report: the detail generations of the period, scaled to all
/// its frames (`sampled_frames` of `frames` were recorded with timestamps).
fn program_report(ranking: &mut Ranking, period: u64, elapsed: u64) -> u64 {
    let frames = FRAMES.swap(0, Ordering::Relaxed);
    let now = marker_on::presented();
    let detail = detail_frames(now.saturating_sub(frames), now);
    ranking.scale(frames, detail);
    let rows = ranking.rows(|host| super::pass_on::pipeline_name(host));
    enginehook_contract::elog!(
        perf,
        info,
        "{} sampled_frames={detail} sample_every={DETAIL_EVERY}",
        total_line(ranking, rows.len(), elapsed, frames)
    );
    for (rank, row) in rows.iter().take(TOP).enumerate() {
        enginehook_contract::elog!(perf, info, "{}", program_line(rank + 1, row, elapsed, frames));
    }
    let Some(path) = FILE.get() else { return detail };
    let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) else {
        return detail;
    };
    let mut text = String::new();
    for (rank, row) in rows.iter().take(TSV_TOP).enumerate() {
        text.push_str(&tsv_row(period, rank + 1, row, elapsed, frames));
    }
    // A failed write loses a measurement, not the frame.
    let _ = file.write_all(text.as_bytes());
    detail
}

/// The passes of one read block of a detail generation, with their runs.
#[cfg(feature = "telemetry-full")]
fn add_places(places: &mut super::places::Places, values: &[u64], runs: &[Run], passes: &[PassSpan], frequency: u64) {
    let ns = |begin: u16, end: u16| interval(values[usize::from(begin)], values[usize::from(end)]).map_or(0, |t| ticks_to_ns(t, frequency));
    // A generation that began in a detail frame stamps all its runs; one that
    // began in another has passes too, but no run to split them by.
    if !runs.iter().any(Run::timed) {
        return;
    }
    for pass in passes {
        let first = pass.first_run as usize;
        let inside = runs.get(first..first + pass.runs as usize).unwrap_or(&[]);
        let timed = inside.iter().filter(|run| run.timed()).map(|run| (*run, ns(run.begin, run.end)));
        places.add(pass.compute_list, pass.marker.map(|m| m.value), ns(pass.begin, pass.end), timed);
    }
}

/// Appends the period's programs by pass to `gpu-program-passes.tsv`: per
/// detail frame, every program (no rank limit).
#[cfg(feature = "telemetry-full")]
fn report_places(places: &super::places::Places, period: u64, detail: u64) {
    let Some(path) = FILE.get() else { return };
    let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(places_file(path)) else {
        return;
    };
    // A failed write loses a measurement, not the frame.
    let _ = file.write_all(places.tsv(period, detail, super::pass_on::pipeline_name).as_bytes());
}

/// The table of programs by pass, beside `gpu-programs.tsv`.
#[cfg(feature = "telemetry-full")]
pub(super) fn places_file(programs: &std::path::Path) -> PathBuf {
    programs.with_file_name("gpu-program-passes.tsv")
}
