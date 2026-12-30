//! Per-frame times of the measuring build: one `frame-times.tsv` row per
//! presented frame, so a single stutter is visible (the 60-frame windows of
//! `frames.tsv` average it away).
//!
//! A row joins two records of the same frame index:
//!
//! - the CPU record, sent by [`crate::frame_end`] on the present thread:
//!   present-to-present wall time, the engine's frame begin (its frame token)
//!   to the present, the present thread's own busy cycles since its previous
//!   present (`QueryThreadCycleTime`), the time inside the present call
//!   ([`present_begin`]) and the frame cap's sleep ([`paced`]);
//! - one GPU record per timed queue (direct, compute), sent by the GPU timer
//!   of `enginehook-d3d12` ([`gpu`]) a few frames later, once the timestamps
//!   it already places at command-list boundaries were resolved and read
//!   back: the span from the first list's begin to the last list's end of
//!   the work submitted for that frame, and the busy time inside it.
//!
//! The frame index of a submission is [`frame_index`]: work submitted after
//! present `n - 1` belongs to frame `n`, the frame the CPU record of present
//! `n` closes.
//!
//! Cost on the frame path: per present two TSC reads, a handful of relaxed
//! atomics, one `QueryThreadCycleTime` and one `try_send` of a small `Copy`
//! record into a pre-allocated bounded channel; per queue and frame one
//! `try_send` from the timer's read. No allocation, no formatting, no lock
//! beyond the channel's. The writer thread joins, formats and writes (a
//! buffered file, flushed every second); its memory is the fixed join ring.
//! A full channel drops the record and counts it (`dropped`), never waits.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel};
use std::time::{Duration, Instant};

use crate::clock;

/// Frames the join ring holds while their GPU records are on the way.
pub const SLOTS: usize = 512;
/// Frames a row waits for a missing GPU record before it is written without
/// it (a queue that stopped submitting, a timer that never started).
pub const LAG: u64 = 240;
/// Frames a row waits past the newest compute record: the title has several
/// compute queues, each sends its own record of a frame, and a slower one may
/// come after a faster one moved on.
pub const COMPUTE_SLACK: u64 = 4;
/// Records in flight between the frame path and the writer thread.
const CHANNEL: usize = 1024;
/// How often the writer flushes its file when records are quiet.
const FLUSH: Duration = Duration::from_secs(1);

/// The tab-separated header of `frame-times.tsv`. Empty cells are unknown.
pub const HEADER: &str = "frame\tt_s\twall_ms\tcpu_ms\trender_busy_ms\tpresent_ms\tpace_ms\tgpu_direct_ms\tgpu_direct_busy_ms\tgpu_compute_ms\tgpu_compute_busy_ms\tuntimed\tdropped";

/// A timed queue of the GPU record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GpuLane {
    Direct,
    Compute,
}

/// The present thread's record of one frame; times in TSC ticks.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CpuFrame {
    /// The frame index (presents so far, this one included).
    pub frame: u64,
    /// The TSC at the present.
    pub at: u64,
    /// Since the previous present (`None`: the first).
    pub wall: Option<u64>,
    /// The engine's frame begin to this present (`None`: no begin seen).
    pub cpu: Option<u64>,
    /// Busy cycles of the present thread since its previous present (`None`:
    /// the first, or another thread presented last).
    pub busy: Option<u64>,
    /// Inside the present call (`None`: no [`present_begin`]).
    pub present: Option<u64>,
    /// The frame cap's sleep after the previous present.
    pub pace: Option<u64>,
}

impl GpuFrame {
    /// Two queues of one kind in one frame: the busy times add up (they may
    /// overlap), the span is the longer one (each queue has its own clock).
    fn with(self, other: Self) -> Self {
        Self {
            span_ns: self.span_ns.max(other.span_ns),
            busy_ns: self.busy_ns + other.busy_ns,
            untimed: self.untimed + other.untimed,
            ..self
        }
    }
}

/// One queue's record of one frame; GPU nanoseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GpuFrame {
    pub lane: GpuLane,
    pub frame: u64,
    /// First list begin to last list end (`None`: no execute was timed).
    pub span_ns: Option<u64>,
    /// Sum of the timed executes' intervals.
    pub busy_ns: u64,
    /// Executes of the frame that carried no timestamps.
    pub untimed: u32,
}

/// What the frame path sends to the writer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Record {
    Cpu(CpuFrame),
    Gpu(GpuFrame),
}

/// One joined frame, as written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Row {
    pub frame: u64,
    pub cpu: Option<CpuFrame>,
    pub gpu: [Option<GpuFrame>; 2],
}

fn lane_index(lane: GpuLane) -> usize {
    match lane {
        GpuLane::Direct => 0,
        GpuLane::Compute => 1,
    }
}

/// Joins the CPU and GPU records of each frame and hands the rows out in
/// frame order. A row is out once its CPU record and the direct queue's
/// record arrived and the compute queues (when they ever reported) moved
/// [`COMPUTE_SLACK`] frames past it, or [`LAG`] frames after it without them.
/// Fixed memory: [`SLOTS`].
pub struct Joiner {
    slots: Box<[Row]>,
    /// The next frame to hand out (0: none seen yet).
    next: u64,
    newest_cpu: u64,
    /// Per lane the newest frame it reported (0: never).
    lanes: [u64; 2],
    /// Records that came after their frame was handed out.
    pub late: u64,
}

