//! What the mesh executes of one stretch of a direct list looked like in the
//! measuring build, the pure part: how many there were, how often the
//! pipeline changed between two of them, the root signature changed or a
//! quad-mask variant was bound, and which programs they ran.
//!
//! Counted on the CPU while a **statistics generation** records
//! ([`super::work::stats_frame`]), so in the partial tier one presented frame
//! in [`super::work::STATS_EVERY`] pays for it and every other command stops
//! at one flag. No timestamp is added.
//!
//! A stretch is an engine pass, or in the partial tier the **head** of a list
//! part ([`super::unmarked`]): what it holds before its first timed marker.
//! A head opens its own statistics query at its first mesh execute, so the
//! shadow and depth lists that write no marker, and the far side of a label
//! cut, have invocation counts too. The query ends where the head ends, on
//! the native list it began on.

use std::collections::HashMap;

use super::unmarked::Head;

/// The counts of one stretch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub mesh: u32,
    /// Two consecutive mesh executes of the stretch ran different pipelines.
    pub pipeline_changes: u32,
    /// A graphics root signature other than the one before it was bound.
    pub root_changes: u32,
    /// Binds of a pipeline's quad-mask variant.
    pub quad_variants: u32,
    /// The title's own `DispatchMesh` calls: in no other count here.
    pub direct: u32,
}

/// Which stretch a [`Segment`] is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Owner {
    /// The generation's engine pass of this index.
    Pass(u32),
    /// The head of list part `part`, ended by the marker write at the block's
    /// timestamp `end`, or by the part's close.
    Head { part: u64, end: Option<u16>, head: Head },
}

/// One finished stretch with something counted in it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Segment {
    pub owner: Owner,
    /// The head's own statistics query (a pass names its own).
    pub stats: Option<u16>,
    pub counts: Counts,
    /// Its entries in [`Done::programs`]: first and count.
    programs: (u32, u32),
}

/// The finished stretches of one recording generation.
#[derive(Debug, Default)]
pub struct Done {
    pub segments: Vec<Segment>,
    /// Runs of mesh executes with one pipeline: the pipeline and the executes.
    programs: Vec<(usize, u32)>,
}

impl Done {
    /// The pipelines `segment` ran and the mesh executes of each run.
    pub fn programs_of(&self, segment: &Segment) -> &[(usize, u32)] {
        let first = segment.programs.0 as usize;
        self.programs.get(first..first + segment.programs.1 as usize).unwrap_or(&[])
    }

    pub fn clear(&mut self) {
        self.segments.clear();
        self.programs.clear();
    }
}

/// The open stretch of one recording generation.
#[derive(Debug, Default)]
pub struct Recorder {
    counts: Counts,
    /// The first entry of the open stretch in `done.programs`.
    first: usize,
    /// The bound graphics root signature (0: none yet).
    root: usize,
    /// The open head's statistics query.
    pub(super) head_stats: Option<u16>,
    /// A head that ended and was not named yet ([`Self::name_head`]).
    ended: Option<Segment>,
    pub done: Done,
}

impl Recorder {
    /// Back to an empty generation (keeps the vectors' capacity).
    pub fn reset(&mut self) {
        self.counts = Counts::default();
        self.first = 0;
        self.root = 0;
        self.head_stats = None;
        self.ended = None;
        self.done.clear();
    }

    /// One mesh execute with `pipeline` bound.
    pub fn mesh(&mut self, pipeline: usize) {
        self.counts.mesh += 1;
        match self.done.programs[self.first..].last_mut() {
            Some((last, executes)) if *last == pipeline => *executes += 1,
            last => {
                self.counts.pipeline_changes += u32::from(last.is_some());
                self.done.programs.push((pipeline, 1));
            }
        }
    }

    /// A graphics root signature bind.
    pub fn root(&mut self, signature: usize) {
        self.counts.root_changes += u32::from(self.root != 0 && self.root != signature);
        self.root = signature;
    }

    /// A bind of the bound pipeline's quad-mask variant.
    pub fn quad_variant(&mut self) {
        self.counts.quad_variants += 1;
    }

    /// A `DispatchMesh` of the title.
    pub fn direct(&mut self) {
        self.counts.direct += 1;
    }

    /// Ends the open stretch: its counts and programs, `None` when it counted
    /// nothing and has no query.
    fn take(&mut self, owner: Owner, stats: Option<u16>) -> Option<Segment> {
        let counts = std::mem::take(&mut self.counts);
        let programs = (self.first as u32, (self.done.programs.len() - self.first) as u32);
        self.first = self.done.programs.len();
        (counts != Counts::default() || stats.is_some()).then_some(Segment { owner, stats, counts, programs })
    }

    /// The open stretch was engine pass `index`.
    pub fn end_pass(&mut self, index: u32) {
        if let Some(segment) = self.take(Owner::Pass(index), None) {
            self.done.segments.push(segment);
        }
    }

    /// The open stretch was a head; [`Self::name_head`] says whose. Its
    /// statistics query, to end now.
    pub fn end_head(&mut self) -> Option<u16> {
        let stats = self.head_stats.take();
        self.ended = self.take(Owner::Head { part: 0, end: None, head: Head::default() }, stats);
        stats
    }

    /// Names the head that just ended. One without a mesh execute and without a
    /// `DispatchMesh` of the title is dropped: its time is in the ledger already.
    pub fn name_head(&mut self, part: u64, end: Option<u16>, head: Head) {
        if let Some(mut segment) = self.ended.take().filter(|s| s.counts.mesh + s.counts.direct > 0) {
            segment.owner = Owner::Head { part, end, head };
            self.done.segments.push(segment);
        }
    }
}

/// The counts of many stretches, summed over a period.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Totals {
    pub mesh: u64,
    pub pipeline_changes: u64,
    pub root_changes: u64,
    pub quad_variants: u64,
    pub direct: u64,
    /// Mesh executes per host pipeline.
    pub programs: HashMap<usize, u64>,
}

impl Totals {
    pub fn add(&mut self, c: &Counts, programs: &[(usize, u32)]) {
        self.mesh += u64::from(c.mesh);
        self.pipeline_changes += u64::from(c.pipeline_changes);
        self.root_changes += u64::from(c.root_changes);
        self.quad_variants += u64::from(c.quad_variants);
        self.direct += u64::from(c.direct);
        for (pipeline, executes) in programs {
            *self.programs.entry(*pipeline).or_default() += u64::from(*executes);
        }
    }

    pub fn merge(&mut self, o: &Totals) {
        self.mesh += o.mesh;
        self.pipeline_changes += o.pipeline_changes;
        self.root_changes += o.root_changes;
        self.quad_variants += o.quad_variants;
        self.direct += o.direct;
        for (pipeline, executes) in &o.programs {
            *self.programs.entry(*pipeline).or_default() += executes;
        }
    }

    /// The programs by mesh executes, most first, as `(id token, executes)`;
    /// `name` maps a host pipeline to its stage ids, and pipelines with the
    /// same ids are one program.
    pub fn ranked(&self, name: &impl Fn(usize) -> String) -> Vec<(String, u64)> {
        let mut merged: HashMap<String, u64> = HashMap::new();
        for (pipeline, executes) in &self.programs {
            *merged.entry(super::program::id_token(&name(*pipeline))).or_default() += executes;
        }
        let mut all: Vec<_> = merged.into_iter().collect();
        all.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        all
    }
}

#[cfg(test)]
#[path = "tests_tally.rs"]
mod tests;
