//! Per-program GPU time split by where it ran (full measuring tier, detail
//! generations), the pure part: queue, title pass or render phase, program.
//! `gpu-programs.tsv` ranks the programs and stops at a rank; this table has
//! every program, so its rows and the time outside them close the frame.
//!
//! The place of a run is the marker of its engine pass (`0x<value>`); before
//! the list's first marker, the title's render phase the run began in
//! (`phase:<n>`, the draw-list index); else `none`. `(outside programs)` is
//! the part of a pass before its first program: clears and barriers.
//! No timestamp is added: the runs and passes have theirs already.

use std::collections::HashMap;
use std::fmt::Write as _;

use super::program::{id_token, Run};

/// Where a run was recorded.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Place {
    Marker(u32),
    Phase(u32),
    None,
}

impl Place {
    /// The place of work under marker value `marker`, else in `phase` (0: none).
    pub fn of(marker: Option<u32>, phase: u32) -> Self {
        match (marker, phase) {
            (Some(value), _) => Self::Marker(value),
            (None, 0) => Self::None,
            (None, phase) => Self::Phase(phase),
        }
    }

    fn name(self) -> String {
        match self {
            Self::Marker(value) => format!("{value:#010x}"),
            Self::Phase(phase) => format!("phase:{phase}"),
            Self::None => "none".to_owned(),
        }
    }
}

/// GPU time and calls of one program in one place.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Sum {
    ns: u64,
    calls: u64,
}

/// The key of the time a pass spends outside its programs.
const OUTSIDE: usize = 0;

/// The finished runs of one report period.
#[derive(Debug, Default)]
pub struct Places {
    sums: HashMap<(bool, Place, usize), Sum>,
}

/// The header of `gpu-program-passes.tsv`.
pub const HEADER: &str = "period\tqueue\tpass\tid\tcalls_per_frame\tms_per_frame\n";

impl Places {
    /// One engine pass of `pass_ns` GPU nanoseconds with its timed runs.
    pub fn add(&mut self, compute_list: bool, marker: Option<u32>, pass_ns: u64, runs: impl Iterator<Item = (Run, u64)>) {
        let mut inside = 0u64;
        let mut phase = 0;
        for (run, ns) in runs {
            inside += ns;
            phase = if phase == 0 { run.phase } else { phase };
            // The pipeline 0 is a call with nothing bound: `usize::MAX` keeps
            // it apart from the time outside every program.
            let key = if run.pipeline == OUTSIDE { usize::MAX } else { run.pipeline };
            let sum = self.sums.entry((compute_list, Place::of(marker, run.phase), key)).or_default();
            sum.ns += ns;
            sum.calls += u64::from(run.calls);
        }
        let outside = pass_ns.saturating_sub(inside);
        if outside != 0 {
            self.sums.entry((compute_list, Place::of(marker, phase), OUTSIDE)).or_default().ns += outside;
        }
    }

    /// The rows of `period`, most time first, per presented frame: `detail`
    /// frames of the period were recorded with run timestamps. Host pipelines
    /// with the same stage ids are one program.
    pub fn tsv(&self, period: u64, detail: u64, name: impl Fn(usize) -> String) -> String {
        let mut rows: HashMap<(bool, Place, String), Sum> = HashMap::new();
        for (&(compute_list, place, pipeline), sum) in &self.sums {
            let id = match pipeline {
                OUTSIDE => "(outside programs)".to_owned(),
                usize::MAX => "none".to_owned(),
                host => id_token(&name(host)),
            };
            let row = rows.entry((compute_list, place, id)).or_default();
            row.ns += sum.ns;
            row.calls += sum.calls;
        }
        let mut rows: Vec<_> = rows.into_iter().collect();
        rows.sort_by(|a, b| b.1.ns.cmp(&a.1.ns).then_with(|| a.0.cmp(&b.0)));
        let mut out = String::new();
        if detail == 0 {
            return out;
        }
        for ((compute_list, place, id), sum) in rows {
            let _ = writeln!(
                out,
                "{period}\t{}\t{}\t{id}\t{:.2}\t{:.5}",
                if compute_list { "compute" } else { "direct" },
                place.name(),
                sum.calls as f64 / detail as f64,
                sum.ns as f64 / 1e6 / detail as f64,
            );
        }
        out
    }

    pub fn clear(&mut self) {
        self.sums.clear();
    }
}

#[cfg(test)]
#[path = "tests_places.rs"]
mod tests;
