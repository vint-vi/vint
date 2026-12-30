use super::*;

impl Layout {
    // TODO(texture-detile): this CPU walk is the first sink: correct,
    // deterministic and measurable. When the texture path lands, hot formats
    // may move to a GPU-compute or hybrid detile. That choice must be a plan
    // field decoded at the create/source seam, never a size/format heuristic
    // here. Keep this CPU path as the reference implementation for odd shapes
    // and for tests even after a GPU sink exists.
    pub fn detile(
        &self,
        tiled: &[u8],
        mip: u32,
        slice: u32,
        linear: &mut [u8],
        row_pitch: usize,
        depth_pitch: usize,
    ) -> Result<(), Error> {
        self.walk::<true>(tiled, linear, mip, slice, row_pitch, depth_pitch, None)
    }

    /// [`Layout::detile`] of the element rows `rows` of a one-deep
    /// subresource only: `linear` starts at row `rows.start` (its row 0 is
    /// that row). A band of a large mip, decoded by one worker of a split
    /// decode into its own disjoint output window.
    #[allow(clippy::too_many_arguments)]
    pub fn detile_rows(
        &self,
        tiled: &[u8],
        mip: u32,
        slice: u32,
        linear: &mut [u8],
        row_pitch: usize,
        rows: std::ops::Range<u32>,
    ) -> Result<(), Error> {
        let m = self.mips.get(mip as usize).ok_or(Error::Invalid)?;
        if m.depth != 1 || rows.start >= rows.end || rows.end > m.height {
            return Err(Error::Invalid);
        }
        let depth_pitch = row_pitch * (rows.end - rows.start) as usize;
        self.walk::<true>(tiled, linear, mip, slice, row_pitch, depth_pitch, Some(rows))
    }

    pub fn tile(
        &self,
        tiled: &mut [u8],
        mip: u32,
        slice: u32,
        linear: &[u8],
        row_pitch: usize,
        depth_pitch: usize,
    ) -> Result<(), Error> {
        self.walk::<false>(linear, tiled, mip, slice, row_pitch, depth_pitch, None)
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) fn walk<const DETILE: bool>(
        &self,
        src: &[u8],
        dst: &mut [u8],
        mip: u32,
        slice: u32,
        row_pitch: usize,
        depth_pitch: usize,
        rows: Option<std::ops::Range<u32>>,
    ) -> Result<(), Error> {
        let m = self.mips.get(mip as usize).ok_or(Error::Invalid)?;
        let depth = m.depth;
        // The element rows walked; linear row 0 is `rows.start`.
        let rows = rows.unwrap_or(0..m.height);
        let height = rows.end - rows.start;
        let first = if self.desc.dimension == Dimension::Tex3d {
            if slice != 0 {
                return Err(Error::Invalid);
            }
            0
        } else {
            slice
        };
        if first >= self.slices {
            return Err(Error::Invalid);
        }
        if !self.addressable() {
            return Err(Error::Unsupported);
        }
        let n = self.desc.element_bytes as usize;
        let bytes = m.width as usize * n;
        let slice_bytes = (height as usize - 1)
            .checked_mul(row_pitch)
            .and_then(|offset| offset.checked_add(bytes))
            .ok_or(Error::TooSmall)?;

        if depth > 1 && depth_pitch < slice_bytes {
            return Err(Error::TooSmall);
        }

        let need = (depth as usize - 1)
            .checked_mul(depth_pitch)
            .and_then(|offset| offset.checked_add(slice_bytes))
            .ok_or(Error::TooSmall)?;
        let (tiled_len, linear_len) = if DETILE {
            (src.len(), dst.len())
        } else {
            (dst.len(), src.len())
        };
        let tiled_need = if DETILE { self.bytes_from(mip) } else { self.size };
        if tiled_len < tiled_need as usize || linear_len < need || row_pitch < bytes {
            return Err(Error::TooSmall);
        }
        let linear = self.desc.swizzle == Swizzle::LINEAR;
        let mut runs = Vec::new();
        if !linear {
            let mut first_linear = 0;
            let mut first_tiled = self.column(m, 0) as usize;
            for x in 1..m.width {
                let offset = self.column(m, x) as usize;
                let at = x as usize * n;
                if offset != first_tiled + (at - first_linear) {
                    runs.push((first_tiled, first_linear, at - first_linear));
                    first_tiled = offset;
                    first_linear = at;
                }
            }
            runs.push((first_tiled, first_linear, bytes - first_linear));
        }
        let (body, last) = runs.split_at(runs.len().saturating_sub(1));
        let chunk_size = body.first().map(|run| run.2).filter(|&size| {
            body.iter()
                .all(|&(offset, _, len)| len == size && offset.is_multiple_of(size))
        });
        for z in 0..depth {
            let (s, inner) = self.split(first + z);
            let base = u64::from(s) * self.slice_size + m.offset;
            for y in rows.clone() {
                let linear_row = z as usize * depth_pitch + (y - rows.start) as usize * row_pitch;
                if linear {
                    let tiled_row = base + u64::from(y) * u64::from(m.pitch) * n as u64;
                    copy_run::<DETILE>(src, dst, tiled_row as usize, linear_row, bytes);
                } else {
                    let tiled_row = (base + self.row(m, y, inner)) as usize;
                    match chunk_size {
                        Some(8) if tiled_row.is_multiple_of(8) => {
                            copy_runs::<8, DETILE>(src, dst, body, tiled_row, linear_row)
                        }
                        Some(16) if tiled_row.is_multiple_of(16) => {
                            copy_runs::<16, DETILE>(src, dst, body, tiled_row, linear_row)
                        }
                        Some(32) if tiled_row.is_multiple_of(32) => {
                            copy_runs::<32, DETILE>(src, dst, body, tiled_row, linear_row)
                        }
                        _ => copy_runs::<0, DETILE>(src, dst, body, tiled_row, linear_row),
                    }
                    copy_runs::<0, DETILE>(src, dst, last, tiled_row, linear_row);
                }
            }
        }
        Ok(())
    }

}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DetileParams {
    pub linear: bool,
    pub element_bytes: u32,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub first: u32,
    pub slab: u32,
    pub slice_size: u32,
    pub mip_offset: u32,
    pub pitch: u32,
    pub block_w: u32,
    pub block_h: u32,
    pub block_log2: u32,
    pub tail_x: u32,
    pub tail_y: u32,
}

