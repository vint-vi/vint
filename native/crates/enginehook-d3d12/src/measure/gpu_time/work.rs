//! Is the GPU working or waiting, in the measuring build: the pure part (the
//! pipeline-statistics sums, the group and run histograms, the queue overlap
//! and the report text). The device part is `work_on`.
//!
//! - **Pass work**: each engine pass of a direct list ([`super::marker`]) is
//!   bracketed by one `PIPELINE_STATISTICS1` query (`BeginQuery` where the
//!   pass opens, `EndQuery` where it ends), in a heap whose blocks follow the
//!   program blocks; the scan joins each pass's statistics to its time. The
//!   partial tier does so only in one presented frame of [`STATS_EVERY`] and
//!   divides the invocation counts by those frames (`stats_frames`). The
//!   report gives invocations per GPU microsecond per pass: a pass whose time
//!   is long and whose invocation rate is low spent it waiting (barrier
//!   drains, front-end latency, empty dispatches), not shading.
//! - **Mesh shape** ([`super::mesh`]): the group count of each sampled mesh
//!   execute (one 4-byte copy of the title's record word into a readback
//!   buffer) in [`BUCKETS`] power-of-two buckets, with the execute time per
//!   bucket; the title's barriers that move an argument buffer into
//!   indirect-argument access, by the access they leave, and the executes
//!   between two of them.
//! - **Queue shape**: executes and lists per queue, the direct gaps, and the
//!   time the direct and the compute queues were both busy (the union of each
//!   queue's timed executes, intersected).
//!
//! Nothing here runs per call; the report is written once per second.

use std::fmt::Write as _;

use super::marker::PassRow;
use super::program::ms_per_frame;

/// One presented frame in this many brackets its direct passes with
/// statistics queries: every frame in the full tier, one in eight in the
/// partial tier (its passes stay timed every frame).
pub const STATS_EVERY: u64 = if cfg!(feature = "telemetry-full") { 1 } else { 8 };

/// Whether lists that begin recording after `presented` frames carry
/// statistics queries.
pub fn stats_frame(presented: u64) -> bool {
    presented % STATS_EVERY == 0
}

/// The statistics frames among the presented frames `from..to`.
pub fn stats_frames(from: u64, to: u64) -> u64 {
    to.div_ceil(STATS_EVERY).saturating_sub(from.div_ceil(STATS_EVERY))
}

/// Statistics queries per program block (one per engine pass of a direct
/// list; a pass past them is timed without statistics).
pub const STATS_PER_BLOCK: u16 = 64;
/// `u64` fields of one `D3D12_QUERY_DATA_PIPELINE_STATISTICS1`.
pub const STATS_FIELDS: usize = 14;
/// Sampled mesh group counts per program block.
pub const SAMPLES_PER_BLOCK: u16 = 128;
/// Group-count and run-length buckets: 0, 1, 2-3, 4-7, ..., 128-255, 256+.
pub const BUCKETS: usize = 10;
/// The bucket names, in order.
pub const BUCKET_NAMES: [&str; BUCKETS] = ["0", "1", "2-3", "4-7", "8-15", "16-31", "32-63", "64-127", "128-255", "256+"];

/// The bucket of a count.
pub fn bucket(n: u64) -> usize {
    if n == 0 {
        0
    } else {
        (1 + n.ilog2() as usize).min(BUCKETS - 1)
    }
}

/// One `D3D12_QUERY_DATA_PIPELINE_STATISTICS1`, or a sum of them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub ia_vertices: u64,
    pub ia_primitives: u64,
    pub vs: u64,
    pub gs: u64,
    pub gs_primitives: u64,
    /// Primitives sent to the rasterizer, and those that survived clipping.
    pub c_invocations: u64,
    pub c_primitives: u64,
    pub ps: u64,
    pub hs: u64,
    pub ds: u64,
    pub cs: u64,
    pub as_: u64,
    pub ms: u64,
    pub ms_primitives: u64,
}

