//! What the title's own meshlet culling keeps, the pure part (the device
//! part is `cull_on`).
//!
//! Two of the title's GPU counters are read, both copied into a readback
//! buffer in one presented frame of [`EVERY`]:
//!
//! - the batch-cull ring: per flush of a render phase, 1024 records of 32
//!   bytes whose first word is the number of meshlets that survived, which is
//!   also the group count the mesh execute launches. It is paired with the
//!   batches and candidate meshlets the title's CPU counted for that flush;
//! - the per-view total of `CS_AllocBatchCSCullOutput`: candidates of the
//!   compute culling, 15 added per batch, against [`ALLOC_CAP`]. A batch that
//!   finds the total past the cap is drawn without per-meshlet culling.
//!
//! The rest is CPU state: depth-pyramid builds by phase, the LOD scale and
//! the camera's field of view.

use std::collections::BTreeMap;
use std::fmt::Write as _;

/// One presented frame of this many is sampled.
pub const EVERY: u64 = 32;
/// Presented frames before a sample is read. The title waits on its own
/// frame fence with a few frames in flight, so the copy is long finished; a
/// sample whose sentinel is still there was never executed and is dropped.
pub const AGE: u64 = 64;
/// Records of one ring buffer.
pub const RECORDS: usize = 1024;
/// Bytes of one ring record.
pub const RECORD_BYTES: usize = 32;
/// Bytes of one ring buffer, copied whole: the batch count is not final yet
/// when the copy is recorded.
pub const RING_BYTES: u64 = (RECORDS * RECORD_BYTES) as u64;
/// Meshlets one view's compute-culling output holds.
pub const ALLOC_CAP: u32 = 262_144;
/// Views with a compute-culling total.
pub const VIEWS: usize = 2;
/// The phase that resets the per-view totals (the depth prepass).
pub const RESET_PHASE: u32 = 65;
/// A readback word no copy has written yet.
pub const UNWRITTEN: u32 = u32::MAX;

/// Whether presented frame `frame` is sampled.
#[inline]
pub fn sampled(frame: u64) -> bool {
    frame.is_multiple_of(EVERY)
}

/// Whether a sample of `frame` may be read at `now`.
pub fn readable(frame: u64, now: u64) -> bool {
    now >= frame + AGE
}

/// One flush as the title's CPU closed it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Flush {
    pub phase: u32,
    pub batches: u32,
    /// Candidate meshlets; the title rounds each batch up to 16.
    pub meshlets: u32,
}

/// Where the title is recording: its render phase and the flush index
/// inside it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    pub phase: u32,
    pub flush: u32,
}

/// Whether the ring moved to indirect arguments at `place` holds counts of
/// this phase: the first flush moves a ring of an earlier phase that the
/// phase's draws do not read.
pub fn ring_is_current(place: Place) -> bool {
    place.flush != 0
}

/// Bins of the group counts of one record: 0 (an execute that draws nothing),
/// 1, then powers of two, the last open.
pub const BINS: [&str; 8] = ["0", "1", "2-3", "4-7", "8-15", "16-31", "32-63", "64+"];

/// The bin of a record with `groups` groups.
fn bin(groups: u32) -> usize {
    groups.checked_ilog2().map_or(0, |log| (log as usize + 1).min(BINS.len() - 1))
}

/// What the records of one flush hold.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    /// The surviving meshlets: the sum of the group counts.
    pub survivors: u64,
    /// Records by group count ([`BINS`]).
    pub groups: [u64; BINS.len()],
}

/// The group counts of a flush: the first word of its first `batches`
/// records. `None` when the copy did not arrive.
pub fn counts(words: &[u32], batches: u32) -> Option<Counts> {
    let step = RECORD_BYTES / 4;
    let last = words.len().checked_sub(step)?;
    if words[0] == UNWRITTEN || words[last] == UNWRITTEN {
        return None;
    }
    let mut out = Counts::default();
    for &x in words.iter().step_by(step).take(batches as usize) {
        out.survivors += u64::from(x);
        out.groups[bin(x)] += 1;
    }
    Some(out)
}

/// The sums of one phase over a period.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Phase {
    flushes: u64,
    batches: u64,
    candidates: u64,
    counts: Counts,
    max: u64,
}

/// The totals of one view over a period.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct View {
    samples: u64,
    sum: u64,
    max: u32,
    over: u64,
}

/// Mean and maximum of a CPU value.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Value {
    n: u64,
    sum: f64,
    max: f64,
}

