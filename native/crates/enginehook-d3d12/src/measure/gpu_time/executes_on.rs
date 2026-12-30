//! The partial tier's sampled execute timeline, `gpu-executes.tsv`: two
//! consecutive presented frames in [`EVERY`], every timed execute of the
//! direct and compute queues with the queue waits and signals issued since
//! that queue's execute before. It answers why a queue stood idle: what it
//! waited for, whether the producer still ran, and how late it woke. It
//! reads the timestamps each execute already has (`gpu_time::stamps`); no
//! timestamp is added, and outside the sampled frames a call is one load.
//!
//! Rows, joined on (`queue`, `exec`):
//!
//! - `x`: an execute at its submission: `lists`, `a_us` the submission, and
//!   `ops`, in queue order: `w<label>` a label wait, `W<label>` one whose
//!   fence had not completed, `s<label>` a label signal, `o`/`O` a wait on
//!   another fence (upload, update, a label's previous writer).
//! - `t`: its first list's open (`a_us`) and last list's close (`b_us`). An
//!   execute without one ran untimed (the present list).
//!
//! All times are on the CPU's clock, by each queue's own calibration.

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, PoisonError};

/// Presented frames per sampled pair.
const EVERY: u64 = 64;
/// Queues of the wait registry (`on::register_waits`).
const QUEUES: usize = 8;
/// Bytes kept between two reports; rows past it are dropped.
const KEPT: usize = 1 << 20;

const HEADER: &str = "row\tframe\tqueue\texec\tlists\ta_us\tb_us\tops\n";

static OPS: Mutex<[String; QUEUES]> = Mutex::new([const { String::new() }; QUEUES]);
static ROWS: Mutex<String> = Mutex::new(String::new());
static FILE: OnceLock<PathBuf> = OnceLock::new();

/// Names the run's file; once. Truncated with its header.
pub(super) fn set_file(path: PathBuf) {
    if FILE.set(path.clone()).is_ok() {
        let _ = std::fs::write(&path, HEADER);
    }
}

fn sampled(frame: u64) -> bool {
    frame % EVERY < 2
}

/// One queue operation on the queue at registry entry `queue`.
pub(super) fn op(queue: usize, kind: char, label: Option<u8>) {
    if !sampled(enginehook_telemetry::frame_times::frame_index()) {
        return;
    }
    let mut ops = OPS.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(ops) = ops.get_mut(queue) else { return };
    ops.push(kind);
    if let Some(label) = label {
        let _ = write!(ops, "{label}");
    }
    ops.push(' ');
}

fn row(text: std::fmt::Arguments<'_>) {
    let mut rows = ROWS.lock().unwrap_or_else(PoisonError::into_inner);
    if rows.len() < KEPT {
        let _ = rows.write_fmt(text);
    }
}

fn us(ns: u64) -> f64 {
    ns as f64 / 1e3
}

/// Execute `exec` of `queue` is submitted for `frame` at `at` (CPU ns).
pub(super) fn submitted(frame: u64, queue: Option<usize>, exec: u64, lists: usize, at: u64) {
    let Some(queue) = queue.filter(|_| sampled(frame)) else { return };
    let ops = OPS.lock().unwrap_or_else(PoisonError::into_inner).get_mut(queue).map(std::mem::take).unwrap_or_default();
    row(format_args!("x\t{frame}\t{queue}\t{exec}\t{lists}\t{:.1}\t\t{}\n", us(at), ops.trim_end()));
}

/// Its timestamps were read (CPU ns).
pub(super) fn timed(frame: u64, queue: Option<usize>, exec: u64, span: Option<(u64, u64)>) {
    if let (Some(queue), Some((begin, end))) = (queue.filter(|_| sampled(frame)), span) {
        row(format_args!("t\t{frame}\t{queue}\t{exec}\t\t{:.1}\t{:.1}\t\n", us(begin), us(end)));
    }
}

/// Appends the rows kept so far (the reader thread, once per second).
pub(super) fn report() {
    let rows = std::mem::take(&mut *ROWS.lock().unwrap_or_else(PoisonError::into_inner));
    let Some(path) = FILE.get().filter(|_| !rows.is_empty()) else { return };
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        // A failed write loses a measurement, not the frame.
        let _ = file.write_all(rows.as_bytes());
    }
}
