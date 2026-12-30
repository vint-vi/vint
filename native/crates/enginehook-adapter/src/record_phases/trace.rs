//! One frame's lists one by one (`record-trace.tsv`): for the two frames in
//! 64 whose executes `gpu-executes.tsv` has, every list with its place in
//! the ring, kind, recorder, start, end and time on the processor, every wait
//! of the render thread in the order of the hand-on, and the batch's start
//! and end. The order of one frame, which the sums do not have.
//!
//! Each thread writes its own lane of fixed room; the file's writer reads up
//! to the count the thread stored last. Outside a traced batch a call costs
//! one load.

use std::fmt::Write as _;
use std::sync::atomic::{AtomicU64, Ordering::{Acquire, Relaxed, Release}};

/// Presented frames per traced pair, as `gpu-executes.tsv`.
const EVERY: u64 = 64;
/// Lines a lane keeps between two writes of the file: a traced pair is under
/// 60 lines of a recorder and 150 of the render thread.
const LINES: usize = 256;
/// The lanes: one for each recorder with a row of its own, one for the render thread.
pub(super) const LANES: usize = super::sums::RECORDERS + 1;
pub(super) const RENDER: usize = LANES - 1;

pub(super) const HEADER: &str = "batch\twho\twhat\tn\tkind\tentry\twait_us\tfrom_us\tto_us\ton_cpu_us\n";

/// Whether the batch that opens in presented frame `frame` is traced.
pub(super) fn traced(frame: u64) -> bool {
    frame % EVERY < 2
}

/// What a line says.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u64)]
pub(super) enum What {
    /// The render thread signals the first recorder: `n` is the frame.
    Open = 1,
    /// A recorder's wait for its start event.
    StartWait,
    /// A list: `n` its word of parts when recorded (byte 0 granted, byte 1
    /// used, byte 2 from the shared pool), `entry` its place in the ring,
    /// `wait` its own wait.
    List,
    /// A recorder's done signal.
    Done,
    /// The render thread's wait for the `n`th list of the batch; the hand-on follows.
    ListWait,
    /// The render thread's wait for a recorder's done event.
    RecorderWait,
    /// The batch is over.
    Close,
    /// The hand-on of the `n`th list: `kind` entries put aside before it,
    /// `entry` after it (fewer: the group was sent), `on_cpu` the render
    /// thread's processor time inside it.
    HandOn,
}

impl What {
    const ALL: [(What, &'static str); 8] = [
        (What::Open, "open"),
        (What::StartWait, "start-wait"),
        (What::List, "list"),
        (What::Done, "done"),
        (What::ListWait, "list-wait"),
        (What::RecorderWait, "recorder-wait"),
        (What::Close, "close"),
        (What::HandOn, "hand-on"),
    ];
}

/// One line: times in ticks of the seam's clock.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Line {
    pub batch: u64,
    pub what: u64,
    pub n: u64,
    pub kind: u64,
    pub entry: u64,
    pub wait: u64,
    pub from: u64,
    pub to: u64,
    pub on_cpu: u64,
}

const WIDTH: usize = 9;

pub(super) struct Lane {
    lines: [[AtomicU64; WIDTH]; LINES],
    written: AtomicU64,
}

impl Lane {
    const fn new() -> Self {
        Self { lines: [const { [const { AtomicU64::new(0) }; WIDTH] }; LINES], written: AtomicU64::new(0) }
    }

    /// The lane's own thread adds a line.
    pub(super) fn put(&self, line: Line) {
        let at = self.written.load(Relaxed);
        let cells = &self.lines[at as usize % LINES];
        let values = [line.batch, line.what, line.n, line.kind, line.entry, line.wait, line.from, line.to, line.on_cpu];
        for (cell, value) in cells.iter().zip(values) {
            cell.store(value, Relaxed);
        }
        self.written.store(at + 1, Release);
    }
}

pub(super) struct Trace {
    pub(super) lanes: [Lane; LANES],
}

impl Trace {
    pub(super) const fn new() -> Self {
        Self { lanes: [const { Lane::new() }; LANES] }
    }

    /// The lines written since `read`, as rows; `us` gives a tick's moment and
    /// `span` a number of ticks, both in microseconds. Lines a lane wrote over
    /// before they were read are left out.
    pub(super) fn rows(&self, read: &mut [u64; LANES], us: impl Fn(u64) -> f64, span: impl Fn(u64) -> f64, out: &mut String) {
        for (index, lane) in self.lanes.iter().enumerate() {
            let written = lane.written.load(Acquire);
            let first = read[index].max(written.saturating_sub(LINES as u64));
            for at in first..written {
                let v: [u64; WIDTH] = std::array::from_fn(|i| lane.lines[at as usize % LINES][i].load(Relaxed));
                let Some((_, what)) = What::ALL.iter().find(|(what, _)| *what as u64 == v[1]) else { continue };
                let moment = |ticks: u64| if ticks == 0 { String::new() } else { format!("{:.1}", us(ticks)) };
                let _ = write!(out, "{}\t", v[0]);
                let _ = if index == RENDER { write!(out, "render") } else { write!(out, "rec{index}") };
                let _ = writeln!(out, "\t{what}\t{}\t{}\t{:#x}\t{:.1}\t{}\t{}\t{:.1}", v[2], v[3], v[4], span(v[5]), moment(v[6]), moment(v[7]), span(v[8]));
            }
            read[index] = written;
        }
    }
}