impl Stats {
    /// The structure's fields in their declared order.
    pub fn from_raw(raw: &[u64; STATS_FIELDS]) -> Self {
        Self {
            ia_vertices: raw[0],
            ia_primitives: raw[1],
            vs: raw[2],
            gs: raw[3],
            gs_primitives: raw[4],
            c_invocations: raw[5],
            c_primitives: raw[6],
            ps: raw[7],
            hs: raw[8],
            ds: raw[9],
            cs: raw[10],
            as_: raw[11],
            ms: raw[12],
            ms_primitives: raw[13],
        }
    }

    pub fn add(&mut self, o: &Stats) {
        self.ia_vertices += o.ia_vertices;
        self.ia_primitives += o.ia_primitives;
        self.vs += o.vs;
        self.gs += o.gs;
        self.gs_primitives += o.gs_primitives;
        self.c_invocations += o.c_invocations;
        self.c_primitives += o.c_primitives;
        self.ps += o.ps;
        self.hs += o.hs;
        self.ds += o.ds;
        self.cs += o.cs;
        self.as_ += o.as_;
        self.ms += o.ms;
        self.ms_primitives += o.ms_primitives;
    }
}

/// Events per GPU microsecond.
pub fn per_us(n: u64, ns: u64) -> f64 {
    if ns == 0 {
        return 0.0;
    }
    n as f64 * 1e3 / ns as f64
}

/// Counts per bucket, and the GPU nanoseconds of the timed ones.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Histogram {
    pub count: [u64; BUCKETS],
    pub timed: [u64; BUCKETS],
    pub ns: [u64; BUCKETS],
}

impl Histogram {
    pub fn add(&mut self, n: u64, ns: Option<u64>) {
        let b = bucket(n);
        self.count[b] += 1;
        if let Some(ns) = ns {
            self.timed[b] += 1;
            self.ns[b] += ns;
        }
    }

    pub fn merge(&mut self, o: &Histogram) {
        for b in 0..BUCKETS {
            self.count[b] += o.count[b];
            self.timed[b] += o.timed[b];
            self.ns[b] += o.ns[b];
        }
    }

    pub fn total(&self) -> u64 {
        self.count.iter().sum()
    }

    /// `name:count[/mean_us]` per non-empty bucket, space-free, `,`-joined.
    pub fn text(&self, frames: u64) -> String {
        let mut out = String::new();
        for b in 0..BUCKETS {
            if self.count[b] == 0 {
                continue;
            }
            if !out.is_empty() {
                out.push(',');
            }
            let _ = write!(out, "{}:{:.1}", BUCKET_NAMES[b], per_frame(self.count[b], frames));
            if self.timed[b] > 0 {
                let _ = write!(out, "/{:.2}us", self.ns[b] as f64 / 1e3 / self.timed[b] as f64);
            }
        }
        if out.is_empty() {
            out.push_str("none");
        }
        out
    }
}

/// Sorts `intervals` and merges the overlapping ones in place; answers how
/// many merged intervals lead the slice.
pub fn merge(intervals: &mut [(u64, u64)]) -> usize {
    intervals.sort_unstable();
    let mut out = 0;
    for i in 0..intervals.len() {
        let (b, e) = intervals[i];
        if out > 0 && b <= intervals[out - 1].1 {
            intervals[out - 1].1 = intervals[out - 1].1.max(e);
        } else {
            intervals[out] = (b, e);
            out += 1;
        }
    }
    out
}

/// The length of a merged interval list.
pub fn covered(merged: &[(u64, u64)]) -> u64 {
    merged.iter().map(|(b, e)| e - b).sum()
}

/// The length both merged interval lists cover.
pub fn intersect(a: &[(u64, u64)], b: &[(u64, u64)]) -> u64 {
    let (mut i, mut j, mut both) = (0, 0, 0);
    while i < a.len() && j < b.len() {
        let lo = a[i].0.max(b[j].0);
        let hi = a[i].1.min(b[j].1);
        if hi > lo {
            both += hi - lo;
        }
        if a[i].1 < b[j].1 {
            i += 1;
        } else {
            j += 1;
        }
    }
    both
}

/// The access an argument buffer leaves when the title moves it into
/// indirect-argument access (`AccessBefore` of the buffer barrier).
pub const FROM_NAMES: [&str; 7] = ["common", "uav", "copy-dest", "srv", "indirect", "no-access", "other"];

