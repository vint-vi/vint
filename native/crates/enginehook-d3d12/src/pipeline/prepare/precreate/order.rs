//! The order a walk compiles in, and where its time went.
//!
//! The driver compiles a shader once per distinct stage: a pipeline whose
//! stages it has all seen costs a few milliseconds, one that brings a new stage
//! costs that stage's compile. So an entry's cost is known before it compiles: the
//! bytes of the stages no earlier entry brings ([`costly_first`]), read from the
//! store's index, not from the stages.
//!
//! - **Costly first**, so that no long compile starts when the other workers
//!   have nothing left. Entries that bring no stage come last: they are the
//!   cheap majority, and by then their stages are compiled.
//! - **Needed first.** The title's own pipelines and the variants a draw used
//!   before come ahead of the variants no draw asked for. A player who skips the
//!   rest finds the long compiles of the title's pipelines done.
//! - **Newest first** ([`newest_first`]) still decides between equal costs, and
//!   which entries a limited walk takes: the latest runs' are what play reaches.

#[cfg(test)]
use std::collections::BTreeMap;
use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::list::{Record, StageKey};

/// One entry of a walk.
#[derive(Clone, Copy)]
pub(in crate::pipeline) struct Planned<'r> {
    pub(in crate::pipeline) record: &'r Record,
    /// It brings a stage no entry ahead of it has.
    pub(in crate::pipeline) leads: bool,
}

/// The entries of `records`, the last listed first. The root records are not
/// among them: they are created before, apart.
pub(in crate::pipeline) fn newest_first(records: &[Record]) -> Vec<&Record> {
    records.iter().rev().filter(|record| !matches!(record, Record::Root(_))).collect()
}

/// `entries` as they stand.
pub(in crate::pipeline) fn as_listed(entries: Vec<&Record>) -> Vec<Planned<'_>> {
    entries.into_iter().map(|record| Planned { record, leads: false }).collect()
}

/// Driver time per byte of a stage, relative: fitted to the walk (thread
/// seconds per MB: compute 13, pixel 10, mesh and vertex 5).
const COMPUTE: u64 = 13;
const PIXEL: u64 = 10;
const OTHER: u64 = 5;

/// `entries` in the order of the module text. `stage`: the content (checksum)
/// and length of a stored stage; one the store lacks costs nothing (its entry
/// is skipped). `used`: a draw asked for this variant before.
pub(in crate::pipeline) fn costly_first<'r>(
    entries: Vec<&'r Record>,
    stage: impl Fn(&StageKey) -> Option<(u64, u32)>,
    used: impl Fn(&Record) -> bool,
) -> Vec<Planned<'r>> {
    let (variants, needed): (Vec<_>, Vec<_>) = entries.into_iter().partition(|record| kind(record).variant() && !used(record));
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(needed.len() + variants.len());
    for tier in [needed, variants] {
        let mut costs: Vec<(u64, &Record)> = tier
            .into_iter()
            .map(|record| {
                let new = |(key, weight): (StageKey, u64)| match stage(&key) {
                    Some((content, len)) if seen.insert((content, len)) => u64::from(len) * weight,
                    _ => 0,
                };
                (stages(record).into_iter().flatten().map(new).sum(), record)
            })
            .collect();
        // Stable: newest first among equals.
        costs.sort_by_key(|(cost, _)| std::cmp::Reverse(*cost));
        out.extend(costs.into_iter().map(|(cost, record)| Planned { record, leads: cost > 0 }));
    }
    out
}

fn stages(record: &Record) -> [Option<(StageKey, u64)>; 3] {
    let of = |key: Option<StageKey>, weight| key.map(|key| (key, weight));
    match record {
        Record::Graphics(g) => [of(g.vs, OTHER), of(g.ps, PIXEL), of(g.gs, OTHER)],
        Record::Compute(c) => [of(Some(c.cs), COMPUTE), None, None],
        Record::Mesh(m) => [of(Some(m.ms), OTHER), of(m.ps, PIXEL), None],
        Record::Root(_) => [None; 3],
    }
}

/// What the walk's time is told apart by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(in crate::pipeline) enum Kind {
    Graphics,
    Mesh,
    Compute,
    Masked,
    Limited,
    LimitedMasked,
}

