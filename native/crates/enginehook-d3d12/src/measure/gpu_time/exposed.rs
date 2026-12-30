//! Compute time with an idle direct queue, per presented frame of the partial
//! measuring tier: the pure part. The device part is `exposed_on`.
//!
//! Every native part of a compute list and every direct execute already has
//! two timestamps (`gpu_time::stamps`). Mapped onto the CPU's clock with each
//! queue's own `GetClockCalibration`, the part of a compute list no direct
//! execute covers is **exposed**: only that part can lengthen the frame. A
//! part that recorded acceleration-structure work is named by its kinds
//! ([`accel_name`]). No timestamp is added.
//!
//! Direct busy time is the span of each execute, so the switches between its
//! lists count as busy, as in `gpu/direct`.

use std::fmt::Write as _;

use super::SpanKind;

/// The kinds of acceleration-structure work a part recorded, one bit each.
pub const ACCEL_NAMES: [&str; 5] = ["blas", "refit", "tlas", "rehydrate", "copy"];

/// The bit of an acceleration-structure copy.
pub const ACCEL_COPY: u8 = 1 << 4;

/// The bit of a batch timed as `kind` (its decode counts as the batch).
pub fn accel_bit(kind: SpanKind) -> u8 {
    match kind {
        SpanKind::AccelBlas => 1,
        SpanKind::AccelRefit => 1 << 1,
        SpanKind::AccelTlas => 1 << 2,
        SpanKind::AccelRehydrate => 1 << 3,
        SpanKind::AccelDecode | SpanKind::CompanionCopy | SpanKind::ReadbackCopy => 0,
    }
}

/// The kinds of `bits` joined by `+`.
pub fn accel_name(bits: u8) -> String {
    let names: Vec<&str> = ACCEL_NAMES.iter().enumerate().filter(|(i, _)| bits & (1 << i) != 0).map(|(_, n)| *n).collect();
    names.join("+")
}

/// A GPU timestamp in nanoseconds of the CPU's performance counter, from the
/// queue's calibration `(gpu, cpu)` and the two frequencies; `None` without
/// them or for a missing value.
pub fn to_cpu_ns(ticks: u64, (gpu, cpu): (u64, u64), gpu_frequency: u64, cpu_frequency: u64) -> Option<u64> {
    if ticks == 0 || gpu == 0 || cpu == 0 || gpu_frequency == 0 || cpu_frequency == 0 {
        return None;
    }
    let from_point = (i128::from(ticks) - i128::from(gpu)) * 1_000_000_000 / i128::from(gpu_frequency);
    let point = i128::from(cpu) * 1_000_000_000 / i128::from(cpu_frequency);
    u64::try_from(point + from_point).ok()
}

/// One compute list part, on the CPU's clock.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    pub frame: u64,
    pub begin: u64,
    pub end: u64,
    /// Its acceleration-structure work (bits of [`ACCEL_NAMES`]; 0: none).
    pub accel: u8,
}

/// Frames both queues must have moved past before a frame is closed.
const SETTLE: u64 = 4;
/// Frames after which a frame is closed although a queue stopped reporting.
const GIVE_UP: u64 = 64;
/// How long a direct execute is kept for compute parts not read yet.
const KEEP_NS: u64 = 2_000_000_000;
/// Intervals kept per queue kind; later ones are dropped and counted.
const KEPT: usize = 16_384;

/// One closed frame; nanoseconds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    pub frame: u64,
    pub lists: u32,
    /// The time at least one compute part ran, and what of it was exposed.
    pub busy: u64,
    pub exposed: u64,
    /// The acceleration-structure parts: kinds, time and exposed time.
    pub accel: Vec<(u8, u64, u64)>,
    /// Executes of the frame without timestamps, on either queue: with any,
    /// the exposed time can be too high (direct) or too low (compute).
    pub untimed: u32,
}

/// The intervals read since the last closed frame.
#[derive(Debug, Default)]
pub struct Collector {
    direct: Vec<(u64, u64)>,
    compute: Vec<Part>,
    untimed: Vec<u64>,
    /// The newest frame read on the direct and on the compute queues.
    newest: [u64; 2],
    pub dropped: u64,
}

impl Collector {
    pub const fn new() -> Self {
        Self { direct: Vec::new(), compute: Vec::new(), untimed: Vec::new(), newest: [0; 2], dropped: 0 }
    }