impl Default for Joiner {
    fn default() -> Self {
        Self::new()
    }
}

impl Joiner {
    pub fn new() -> Self {
        Self { slots: vec![Row::default(); SLOTS].into_boxed_slice(), next: 0, newest_cpu: 0, lanes: [0; 2], late: 0 }
    }

    fn slot(&mut self, frame: u64) -> &mut Row {
        let row = &mut self.slots[(frame % SLOTS as u64) as usize];
        if row.frame != frame {
            *row = Row { frame, ..Row::default() };
        }
        row
    }

    /// Takes one record; rows it completes (or pushes out of the ring) go
    /// to `out`.
    pub fn push(&mut self, record: Record, out: &mut impl FnMut(&Row)) {
        let frame = match record {
            Record::Cpu(c) => c.frame,
            Record::Gpu(g) => g.frame,
        };
        if frame == 0 {
            return;
        }
        if self.next == 0 {
            self.next = frame;
        }
        if frame < self.next {
            self.late += 1;
            return;
        }
        // The ring is full up to `frame`: the oldest rows go out as they are.
        while frame >= self.next + SLOTS as u64 {
            self.emit_next(out);
        }
        match record {
            Record::Cpu(c) => {
                self.slot(frame).cpu = Some(c);
                self.newest_cpu = self.newest_cpu.max(frame);
            }
            Record::Gpu(g) => {
                let lane = lane_index(g.lane);
                let held = &mut self.slot(frame).gpu[lane];
                *held = Some(held.map_or(g, |before| before.with(g)));
                self.lanes[lane] = self.lanes[lane].max(frame);
            }
        }
        self.drain(out);
    }

    fn emit_next(&mut self, out: &mut impl FnMut(&Row)) {
        let next = self.next;
        let row = &mut self.slots[(next % SLOTS as u64) as usize];
        if row.frame == next && (row.cpu.is_some() || row.gpu.iter().any(Option::is_some)) {
            out(row);
        }
        *row = Row::default();
        self.next += 1;
    }

    /// Hands out the rows that are complete or waited [`LAG`] frames.
    fn drain(&mut self, out: &mut impl FnMut(&Row)) {
        while self.next != 0 && self.next <= self.newest_cpu {
            let next = self.next;
            let row = &self.slots[(next % SLOTS as u64) as usize];
            let complete = row.frame == next
                && row.cpu.is_some()
                && self.lanes[0] >= next
                && (self.lanes[1] == 0 || self.lanes[1] >= next + COMPUTE_SLACK);
            if !complete && self.newest_cpu < next + LAG {
                return;
            }
            self.emit_next(out);
        }
    }

    /// Hands out every row still held (the end of the run).
    pub fn finish(&mut self, out: &mut impl FnMut(&Row)) {
        let last = self.newest_cpu.max(self.lanes[0]).max(self.lanes[1]);
        while self.next != 0 && self.next <= last {
            self.emit_next(out);
        }
    }
}

/// Writes `row` as one `frame-times.tsv` line: ticks become milliseconds at
/// `ns_per_tick`, `t_s` counts from the TSC `origin`.
pub fn write_row(out: &mut impl Write, row: &Row, origin: u64, ns_per_tick: f64, dropped: u64) -> std::io::Result<()> {
    let ms = |ticks: Option<u64>| ticks.map(|t| t as f64 * ns_per_tick / 1e6);
    let cell = |v: Option<f64>| v.map(|v| format!("{v:.3}")).unwrap_or_default();
    let cpu = row.cpu.unwrap_or_default();
    let t = row.cpu.map(|c| c.at.saturating_sub(origin) as f64 * ns_per_tick / 1e9);
    let gpu = |lane: usize| {
        let g = row.gpu[lane];
        (
            cell(g.and_then(|g| g.span_ns).map(|ns| ns as f64 / 1e6)),
            cell(g.map(|g| g.busy_ns as f64 / 1e6)),
            g.map_or(0, |g| g.untimed),
        )
    };
    let (direct, direct_busy, direct_untimed) = gpu(0);
    let (compute, compute_busy, compute_untimed) = gpu(1);
    writeln!(
        out,
        "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{direct}\t{direct_busy}\t{compute}\t{compute_busy}\t{}\t{dropped}",
        row.frame,
        t.map(|t| format!("{t:.4}")).unwrap_or_default(),
        cell(ms(cpu.wall)),
        cell(ms(cpu.cpu)),
        cell(ms(cpu.busy)),
        cell(ms(cpu.present)),
        cell(ms(cpu.pace)),
        direct_untimed + compute_untimed,
    )
}