/// The [`FROM_NAMES`] class of an `AccessBefore`.
pub fn from_class(access: u32) -> usize {
    const UAV: u32 = 0x10;
    const SRV: u32 = 0x80;
    const INDIRECT: u32 = 0x200;
    const COPY_DEST: u32 = 0x400;
    const NO_ACCESS: u32 = 0x8000_0000;
    match access {
        0 => 0,
        UAV => 1,
        COPY_DEST => 2,
        SRV => 3,
        a if a & INDIRECT != 0 => 4,
        NO_ACCESS => 5,
        _ => 6,
    }
}

/// One argument buffer's barriers and executes over a period.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ArgBuffer {
    pub key: usize,
    /// Title barriers moving it into indirect-argument access.
    pub barriers: u64,
    /// The same, by [`from_class`].
    pub from: [u64; FROM_NAMES.len()],
    /// Mesh executes reading it.
    pub executes: u64,
    /// Executes between two of its barriers, as a histogram of runs.
    pub runs: [u64; BUCKETS],
    pub max_run: u64,
}

impl ArgBuffer {
    /// `name:count` of the non-zero `from` classes per frame.
    pub fn from_text(&self, frames: u64) -> String {
        let mut out = String::new();
        for (i, n) in self.from.iter().enumerate().filter(|(_, n)| **n > 0) {
            if !out.is_empty() {
                out.push(',');
            }
            let _ = write!(out, "{}:{:.1}", FROM_NAMES[i], per_frame(*n, frames));
        }
        if out.is_empty() {
            out.push_str("none");
        }
        out
    }
}

/// What the `gpu-work` line compares the passes with: deltas over a period.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Queues {
    pub frames: u64,
    /// The frames whose passes carried statistics ([`stats_frames`]).
    pub stats_frames: u64,
    pub direct_busy_ns: u64,
    pub direct_gap_ns: u64,
    pub direct_gaps: u64,
    pub direct_submits: u64,
    pub direct_lists: u64,
    pub compute_busy_ns: u64,
    pub compute_submits: u64,
    pub compute_lists: u64,
    /// Union of direct executes, of compute executes, and their overlap
    /// (`None`: the queues' clocks differ or nothing was timed).
    pub overlap: Option<(u64, u64, u64)>,
    /// Title barrier calls (`Barrier` groups + legacy `ResourceBarrier`), records
    /// (buffer, texture, global) and records with `SYNC_ALL`.
    pub title_calls: u64,
    pub title_buffers: u64,
    pub title_textures: u64,
    pub title_globals: u64,
    pub title_sync_all: u64,
    /// Our own barriers: the mesh record build (calls, records) and the
    /// ordered label waits.
    pub own_mesh_calls: u64,
    pub own_mesh_records: u64,
    pub own_label: u64,
    /// OS GPU-engine utilisation of this process (3D, compute, copy) in %.
    pub os: Option<[f64; 3]>,
}

fn per_frame(n: u64, frames: u64) -> f64 {
    if frames == 0 {
        return 0.0;
    }
    n as f64 / frames as f64
}

fn ratio(a: u64, b: u64) -> f64 {
    if b == 0 {
        return 0.0;
    }
    a as f64 / b as f64
}