    /// One read direct execute of `frame` (`None`: no usable timestamps).
    pub fn direct(&mut self, frame: u64, span: Option<(u64, u64)>) {
        self.newest[0] = self.newest[0].max(frame);
        match span {
            Some(span) if self.direct.len() < KEPT => self.direct.push(span),
            Some(_) => self.dropped += 1,
            None => self.lost(frame),
        }
    }

    /// One read compute part of `frame` (`None`: no usable timestamps).
    pub fn compute(&mut self, frame: u64, part: Option<Part>) {
        self.newest[1] = self.newest[1].max(frame);
        match part {
            Some(part) if self.compute.len() < KEPT => self.compute.push(part),
            Some(_) => self.dropped += 1,
            None => self.lost(frame),
        }
    }

    fn lost(&mut self, frame: u64) {
        if self.untimed.len() < KEPT {
            self.untimed.push(frame);
        }
    }

    /// Closes the frames both queues moved past, oldest first. A frame with
    /// no compute part has no row.
    pub fn close(&mut self) -> Vec<Row> {
        let [direct, compute] = self.newest;
        let settled = (direct.min(compute)).saturating_sub(SETTLE).max(direct.max(compute).saturating_sub(GIVE_UP));
        let leading = super::work::merge(&mut self.direct);
        self.direct.truncate(leading);
        self.compute.sort_unstable_by_key(|p| (p.frame, p.begin, p.end));
        let ready = self.compute.partition_point(|p| p.frame <= settled);
        let mut rows = Vec::new();
        for parts in self.compute[..ready].chunk_by(|a, b| a.frame == b.frame) {
            let mut busy: Vec<(u64, u64)> = parts.iter().map(|p| (p.begin, p.end)).collect();
            let leading = super::work::merge(&mut busy);
            let busy = &busy[..leading];
            let frame = parts[0].frame;
            rows.push(Row {
                frame,
                lists: parts.len() as u32,
                busy: super::work::covered(busy),
                exposed: exposed(busy, &self.direct),
                accel: parts
                    .iter()
                    .filter(|p| p.accel != 0)
                    .map(|p| (p.accel, p.end - p.begin, exposed(&[(p.begin, p.end)], &self.direct)))
                    .collect(),
                untimed: self.untimed.iter().filter(|f| **f == frame).count() as u32,
            });
        }
        self.compute.drain(..ready);
        self.untimed.retain(|f| *f > settled);
        // A compute part read later can only meet recent direct executes.
        let newest = self.direct.last().map_or(0, |d| d.1);
        self.direct.retain(|d| d.1 + KEEP_NS >= newest);
        rows
    }
}

/// The length of the merged `busy` outside the merged `direct`.
fn exposed(busy: &[(u64, u64)], direct: &[(u64, u64)]) -> u64 {
    super::work::covered(busy) - super::work::intersect(busy, direct)
}

/// The header of `gpu-exposed.tsv`.
pub const TSV_HEADER: &str =
    "frame\tcompute_lists\tcompute_busy_ms\texposed_ms\taccel_lists\taccel_ms\taccel_exposed_ms\tuntimed\taccel\n";

fn ms(ns: u64) -> f64 {
    ns as f64 / 1e6
}

/// One `gpu-exposed.tsv` row; `accel` lists `<kinds>:<ms>/<exposed ms>` per
/// acceleration-structure list, in GPU order.
pub fn tsv_row(row: &Row) -> String {
    let (time, open) = row.accel.iter().fold((0, 0), |sum, a| (sum.0 + a.1, sum.1 + a.2));
    let mut out = format!(
        "{}\t{}\t{:.4}\t{:.4}\t{}\t{:.4}\t{:.4}\t{}\t",
        row.frame,
        row.lists,
        ms(row.busy),
        ms(row.exposed),
        row.accel.len(),
        ms(time),
        ms(open),
        row.untimed
    );
    for (i, (bits, time, open)) in row.accel.iter().enumerate() {
        let _ = write!(out, "{}{}:{:.4}/{:.4}", if i > 0 { "," } else { "" }, accel_name(*bits), ms(*time), ms(*open));
    }
    out.push('\n');
    out
}

#[cfg(test)]
#[path = "tests_exposed.rs"]
mod tests;