// The frame path's state.
static TX: OnceLock<SyncSender<Record>> = OnceLock::new();
static DROPPED: AtomicU64 = AtomicU64::new(0);
/// The TSC at the newest [`present_begin`] (0: none since the last present).
static PRESENT_AT: AtomicU64 = AtomicU64::new(0);
/// The TSC at the newest present (where the frame cap's sleep starts).
static PRESENTED_AT: AtomicU64 = AtomicU64::new(0);
/// The newest frame cap sleep, for the next frame's record.
static PACE: AtomicU64 = AtomicU64::new(0);
/// The present thread's cycle time at its newest present, and its OS id.
static CYCLES: AtomicU64 = AtomicU64::new(0);
static CYCLES_THREAD: AtomicU32 = AtomicU32::new(0);

/// The frame index work submitted now belongs to (module doc).
#[inline]
pub fn frame_index() -> u64 {
    crate::perf::presents() + 1
}

/// The present call starts (before the swap chain present).
#[inline]
pub fn present_begin() {
    let now = clock::ticks();
    PRESENT_AT.store(now, Relaxed);
    crate::frame_cpu::presenting(now);
}

/// The frame cap's sleep after a present ended.
#[inline]
pub fn paced() {
    let at = PRESENTED_AT.load(Relaxed);
    let now = clock::ticks();
    if at != 0 && now >= at {
        PACE.store(now - at, Relaxed);
    }
}

#[cfg(windows)]
fn thread_cycles() -> Option<(u32, u64)> {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, GetCurrentThreadId};
    use windows_sys::Win32::System::WindowsProgramming::QueryThreadCycleTime;
    let mut cycles = 0u64;
    // SAFETY: the pseudo handle of the calling thread and a live out pointer.
    let ok = unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut cycles) } != 0;
    // SAFETY: no arguments, no failure.
    ok.then(|| (unsafe { GetCurrentThreadId() }, cycles))
}

#[cfg(not(windows))]
fn thread_cycles() -> Option<(u32, u64)> {
    None
}

/// One frame was presented at TSC `at`: its CPU record goes to the writer.
/// Called by [`crate::frame_end`] with the phases `perf` measured.
pub(crate) fn presented(frame: u64, at: u64, wall: Option<u64>, cpu: Option<u64>) {
    let Some(tx) = TX.get() else { return };
    let present_at = PRESENT_AT.swap(0, Relaxed);
    let present = (present_at != 0 && at >= present_at).then(|| at - present_at);
    let pace = match PACE.swap(0, Relaxed) {
        0 => None,
        ticks => Some(ticks),
    };
    PRESENTED_AT.store(at, Relaxed);
    let busy = thread_cycles().and_then(|(thread, cycles)| {
        let previous = CYCLES.swap(cycles, Relaxed);
        let same = CYCLES_THREAD.swap(thread, Relaxed) == thread;
        (same && previous != 0 && cycles >= previous).then(|| cycles - previous)
    });
    send(tx, Record::Cpu(CpuFrame { frame, at, wall, cpu, busy, present, pace }));
}

/// One queue's GPU record of `frame` (the GPU timer, a few frames late).
#[inline]
pub fn gpu(record: GpuFrame) {
    if let Some(tx) = TX.get() {
        send(tx, Record::Gpu(record));
    }
}

fn send(tx: &SyncSender<Record>, record: Record) {
    match tx.try_send(record) {
        Ok(()) | Err(TrySendError::Disconnected(_)) => {}
        Err(TrySendError::Full(_)) => {
            DROPPED.fetch_add(1, Relaxed);
        }
    }
}

/// Starts the writer thread into `path` (truncated, with its header). Once;
/// a later call is ignored.
pub fn start(path: &Path) -> std::io::Result<()> {
    if TX.get().is_some() {
        return Ok(());
    }
    let mut out = BufWriter::with_capacity(64 << 10, File::create(path)?);
    writeln!(out, "{HEADER}")?;
    out.flush()?;
    let (tx, rx) = sync_channel::<Record>(CHANNEL);
    std::thread::Builder::new().name("enginehook-frame-times".into()).spawn(move || write_loop(&rx, &mut out))?;
    let _ = TX.set(tx);
    Ok(())
}

fn write_loop(rx: &Receiver<Record>, out: &mut BufWriter<File>) {
    let start = (Instant::now(), clock::ticks());
    let mut joiner = Joiner::new();
    let mut origin = 0u64;
    let mut last_flush = Instant::now();
    loop {
        let record = rx.recv_timeout(FLUSH);
        let ns_per_tick = 1.0 / clock::rate(start, (Instant::now(), clock::ticks()));
        let dropped = DROPPED.load(Relaxed);
        // A failed write loses a measurement, not the frame: ignore it.
        let mut emit = |row: &Row| {
            if origin == 0 {
                origin = row.cpu.map_or(0, |c| c.at);
            }
            let _ = write_row(out, row, origin, ns_per_tick, dropped);
        };
        match record {
            Ok(record) => joiner.push(record, &mut emit),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => {
                joiner.finish(&mut emit);
                let _ = out.flush();
                return;
            }
        }
        if last_flush.elapsed() >= FLUSH {
            let _ = out.flush();
            last_flush = Instant::now();
        }
    }
}

#[cfg(test)]
#[path = "frame_times/tests.rs"]
mod tests;