/// The one `gpu-work` line: queue shape, barriers, OS utilisation, the
/// direct passes' statistics, then the `top` direct passes as
/// `<marker>=<ms/frame>ms,ms<MS inv/us>,ps<PS inv/us>,cs<CS inv/us>,vs<VS inv/us>,<executes/frame>i,<triangles past the clipper/frame>t`.
/// The tiled lighting (`0xebb4df24`) draws two triangles of 8,192 pixels for each tile a material is
/// in: few triangles are tiles its masks left out, many triangles and few pixels are a failed depth test.
pub fn work_line(q: &Queues, rows: &[PassRow], top: usize, elapsed_ns: u64) -> String {
    let (f, sf) = (q.frames, q.stats_frames);
    let mut all = Stats::default();
    let (mut stats_ns, mut pass_ns) = (0u64, 0u64);
    for row in rows.iter().filter(|r| !r.compute_list) {
        all.add(&row.totals.stats);
        stats_ns += row.totals.stats_ns;
        pass_ns += row.totals.ns;
    }
    let mut out = format!(
        "gpu-work frames={f} seconds={:.2} direct_ms={:.3} direct_gap_ms={:.3} direct_gaps={:.1} direct_submits={:.1} direct_lists_per_submit={:.2} compute_ms={:.3} compute_submits={:.1} compute_lists_per_submit={:.2}",
        elapsed_ns as f64 / 1e9,
        ms_per_frame(q.direct_busy_ns, f),
        ms_per_frame(q.direct_gap_ns, f),
        per_frame(q.direct_gaps, f),
        per_frame(q.direct_submits, f),
        ratio(q.direct_lists, q.direct_submits),
        ms_per_frame(q.compute_busy_ns, f),
        per_frame(q.compute_submits, f),
        ratio(q.compute_lists, q.compute_submits),
    );
    match q.overlap {
        Some((d, c, both)) => {
            let _ = write!(
                out,
                " direct_union_ms={:.3} compute_union_ms={:.3} both_busy_ms={:.3}",
                ms_per_frame(d, f),
                ms_per_frame(c, f),
                ms_per_frame(both, f)
            );
        }
        None => out.push_str(" both_busy_ms=na"),
    }
    let _ = write!(
        out,
        " title_barrier_calls={:.1} title_buffer_records={:.1} title_texture_records={:.1} title_global_records={:.1} title_sync_all={:.1} own_mesh_barrier_calls={:.1} own_mesh_barrier_records={:.1} own_label_barriers={:.1}",
        per_frame(q.title_calls, f),
        per_frame(q.title_buffers, f),
        per_frame(q.title_textures, f),
        per_frame(q.title_globals, f),
        per_frame(q.title_sync_all, f),
        per_frame(q.own_mesh_calls, f),
        per_frame(q.own_mesh_records, f),
        per_frame(q.own_label, f),
    );
    match q.os {
        Some([d3, compute, copy]) => {
            let _ = write!(out, " os_3d_pct={d3:.1} os_compute_pct={compute:.1} os_copy_pct={copy:.1}");
        }
        None => out.push_str(" os_3d_pct=na"),
    }
    let _ = write!(
        out,
        " pass_ms={:.3} stats_ms={:.3} ms_inv={:.0} ms_prims={:.0} as_inv={:.0} vs_inv={:.0} ps_inv={:.0} cs_inv={:.0} raster_prims={:.0} ms_per_us={:.1} ps_per_us={:.1} cs_per_us={:.1} top=",
        ms_per_frame(pass_ns, f),
        ms_per_frame(stats_ns, sf),
        per_frame(all.ms, sf),
        per_frame(all.ms_primitives, sf),
        per_frame(all.as_, sf),
        per_frame(all.vs, sf),
        per_frame(all.ps, sf),
        per_frame(all.cs, sf),
        per_frame(all.c_primitives, sf),
        per_us(all.ms, stats_ns),
        per_us(all.ps, stats_ns),
        per_us(all.cs, stats_ns),
    );
    let mut shown = 0;
    for row in rows.iter().filter(|r| !r.compute_list).take(top) {
        let t = &row.totals;
        let _ = write!(
            out,
            "{}{}={:.3}ms,ms{:.1},ps{:.1},cs{:.1},vs{:.1},{:.0}i,{:.0}t",
            if shown > 0 { " " } else { "" },
            row.marker,
            ms_per_frame(t.ns, f),
            per_us(t.stats.ms, t.stats_ns),
            per_us(t.stats.ps, t.stats_ns),
            per_us(t.stats.cs, t.stats_ns),
            per_us(t.stats.vs, t.stats_ns),
            per_frame(t.indirect, f),
            per_frame(t.stats.c_primitives, q.stats_frames),
        );
        shown += 1;
    }
    if shown == 0 {
        out.push_str("none");
    }
    out
}

