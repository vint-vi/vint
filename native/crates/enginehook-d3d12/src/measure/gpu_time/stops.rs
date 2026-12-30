//! Long pieces of a queue's work, `gpu-stops.tsv` of the partial measuring
//! tier: every list part, and every gap between two parts of one execute, of
//! [`LONG_NS`] or more, with its begin and end on the CPU's clock.
//!
//! A frame that is late because the graphics card stood still inside a list
//! shows here as one part far longer than the same part in other frames. The
//! end of such a part, against the refresh of each screen (`screen.tsv`),
//! says whether the card waited for a screen. A title list that always takes
//! this long has rows too: compare with its other frames.
//!
//! No timestamp is added: the parts' own are read (`gpu_time::stamps`). Per
//! read part the cost is one compare. The rows are written with the
//! once-per-second report by the reader thread.

use std::fmt::Write as _;
use std::io::Write as _;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, PoisonError};

use super::{Lane, GPU_LONG_PARTS};

/// The least length of a row.
pub const LONG_NS: u64 = 4_000_000;
/// Rows kept between two reports; later ones are dropped (the counter still
/// counts them).
const KEPT: usize = 4096;

const HEADER: &str = "frame\tqueue\tkind\tbegin_us\tend_us\n";

/// One long piece; times in nanoseconds of the CPU's clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stop {
    pub frame: u64,
    pub compute: bool,
    /// Between two parts, not inside one.
    pub gap: bool,
    pub begin: u64,
    pub end: u64,
}

static ROWS: Mutex<Vec<Stop>> = Mutex::new(Vec::new());
static FILE: OnceLock<PathBuf> = OnceLock::new();

/// Names the run's file; once. Truncated with its header.
pub(super) fn set_file(path: PathBuf) {
    if FILE.set(path.clone()).is_ok() {
        let _ = std::fs::write(&path, HEADER);
    }
}

/// Whether a piece of `ns` has a row.
#[inline(always)]
pub fn long(ns: u64) -> bool {
    ns >= LONG_NS
}

/// A long piece of `lane` was read; `span` is `None` without a calibration.
#[cold]
pub(super) fn note(lane: Lane, frame: u64, gap: bool, ns: u64, span: Option<(u64, u64)>) {
    enginehook_telemetry::count!(GPU_LONG_PARTS, ns);
    let Some((begin, end)) = span else { return };
    let mut rows = ROWS.lock().unwrap_or_else(PoisonError::into_inner);
    if rows.len() < KEPT {
        rows.push(Stop { frame, compute: lane == Lane::Compute, gap, begin, end });
    }
}

pub fn tsv(rows: &[Stop]) -> String {
    let mut out = String::new();
    for r in rows {
        let (queue, kind) = (if r.compute { "compute" } else { "direct" }, if r.gap { "gap" } else { "part" });
        let _ = writeln!(out, "{}\t{queue}\t{kind}\t{:.1}\t{:.1}", r.frame, r.begin as f64 / 1e3, r.end as f64 / 1e3);
    }
    out
}

/// Appends the rows kept so far (the reader thread, once per second).
pub(super) fn report() {
    let rows = std::mem::take(&mut *ROWS.lock().unwrap_or_else(PoisonError::into_inner));
    let Some(path) = FILE.get().filter(|_| !rows.is_empty()) else { return };
    if let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
        // A failed write loses a measurement, not the frame.
        let _ = file.write_all(tsv(&rows).as_bytes());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_names_its_queue_and_kind_on_the_cpu_clock() {
        assert!(!long(LONG_NS - 1) && long(LONG_NS));
        let part = Stop { frame: 9, compute: false, gap: false, begin: 1_000_500, end: 17_600_000 };
        let gap = Stop { compute: true, gap: true, ..part };
        let text = tsv(&[part, gap]);
        assert_eq!(text, "9\tdirect\tpart\t1000.5\t17600.0\n9\tcompute\tgap\t1000.5\t17600.0\n");
        assert_eq!(text.lines().next().unwrap().split('\t').count(), HEADER.split('\t').count());
    }

    #[test]
    fn a_piece_without_a_calibration_is_counted_but_has_no_row() {
        note(Lane::Direct, 1, false, LONG_NS, None);
        assert!(ROWS.lock().unwrap().is_empty());
    }
}
