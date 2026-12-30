//! The device part of the cross-queue timeline (module doc of
//! `gpu_time::timeline`): the per-queue clock calibrations and the frames
//! collected from the list split's resolved executes.
//!
//! Nothing here records a timestamp or waits for the GPU. The list split
//! (`lists_on`) hands over each resolved execute of a sampled frame; the
//! frame is handed to the writer thread once no execute joined it for
//! [`QUIET`]. The present path never formats or writes a file: the writer
//! (`gpu-timeline-writer`) builds the tables and appends them.

use std::collections::BTreeMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::ID3D12CommandQueue;

use super::lists::mask_name;
use super::on::{qpc, qpc_frequency};
use super::timeline::{frame_tables, gpu_to_qpc_us, sampled, Calibration, Row, OVERLAP_HEADER, TIMELINE_HEADER};

/// QPC seconds between two calibrations of one queue.
pub(super) const RECALIBRATE_SECS: u64 = 10;
/// How long a frame waits for more executes before it is written.
const QUIET: Duration = Duration::from_millis(1500);

struct Queue {
    timer: usize,
    compute: bool,
    index: usize,
    cal: Calibration,
}

#[derive(Default)]
struct Pending {
    frames: BTreeMap<u64, (Vec<Row>, Instant)>,
    /// The newest frame written; later rows of it or older ones are dropped.
    written: Option<u64>,
}

static QUEUES: Mutex<Vec<Queue>> = Mutex::new(Vec::new());
static PENDING: Mutex<Pending> = Mutex::new(Pending { frames: BTreeMap::new(), written: None });
/// The writer thread's inbox: frames whose rows are complete.
static WRITER: OnceLock<Mutex<Sender<Vec<(u64, Vec<Row>)>>>> = OnceLock::new();

/// Names the two files (once): both are truncated with their headers and
/// the writer thread starts. Without it no frame is ever handed over.
pub fn set_files(timeline: PathBuf, overlap: PathBuf) {
    if WRITER.get().is_some() {
        return;
    }
    let _ = std::fs::write(&timeline, TIMELINE_HEADER);
    let _ = std::fs::write(&overlap, OVERLAP_HEADER);
    let (tx, rx) = channel();
    let spawned = std::thread::Builder::new().name("gpu-timeline-writer".to_owned()).spawn(move || write_frames(&rx, &timeline, &overlap));
    match spawned {
        Ok(_) => {
            let _ = WRITER.set(Mutex::new(tx));
        }
        Err(e) => tracing::warn!(error = %e, "gpu timeline writer not started"),
    }
}

/// The writer thread: builds each frame's tables and appends them. A failed
/// write loses a measurement, not a frame. Ends when the sender is gone.
fn write_frames(rx: &Receiver<Vec<(u64, Vec<Row>)>>, timeline: &Path, overlap: &Path) {
    while let Ok(ready) = rx.recv() {
        for (frame, rows) in ready {
            let Some((lines, figures)) = frame_tables(frame, &rows) else { continue };
            for (path, text) in [(timeline, lines), (overlap, figures)] {
                if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
                    let _ = file.write_all(text.as_bytes());
                }
            }
        }
    }
}

/// Takes `queue`'s clock calibration (its `GetClockCalibration` and
/// `GetTimestampFrequency` figure `frequency`); the timer at `timer` is the
/// queue's identity. Answers whether it was taken.
pub fn calibrate(timer: usize, compute: bool, queue: &ID3D12CommandQueue, frequency: u64) -> bool {
    let (mut gpu, mut cpu) = (0u64, 0u64);
    // SAFETY: a live queue and two live out pointers.
    if unsafe { queue.GetClockCalibration(&mut gpu, &mut cpu) }.is_err() {
        return false;
    }
    let cal = Calibration { gpu, cpu, gpu_frequency: frequency, cpu_frequency: qpc_frequency() };
    let mut queues = QUEUES.lock().unwrap_or_else(PoisonError::into_inner);
    match queues.iter_mut().find(|q| q.timer == timer) {
        Some(q) => q.cal = cal,
        None => {
            let index = queues.iter().filter(|q| q.compute == compute).count();
            queues.push(Queue { timer, compute, index, cal });
        }
    }
    true
}

/// The QPC tick after which a queue calibrated at `now` is due again.
pub(super) fn due_after(now: u64) -> u64 {
    now + RECALIBRATE_SECS * qpc_frequency()
}

/// The current QPC (for the caller's due test).
pub(super) fn now() -> u64 {
    qpc()
}

/// One resolved execute of the timer at `timer`: its `(begin, end)` timer
/// ticks and its detail parts `(ticket, op mask, ticks)`; a sampled frame
/// keeps them.
pub fn record(timer: usize, seq: u64, frame: u64, span: (u64, u64), parts: &[(u64, u16, (u64, u64))]) {
    if !sampled(frame) {
        return;
    }
    let (queue, compute, cal) = {
        let queues = QUEUES.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(q) = queues.iter().find(|q| q.timer == timer) else { return };
        (if q.compute { format!("compute{}", q.index) } else { "direct".to_owned() }, q.compute, q.cal)
    };
    let at = |t| gpu_to_qpc_us(t, &cal);
    let mut rows = Vec::with_capacity(parts.len() + 1);
    let mut push = |kind: String, seq: u64, (begin, end): (u64, u64)| {
        if let (Some(begin), Some(end)) = (at(begin), at(end)) {
            rows.push(Row { frame, queue: queue.clone(), compute, kind, seq, begin, end });
        }
    };
    push("exec".to_owned(), seq, span);
    for (ticket, mask, ticks) in parts {
        push(mask_name(*mask), *ticket, *ticks);
    }
    let mut pending = PENDING.lock().unwrap_or_else(PoisonError::into_inner);
    if pending.written.is_some_and(|w| frame <= w) {
        return;
    }
    let entry = pending.frames.entry(frame).or_insert_with(|| (Vec::new(), Instant::now()));
    entry.0.extend(rows);
    entry.1 = Instant::now();
}

/// Hands the frames no execute joined for [`QUIET`] to the writer thread
/// (present path: a lock and a channel send, no formatting, no file).
pub fn flush(now: Instant) {
    let Some(writer) = WRITER.get() else { return };
    let ready: Vec<(u64, Vec<Row>)> = {
        let mut pending = PENDING.lock().unwrap_or_else(PoisonError::into_inner);
        let due: Vec<u64> = pending.frames.iter().filter(|(_, (_, at))| now.duration_since(*at) >= QUIET).map(|(f, _)| *f).collect();
        if let Some(last) = due.last() {
            pending.written = Some(*last);
        }
        due.into_iter().filter_map(|f| pending.frames.remove(&f).map(|(rows, _)| (f, rows))).collect()
    };
    if !ready.is_empty() {
        // A stopped writer loses measurements, not frames.
        let _ = writer.lock().unwrap_or_else(PoisonError::into_inner).send(ready);
    }
}