/// The header of `gpu-work.tsv`.
pub const TSV_HEADER: &str = "period\trank\tmarker\tms_per_frame\tstats_ms_per_frame\tdraws_per_frame\tdispatches_per_frame\tindirect_per_frame\tms_inv_per_frame\tms_prims_per_frame\tas_inv_per_frame\tvs_inv_per_frame\tps_inv_per_frame\tcs_inv_per_frame\traster_prims_per_frame\tms_per_us\tps_per_us\tcs_per_us\tvs_per_us\tms_inv_per_indirect\ttop1\ttop1_ms\ttop2\ttop2_ms\ttop3\ttop3_ms\tmesh_per_frame\tmesh_pipeline_changes_per_frame\troot_signature_changes_per_frame\tquad_variant_binds_per_frame\tms_inv_per_mesh\tmesh_programs\tmesh1\tmesh1_per_frame\tmesh2\tmesh2_per_frame\tmesh3\tmesh3_per_frame\tmesh_direct_per_frame\n";

/// Whether an unmarked row has anything for `gpu-work.tsv` besides its time
/// (which `gpu-passes.tsv` has).
pub fn counted(row: &PassRow) -> bool {
    row.totals.stats_spans > 0 || row.totals.tally.mesh + row.totals.tally.direct > 0
}

/// One `gpu-work.tsv` row (direct passes); `name` maps a host pipeline to
/// its stage ids. Statistics and the mesh columns (`gpu_time::tally`; the last
/// ones name the programs with the most mesh executes) are per statistics
/// frame (`stats_frames`).
pub fn tsv_row(period: u64, rank: usize, row: &PassRow, frames: u64, stats_frames: u64, name: &impl Fn(usize) -> String) -> String {
    let t = &row.totals;
    let s = &t.stats;
    let mut out = String::new();
    let _ = write!(
        out,
        "{period}\t{rank}\t{}\t{:.4}\t{:.4}\t{:.1}\t{:.1}\t{:.1}\t{:.0}\t{:.0}\t{:.0}\t{:.0}\t{:.0}\t{:.0}\t{:.0}\t{:.2}\t{:.2}\t{:.2}\t{:.2}\t{:.1}",
        row.marker,
        ms_per_frame(t.ns, frames),
        ms_per_frame(t.stats_ns, stats_frames),
        per_frame(t.draws, frames),
        per_frame(t.dispatches, frames),
        per_frame(t.indirect, frames),
        per_frame(s.ms, stats_frames),
        per_frame(s.ms_primitives, stats_frames),
        per_frame(s.as_, stats_frames),
        per_frame(s.vs, stats_frames),
        per_frame(s.ps, stats_frames),
        per_frame(s.cs, stats_frames),
        per_frame(s.c_primitives, stats_frames),
        per_us(s.ms, t.stats_ns),
        per_us(s.ps, t.stats_ns),
        per_us(s.cs, t.stats_ns),
        per_us(s.vs, t.stats_ns),
        ratio(s.ms, t.indirect),
    );
    let top = super::marker::inside_top(t, name);
    for i in 0..super::marker::INSIDE {
        match top.get(i) {
            Some((id, ns)) => {
                let _ = write!(out, "\t{id}\t{:.4}", ms_per_frame(*ns, frames));
            }
            None => out.push_str("\t\t"),
        }
    }
    let m = &t.tally;
    let programs = m.ranked(name);
    let _ = write!(
        out,
        "\t{:.1}\t{:.1}\t{:.1}\t{:.1}\t{:.2}\t{}",
        per_frame(m.mesh, stats_frames),
        per_frame(m.pipeline_changes, stats_frames),
        per_frame(m.root_changes, stats_frames),
        per_frame(m.quad_variants, stats_frames),
        ratio(s.ms, m.mesh),
        programs.len(),
    );
    for i in 0..super::marker::INSIDE {
        match programs.get(i) {
            Some((id, executes)) => {
                let _ = write!(out, "\t{id}\t{:.1}", per_frame(*executes, stats_frames));
            }
            None => out.push_str("\t\t"),
        }
    }
    let _ = write!(out, "\t{:.1}", per_frame(m.direct, stats_frames));
    out.push('\n');
    out
}

#[cfg(test)]
#[path = "tests_work.rs"]
mod tests;