impl Kind {
    const ALL: [(Self, &'static str); 6] = [
        (Self::Graphics, "graphics"),
        (Self::Mesh, "mesh"),
        (Self::Compute, "compute"),
        (Self::Masked, "masked"),
        (Self::Limited, "limited"),
        (Self::LimitedMasked, "limited-masked"),
    ];

    pub(super) fn name(self) -> &'static str {
        Self::ALL[self as usize].1
    }

    /// Ours, not a pipeline the title asks for.
    const fn variant(self) -> bool {
        matches!(self, Self::Masked | Self::Limited | Self::LimitedMasked)
    }
}

/// The kind of `record` (a root is never walked).
pub(in crate::pipeline) fn kind(record: &Record) -> Kind {
    match record {
        Record::Graphics(g) if g.masked => Kind::Masked,
        Record::Graphics(_) | Record::Root(_) => Kind::Graphics,
        Record::Compute(_) => Kind::Compute,
        Record::Mesh(m) => match m.source.map(|s| (s.limit, s.form[1])) {
            Some((true, true)) => Kind::LimitedMasked,
            Some((true, false)) => Kind::Limited,
            Some((false, true)) => Kind::Masked,
            _ => Kind::Mesh,
        },
    }
}

#[derive(Default)]
struct Spent {
    entries: AtomicU64,
    leads: AtomicU64,
    ns: AtomicU64,
    leads_ns: AtomicU64,
    longest_ns: AtomicU64,
}

/// The thread time of one walk by [`Kind`], and when its workers ran out.
#[derive(Default)]
pub(in crate::pipeline) struct Times {
    kinds: [Spent; Kind::ALL.len()],
    ends: Mutex<Vec<Instant>>,
}

impl Times {
    pub(in crate::pipeline) fn add(&self, entry: Planned<'_>, took: Duration) {
        let spent = &self.kinds[kind(entry.record) as usize];
        let ns = took.as_nanos() as u64;
        spent.entries.fetch_add(1, Relaxed);
        spent.ns.fetch_add(ns, Relaxed);
        spent.longest_ns.fetch_max(ns, Relaxed);
        if entry.leads {
            spent.leads.fetch_add(1, Relaxed);
            spent.leads_ns.fetch_add(ns, Relaxed);
        }
    }

    /// The calling worker found nothing left.
    pub(in crate::pipeline) fn ended(&self) {
        self.ends.lock().unwrap_or_else(PoisonError::into_inner).push(Instant::now());
    }

    /// How long the last worker ran after the first had nothing left, and the
    /// thread time idle meanwhile. Starts over for the next pass.
    pub(in crate::pipeline) fn tail(&self) -> (Duration, Duration) {
        let ends = std::mem::take(&mut *self.ends.lock().unwrap_or_else(PoisonError::into_inner));
        let (Some(first), Some(last)) = (ends.iter().min(), ends.iter().max()) else { return Default::default() };
        (*last - *first, ends.iter().map(|end| *last - *end).sum())
    }

    /// One line per kind that had entries.
    pub(in crate::pipeline) fn log(&self) {
        let ms = |ns: &AtomicU64| ns.load(Relaxed) / 1_000_000;
        for (kind, name) in Kind::ALL {
            let spent = &self.kinds[kind as usize];
            let entries = spent.entries.load(Relaxed);
            if entries > 0 {
                tracing::info!(
                    kind = name,
                    entries,
                    thread_ms = ms(&spent.ns),
                    new_stage_entries = spent.leads.load(Relaxed),
                    new_stage_thread_ms = ms(&spent.leads_ns),
                    longest_ms = ms(&spent.longest_ns),
                    "pipeline: pre-create time by kind"
                );
            }
        }
    }

    #[cfg(test)]
    pub(in crate::pipeline) fn entries(&self) -> BTreeMap<Kind, u64> {
        Kind::ALL.iter().map(|(kind, _)| (*kind, self.kinds[*kind as usize].entries.load(Relaxed))).filter(|(_, n)| *n > 0).collect()
    }
}

#[cfg(test)]
#[path = "order_tests.rs"]
mod tests;