impl DetileParams {
    pub fn address(&self, tables: [&[u32]; 3], x: u32, y: u32, z: u32) -> u64 {
        let z = self.first + z;
        let (slice, inner) = (z / self.slab, z % self.slab);
        let base = u64::from(slice) * u64::from(self.slice_size) + u64::from(self.mip_offset);
        let n = u64::from(self.element_bytes);
        if self.linear {
            return base + (u64::from(y) * u64::from(self.pitch) + u64::from(x)) * n;
        }
        let (x, y) = (x + self.tail_x, y + self.tail_y);
        let row = (u64::from(y / self.block_h) * u64::from(self.pitch / self.block_w)) << self.block_log2;
        let column = u64::from(x / self.block_w) << self.block_log2;
        base + row
            + column
            + u64::from(tables[1][(y % self.block_h) as usize] | tables[2][inner as usize])
            + u64::from(tables[0][(x % self.block_w) as usize])
    }
}

pub(super) fn copy_run<const DETILE: bool>(
    src: &[u8],
    dst: &mut [u8],
    tiled: usize,
    linear: usize,
    len: usize,
) {
    let (from, to) = if DETILE {
        (tiled, linear)
    } else {
        (linear, tiled)
    };
    dst[to..][..len].copy_from_slice(&src[from..][..len]);
}

pub(super) fn copy_runs<const N: usize, const DETILE: bool>(
    src: &[u8],
    dst: &mut [u8],
    runs: &[(usize, usize, usize)],
    tiled_row: usize,
    linear_row: usize,
) {
    if N == 0 {
        for &(tiled, linear, len) in runs {
            copy_run::<DETILE>(src, dst, tiled_row + tiled, linear_row + linear, len);
        }
    } else if DETILE {
        let tiled = src.as_chunks::<N>().0;
        let linear = dst[linear_row..][..runs.len() * N].as_chunks_mut::<N>().0;
        for (out, &(offset, ..)) in linear.iter_mut().zip(runs) {
            *out = tiled[(tiled_row + offset) / N];
        }
    } else {
        let tiled = dst.as_chunks_mut::<N>().0;
        let linear = src[linear_row..][..runs.len() * N].as_chunks::<N>().0;
        for (input, &(offset, ..)) in linear.iter().zip(runs) {
            tiled[(tiled_row + offset) / N] = *input;
        }
    }
}