/// One period of the report.
#[derive(Debug, Default)]
pub struct Period {
    frames: Vec<u64>,
    phases: BTreeMap<u32, Phase>,
    views: [View; VIEWS],
    pyramids: BTreeMap<(u32, bool), u64>,
    values: BTreeMap<&'static str, Value>,
    pub lost: u64,
}

impl Period {
    /// One flush of sampled frame `frame`; `survived` is `None` when its copy
    /// did not arrive.
    pub fn flush(&mut self, frame: u64, flush: Flush, survived: Option<Counts>) {
        let Some(survived) = survived else {
            self.lost += 1;
            return;
        };
        if !self.frames.contains(&frame) {
            self.frames.push(frame);
        }
        let p = self.phases.entry(flush.phase).or_default();
        p.flushes += 1;
        p.batches += u64::from(flush.batches);
        p.candidates += u64::from(flush.meshlets);
        p.counts.survivors += survived.survivors;
        for (sum, n) in p.counts.groups.iter_mut().zip(survived.groups) {
            *sum += n;
        }
        p.max = p.max.max(u64::from(flush.meshlets));
    }

    /// One view's compute-culling total.
    pub fn total(&mut self, view: usize, total: u32) {
        let Some(v) = self.views.get_mut(view) else { return };
        v.samples += 1;
        v.sum += u64::from(total);
        v.max = v.max.max(total);
        v.over += u64::from(total > ALLOC_CAP);
    }

    /// `n` depth-pyramid builds in `phase`, the occluder variant or not.
    pub fn pyramid(&mut self, phase: u32, occluders: bool, n: u64) {
        if n > 0 {
            *self.pyramids.entry((phase, occluders)).or_default() += n;
        }
    }

    /// One reading of a CPU value.
    pub fn value(&mut self, name: &'static str, value: f32) {
        let value = f64::from(value);
        if !value.is_finite() {
            return;
        }
        let v = self.values.entry(name).or_insert(Value { n: 0, sum: 0.0, max: f64::MIN });
        v.n += 1;
        v.sum += value;
        v.max = v.max.max(value);
    }

    /// The period's rows; `frames` presented frames passed in it.
    pub fn rows(&self, period: u64, frames: u64) -> String {
        let mut out = String::new();
        let sampled = self.frames.len();
        for (phase, p) in &self.phases {
            let _ = writeln!(
                out,
                "{period}\tflush\t{phase}\t{sampled}\t{}\t{}\t{}\t{}\t{}\t\t",
                p.flushes, p.batches, p.candidates, p.counts.survivors, p.max
            );
            for (bin, n) in BINS.iter().zip(p.counts.groups) {
                let _ = writeln!(out, "{period}\tgroups\t{phase}/{bin}\t{sampled}\t{n}\t\t\t\t\t\t");
            }
        }
        for (view, v) in self.views.iter().enumerate().filter(|(_, v)| v.samples > 0) {
            let _ = writeln!(out, "{period}\talloc\t{view}\t{}\t{}\t\t{}\t\t{}\t{}\t", v.samples, v.samples, v.sum, v.max, v.over);
        }
        for ((phase, occluders), n) in &self.pyramids {
            let kind = if *occluders { "occluders" } else { "plain" };
            let _ = writeln!(out, "{period}\tpyramid\t{phase}/{kind}\t{frames}\t{n}\t\t\t\t\t\t");
        }
        for (name, v) in &self.values {
            let _ = writeln!(out, "{period}\tvalue\t{name}\t{frames}\t{}\t\t\t\t{:.4}\t\t{:.4}", v.n, v.max, v.sum / v.n as f64);
        }
        if self.lost > 0 {
            let _ = writeln!(out, "{period}\tlost\tflush\t{sampled}\t{}\t\t\t\t\t\t", self.lost);
        }
        out
    }
}

/// The header of `gpu-cull.tsv`.
pub const TSV_HEADER: &str = "period\tkind\tkey\tframes\tcount\tbatches\tcandidates\tsurvivors\tmax\tover\tmean\n";

/// The title's zoom factor of the LOD scale: `max(1, tan(22.5 deg) / tan(fov/2))`
/// for a vertical field of view in degrees.
pub fn fov_factor(fov_degrees: f32) -> f32 {
    const TAN_22_5: f32 = 0.414_213_57;
    const HALF_RADIANS: f32 = 0.008_726_646;
    (TAN_22_5 / (fov_degrees * HALF_RADIANS).tan()).max(1.0)
}

#[cfg(test)]
#[path = "tests_cull.rs"]
mod tests;
