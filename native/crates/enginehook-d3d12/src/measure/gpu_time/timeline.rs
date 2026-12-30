//! The cross-queue timeline, in the full measuring tier: the pure part (the
//! GPU-to-QPC conversion, the interval unions and intersections, the frame's
//! overlap figures and the two TSV tables). The device part is
//! `timeline_on`.
//!
//! Every queue's GPU ticks are mapped onto one CPU QPC clock with that
//! queue's `GetClockCalibration` pair, so the direct queue and an async
//! compute queue can be laid on one axis. The figures answer one question:
//! how much of the compute queue's busy time runs while the direct queue is
//! busy. Busy time is the span of each timed execute (timer begin to timer
//! end), so list switches inside an execute count as busy.

use std::fmt::Write as _;

/// One presented frame in this many gets a timeline (a subset of the detail
/// frames of [`super::program::detail_frame`], which carry the timestamps).
pub const TIMELINE_EVERY: u64 = 120;

/// Whether `frame` is a timeline frame.
pub fn sampled(frame: u64) -> bool {
    frame % TIMELINE_EVERY == 0
}

/// One queue's clock calibration: `gpu` ticks (at `gpu_frequency`) and `cpu`
/// QPC ticks (at `cpu_frequency`) taken at the same instant.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Calibration {
    pub gpu: u64,
    pub cpu: u64,
    pub gpu_frequency: u64,
    pub cpu_frequency: u64,
}

/// A GPU timestamp on the QPC clock, in microseconds since the QPC origin;
/// `None` for a zero frequency. Ticks before the calibration are handled
/// (the difference is signed).
pub fn gpu_to_qpc_us(ticks: u64, cal: &Calibration) -> Option<i64> {
    if cal.gpu_frequency == 0 || cal.cpu_frequency == 0 {
        return None;
    }
    let delta = i128::from(ticks) - i128::from(cal.gpu);
    // Microseconds from the calibration point, then the point itself.
    let from_point = delta * 1_000_000 / i128::from(cal.gpu_frequency);
    let point = i128::from(cal.cpu) * 1_000_000 / i128::from(cal.cpu_frequency);
    i64::try_from(point + from_point).ok()
}

/// A half-open interval `[begin, end)` in microseconds.
pub type Span = (i64, i64);

/// The sorted, merged union of `spans` (empty and inverted spans dropped).
pub fn union(spans: &[Span]) -> Vec<Span> {
    let mut sorted: Vec<Span> = spans.iter().copied().filter(|s| s.1 > s.0).collect();
    sorted.sort_unstable();
    let mut out: Vec<Span> = Vec::with_capacity(sorted.len());
    for s in sorted {
        match out.last_mut() {
            Some(last) if s.0 <= last.1 => last.1 = last.1.max(s.1),
            _ => out.push(s),
        }
    }
    out
}

/// The intersection of two unions (both sorted and merged).
pub fn intersect(a: &[Span], b: &[Span]) -> Vec<Span> {
    let (mut i, mut j) = (0, 0);
    let mut out = Vec::new();
    while i < a.len() && j < b.len() {
        let (lo, hi) = (a[i].0.max(b[j].0), a[i].1.min(b[j].1));
        if hi > lo {
            out.push((lo, hi));
        }
        if a[i].1 < b[j].1 {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

/// The summed length of a union.
pub fn total(spans: &[Span]) -> i64 {
    spans.iter().map(|s| s.1 - s.0).sum()
}

/// The overlap figures of one frame, microseconds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Overlap {
    pub direct_busy: i64,
    pub compute_busy: i64,
    /// Compute busy while direct is busy.
    pub overlap: i64,
    /// Compute busy while direct is idle.
    pub compute_exposed: i64,
    /// Direct idle inside the direct queue's span of the frame.
    pub direct_idle_waiting: i64,
}

/// The figures from the executes' spans of a frame's direct and compute
/// queues.
pub fn overlap(direct: &[Span], compute: &[Span]) -> Overlap {
    let d = union(direct);
    let c = union(compute);
    let direct_busy = total(&d);
    let compute_busy = total(&c);
    let overlap = total(&intersect(&c, &d));
    let span = match (d.first(), d.last()) {
        (Some(f), Some(l)) => l.1 - f.0,
        _ => 0,
    };
    Overlap { direct_busy, compute_busy, overlap, compute_exposed: compute_busy - overlap, direct_idle_waiting: span - direct_busy }
}

/// One resolved row of `gpu-timeline.tsv`, absolute QPC microseconds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub frame: u64,
    /// `direct` or `compute<index>`.
    pub queue: String,
    pub compute: bool,
    /// `exec` (a timed execute, timer begin to end) or the op set of a part.
    pub kind: String,
    /// The execute's sequence for `exec`, the part's ticket otherwise.
    pub seq: u64,
    pub begin: i64,
    pub end: i64,
}

pub const TIMELINE_HEADER: &str = "frame\tqueue\tkind\tlist_seq\tbegin_us\tend_us\n";
pub const OVERLAP_HEADER: &str =
    "frame\tdirect_busy_us\tcompute_busy_us\toverlap_us\tcompute_exposed_us\tdirect_idle_waiting_us\n";

/// The first direct `exec` begin of the frame (the axis origin); the earliest
/// begin of any row when there is no direct execute.
pub fn origin(rows: &[Row]) -> Option<i64> {
    let direct = rows.iter().filter(|r| !r.compute && r.kind == "exec").map(|r| r.begin).min();
    direct.or_else(|| rows.iter().map(|r| r.begin).min())
}

/// The two tables' text for one frame's rows: timeline rows relative to the
/// origin, ordered by begin, and the frame's overlap row.
pub fn frame_tables(frame: u64, rows: &[Row]) -> Option<(String, String)> {
    let origin = origin(rows)?;
    let spans = |compute: bool| -> Vec<Span> {
        rows.iter().filter(|r| r.compute == compute && r.kind == "exec").map(|r| (r.begin - origin, r.end - origin)).collect()
    };
    let figures = overlap(&spans(false), &spans(true));
    let mut sorted: Vec<&Row> = rows.iter().collect();
    sorted.sort_by_key(|r| (r.begin, r.end));
    let mut timeline = String::new();
    for r in sorted {
        let _ = writeln!(timeline, "{frame}\t{}\t{}\t{}\t{}\t{}", r.queue, r.kind, r.seq, r.begin - origin, r.end - origin);
    }
    let table = format!(
        "{frame}\t{}\t{}\t{}\t{}\t{}\n",
        figures.direct_busy, figures.compute_busy, figures.overlap, figures.compute_exposed, figures.direct_idle_waiting
    );
    Some((timeline, table))
}
