use super::*;

impl Layout {
    /// Whether this layout has a proven address for every texel: linear, or a
    /// swizzle with its micro pattern (the `*_X`/`*_T` modes have none).
    pub fn addressable(&self) -> bool {
        self.desc.swizzle == Swizzle::LINEAR || !self.pattern[0].is_empty()
    }

    pub(super) fn split(&self, z: u32) -> (u32, u32) {
        if self.thick {
            (z / self.block[2], z % self.block[2])
        } else {
            (z, 0)
        }
    }

    pub fn offset(&self, mip: u32, x: u32, y: u32, z: u32) -> Result<u64, Error> {
        let m = self.mips.get(mip as usize).ok_or(Error::Invalid)?;
        let depth = if self.desc.dimension == Dimension::Tex3d {
            m.depth
        } else {
            self.slices
        };
        let inside = x < m.width && y < m.height && z < depth;
        if !inside || !self.addressable() {
            return Err(if inside {
                Error::Unsupported
            } else {
                Error::Invalid
            });
        }
        let (slice, z) = self.split(z);
        let base = u64::from(slice) * self.slice_size + m.offset;
        if self.desc.swizzle == Swizzle::LINEAR {
            let row = u64::from(y) * u64::from(m.pitch) + u64::from(x);
            return Ok(base + row * u64::from(self.desc.element_bytes));
        }
        Ok(base + self.row(m, y, z) + self.column(m, x))
    }

    pub(super) fn row(&self, m: &Mip, y: u32, z: u32) -> u64 {
        let [bw, bh, _] = self.block;
        let log2 = self.alignment.trailing_zeros();
        let y = y + m.tail.map_or(0, |t| t.y);
        let blocks = u64::from(y / bh) * u64::from(m.pitch / bw);
        (blocks << log2) + u64::from(self.pattern[1][(y % bh) as usize] | self.pattern[2][z as usize])
    }

    pub(super) fn column(&self, m: &Mip, x: u32) -> u64 {
        let bw = self.block[0];
        let x = x + m.tail.map_or(0, |t| t.x);
        (u64::from(x / bw) << self.alignment.trailing_zeros())
            + u64::from(self.pattern[0][(x % bw) as usize])
    }

    pub fn detile_params(&self, mip: u32, slice: u32) -> Option<DetileParams> {
        let m = self.mips.get(mip as usize)?;
        let first = if self.desc.dimension == Dimension::Tex3d {
            if slice != 0 {
                return None;
            }
            0
        } else {
            slice
        };
        if first >= self.slices || !self.addressable() || self.size > u64::from(u32::MAX >> 1) {
            return None;
        }
        let linear = self.desc.swizzle == Swizzle::LINEAR;
        Some(DetileParams {
            linear,
            element_bytes: self.desc.element_bytes,
            width: m.width,
            height: m.height,
            depth: m.depth,
            first,
            slab: if self.thick { self.block[2] } else { 1 },
            slice_size: self.slice_size as u32,
            mip_offset: m.offset as u32,
            pitch: m.pitch,
            block_w: self.block[0],
            block_h: self.block[1],
            block_log2: self.alignment.trailing_zeros(),
            tail_x: m.tail.map_or(0, |t| t.x),
            tail_y: m.tail.map_or(0, |t| t.y),
        })
    }

    pub fn pattern_tables(&self) -> [&[u32]; 3] {
        [&self.pattern[0], &self.pattern[1], &self.pattern[2]]
    }

    pub fn coordinate(&self, offset: u64) -> Option<(u32, u32, u32, u32)> {
        if offset >= self.size || !self.addressable() {
            return None;
        }
        let bpe = u64::from(self.desc.element_bytes);
        let (slice, r) = ((offset / self.slice_size) as u32, offset % self.slice_size);
        let holds = |mip: u32, x: u32, y: u32, z: u32| {
            let at = self.offset(mip, x, y, z).ok()?;
            (at <= offset && offset < at + bpe).then_some((mip, x, y, z))
        };
        let [bw, bh, bd] = self.block;
        let z_of = |z_in: u32| if self.thick { slice * bd + z_in } else { slice };
        for (i, m) in self.mips.iter().enumerate() {
            if m.tail.is_some() {
                continue;
            }
            let i = i as u32;
            if self.desc.swizzle == Swizzle::LINEAR {
                let row = u64::from(m.pitch) * bpe;
                let bytes = row * u64::from(m.rows);
                if (m.offset..m.offset + bytes).contains(&r) {
                    let at = r - m.offset;
                    return holds(i, ((at % row) / bpe) as u32, (at / row) as u32, slice);
                }
                continue;
            }
            let per_row = u64::from(m.pitch / bw);
            let bytes = per_row * u64::from(m.rows / bh) * self.alignment;
            if !(m.offset..m.offset + bytes).contains(&r) {
                continue;
            }
            let at = r - m.offset;
            let block = at >> self.alignment.trailing_zeros();
            let within = (at & (self.alignment - 1)) as u32 & !(self.desc.element_bytes - 1);
            let x_base = (block % per_row) as u32 * bw;
            let y_base = (block / per_row) as u32 * bh;
            let part = |axis: usize| -> Option<u32> {
                let mask = self.pattern[axis].iter().fold(0, |m, &v| m | v);
                let bits = within & mask;
                self.pattern[axis].iter().position(|&v| v == bits).map(|p| p as u32)
            };
            let (xi, yi, zi) = (part(0)?, part(1)?, part(2).unwrap_or(0));
            return holds(i, x_base + xi, y_base + yi, z_of(zi));
        }
        if r >= self.alignment {
            return None;
        }
        let depth = if self.thick { bd } else { 1 };
        for i in self.first_tail_mip..self.mips.len() as u32 {
            let m = &self.mips[i as usize];
            for z_in in 0..depth.min(m.depth.max(1)) {
                for y in 0..m.height {
                    for x in 0..m.width {
                        if let Some(found) = holds(i, x, y, z_of(z_in)) {
                            return Some(found);
                        }
                    }
                }
            }
        }
        None
    }

    pub fn subresource_depth(&self, mip: u32) -> u32 {
        self.mips.get(mip as usize).map_or(0, |m| m.depth)
    }

    pub fn bytes_from(&self, first: u32) -> u64 {
        let whole = first == 0
            || self.slices != 1
            || self.thick
            || self.desc.dimension == Dimension::Tex3d
            || self.desc.samples != 1
            || first >= self.desc.mips;
        if whole {
            return self.size;
        }
        self.mips[first as usize..]
            .iter()
            .map(|m| match m.tail {
                Some(_) => self.alignment,
                None => m.offset + u64::from(m.pitch) * u64::from(m.rows) * u64::from(self.desc.element_bytes),
            })
            .max()
            .unwrap_or(self.size)
            .min(self.size)
    }
}
