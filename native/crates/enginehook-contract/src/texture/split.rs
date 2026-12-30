//! A placed decode cut into independent jobs: the same walk as
//! [`Layout::detile_into`] / [`Layout::detile_mips_into`], split so several
//! threads can run it at once.
//!
//! Every job writes one contiguous window of the output that no other job
//! touches: a run of consecutive subresources (small mips, faces, slices
//! grouped up to the job size), or a band of whole element rows of one
//! large one-deep subresource (band heights a multiple of the tile block's
//! rows, so a band reads whole tile rows). The windows follow the
//! placements, which [`Layout::placed_range`] proves ascending and disjoint.
//! Each job writes its window front to back, never reads it: a
//! write-combined destination sees one sequential stream per job. The bytes
//! written are exactly the serial walk's (`split_tests`).

use super::*;

/// One unit of a split decode. `first..first + count` index the placed
/// range (the subresources [`Layout::placed_range`] answered); `band` is
/// `Some(rows)` for element rows `rows.0..rows.1` of the single subresource
/// `first` (`count` 1), `None` for whole subresources.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DetileJob {
    pub first: u32,
    pub count: u32,
    pub band: Option<(u32, u32)>,
}

impl Layout {
    /// The checked subresources of a placed decode of `first..first + count`:
    /// every subresource (`first` 0, `count` all), or mips of one host slice
    /// ([`Layout::detile_mips_into`]'s range). The placements are one per
    /// subresource, each holds its subresource, they ascend without overlap
    /// and end inside `out_len`: the job windows of [`split_jobs`] are then
    /// disjoint slices of the output.
    pub fn placed_range(
        &self,
        tiled_len: usize,
        first: u32,
        count: u32,
        out_len: usize,
        placements: &[Placement],
    ) -> Result<Vec<Subresource>, DetileRefusal> {
        let mut subresources = self.check_whole(tiled_len)?;
        let all = subresources.len();
        if !(first == 0 && count as usize == all) {
            let range = self.mip_range(first, count)?;
            subresources.truncate(range.end);
            subresources.drain(..range.start);
        }
        if placements.len() != subresources.len() {
            return Err(DetileRefusal::Footprint);
        }
        let mut free = 0usize;
        for (s, p) in subresources.iter().zip(placements) {
            let end = super::detile::placed_end(s, p)?;
            if p.offset < free || end > out_len {
                return Err(DetileRefusal::Footprint);
            }
            free = end;
        }
        Ok(subresources)
    }

    /// Runs `job` of a decode [`Layout::placed_range`] checked: `window` is
    /// exactly the output bytes [`job_window`] names for it (its byte 0 is the
    /// output's byte `job_window(..).start`).
    pub fn detile_job(
        &self,
        tiled: &[u8],
        subresources: &[Subresource],
        placements: &[Placement],
        job: DetileJob,
        window: &mut [u8],
    ) -> Result<(), DetileRefusal> {
        let start = job_window(subresources, placements, job)?.start;
        let range = job.first as usize..(job.first + job.count) as usize;
        let (Some(subs), Some(places)) = (subresources.get(range.clone()), placements.get(range)) else {
            return Err(DetileRefusal::Footprint);
        };
        if let Some((y0, y1)) = job.band {
            let (s, p) = (&subs[0], &places[0]);
            return self
                .detile_rows(tiled, s.mip, s.slice, window, p.row_pitch, y0..y1)
                .map_err(|_| DetileRefusal::Unaddressable);
        }
        for (s, p) in subs.iter().zip(places) {
            let end = super::detile::placed_end(s, p)? - start;
            let at = p.offset - start;
            let out = window.get_mut(at..end).ok_or(DetileRefusal::Footprint)?;
            self.detile(tiled, s.mip, s.slice, out, p.row_pitch, p.depth_pitch)
                .map_err(|_| DetileRefusal::Unaddressable)?;
        }
        Ok(())
    }
}

/// The output bytes `job` writes: from its first row to the tight end of its
/// last row.
pub fn job_window(
    subresources: &[Subresource],
    placements: &[Placement],
    job: DetileJob,
) -> Result<std::ops::Range<usize>, DetileRefusal> {
    let last = (job.first + job.count) as usize;
    if job.count == 0 || last > subresources.len() || last > placements.len() {
        return Err(DetileRefusal::Footprint);
    }
    let (s, p) = (&subresources[job.first as usize], &placements[job.first as usize]);
    if let Some((y0, y1)) = job.band {
        if job.count != 1 || s.depth != 1 || y0 >= y1 || y1 > s.height {
            return Err(DetileRefusal::Footprint);
        }
        let start = p.offset + y0 as usize * p.row_pitch;
        return Ok(start..p.offset + (y1 as usize - 1) * p.row_pitch + s.row_pitch);
    }
    Ok(p.offset..super::detile::placed_end(&subresources[last - 1], &placements[last - 1])?)
}

/// Cuts the placed range into jobs of about `job_bytes` tight output bytes
/// into `jobs` (cleared; its capacity is reused). A one-deep subresource of
/// at least twice `job_bytes` is cut into row bands of a multiple of
/// `block_rows` element rows; other subresources are grouped, in order, until
/// a group reaches `job_bytes`.
pub fn split_jobs(subresources: &[Subresource], job_bytes: usize, block_rows: u32, jobs: &mut Vec<DetileJob>) {
    jobs.clear();
    let job_bytes = job_bytes.max(1);
    let banded = |s: &Subresource| s.depth == 1 && s.height > 1 && s.bytes() >= 2 * job_bytes;
    let mut i = 0usize;
    while i < subresources.len() {
        let s = &subresources[i];
        if banded(s) {
            let block = block_rows.max(1);
            let rows = (job_bytes / s.row_pitch.max(1)).max(1) as u32;
            let rows = rows.div_ceil(block).saturating_mul(block).min(s.height);
            let mut y = 0;
            while y < s.height {
                let end = y.saturating_add(rows).min(s.height);
                jobs.push(DetileJob { first: i as u32, count: 1, band: Some((y, end)) });
                y = end;
            }
            i += 1;
            continue;
        }
        let start = i;
        let mut bytes = 0usize;
        while i < subresources.len() && bytes < job_bytes && (i == start || !banded(&subresources[i])) {
            bytes += subresources[i].bytes();
            i += 1;
        }
        jobs.push(DetileJob { first: start as u32, count: (i - start) as u32, band: None });
    }
}
