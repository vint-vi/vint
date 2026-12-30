//! `XGTextureAddressComputer::GetResourceTiling` from the computed layout.
//!
//! For 2D shapes, single slice and array: a 64 KB layout answers its tile
//! count, the packed-mip description (the tail occupies one tile at index 0 of
//! each slice, the standard mips follow it in memory), the tile shape in texels
//! and the tilings of the standard mips; any other layout answers `E_FAIL` and
//! writes nothing. For an array the subresource index is
//! `slice * mips + mip`; the call covers subresources `first .. first +
//! requested` (clamped to `slices * mips`), writes the tiling of every standard
//! mip in that range at position `subresource - first` (packed mips leave
//! their entry untouched) and answers how many it wrote as `*count`; the start
//! tile of slice `s` is `s * slice_size / 64 KB + offset / 64 KB`. A 64 KB
//! volume answers `E_NOTIMPL` (measured): a named refusal.

use super::layout::{Computed, TILE_BYTES, XgPackedMipDesc, XgSubresourceTiling};
use enginehook_contract::texture::Dimension;

/// The library's whole answer for one call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TilingHead {
    pub total_tiles: u32,
    pub packed: XgPackedMipDesc,
    pub shape: [u32; 3],
    /// How many subresource tilings the call returns (`*pNumSubresourceTilings` out).
    pub count: u32,
}

/// Why a tiling call has no measured answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TilingRefusal {
    /// A 64 KB volume: the library answers `E_NOTIMPL`.
    Volume,
}

impl TilingRefusal {
    pub const fn name(self) -> &'static str {
        match self {
            TilingRefusal::Volume => "xg-tiling-volume",
        }
    }
}

impl Computed {
    /// `None` = not a 64 KB layout (`E_FAIL`, nothing written).
    pub fn tiling(&self, first: u32, requested: u32) -> Result<Option<TilingHead>, TilingRefusal> {
        let l = &self.layout;
        if l.alignment != TILE_BYTES {
            return Ok(None);
        }
        if l.desc.dimension == Dimension::Tex3d {
            return Err(TilingRefusal::Volume);
        }
        let standard = l.first_tail_mip;
        let packed = XgPackedMipDesc {
            standard_mips: standard as u8,
            packed_mips: (l.desc.mips - standard) as u8,
            _pad: 0,
            tiles_for_packed_mips: u32::from(standard < l.desc.mips),
            start_tile_index: 0,
        };
        let shape = [l.block[0] * l.desc.block, l.block[1] * l.desc.block, l.block[2]];
        let (mips, end) = self.tiling_range(first, requested);
        let count = (0..l.desc.depth)
            .map(|slice| {
                let start = u64::from(slice) * mips;
                let lo = start.max(u64::from(first));
                let hi = (start + u64::from(standard)).min(end);
                hi.saturating_sub(lo) as u32
            })
            .sum();
        Ok(Some(TilingHead { total_tiles: (l.size / TILE_BYTES) as u32, packed, shape, count }))
    }

    /// `(mips per slice, end)`: the call covers subresources `first..end`.
    fn tiling_range(&self, first: u32, requested: u32) -> (u64, u64) {
        let l = &self.layout;
        let mips = u64::from(l.desc.mips);
        let total = mips * u64::from(l.desc.depth);
        (mips, (u64::from(first) + u64::from(requested)).min(total))
    }

    /// The written entries of one call: `(position, tiling)`, position being
    /// `subresource - first`; packed mips are skipped (the library leaves them).
    pub fn subresource_tilings(&self, first: u32, requested: u32) -> impl Iterator<Item = (u32, XgSubresourceTiling)> + '_ {
        let (mips, end) = self.tiling_range(first, requested);
        let standard = u64::from(self.layout.first_tail_mip);
        (u64::from(first)..end)
            .filter(move |sub| sub % mips < standard)
            .map(move |sub| ((sub - u64::from(first)) as u32, self.subresource_tiling(sub)))
    }

    /// The tiling of standard subresource `sub` (`slice * mips + mip`, with
    /// `mip < first_tail_mip`) of a 64 KB 2D layout.
    fn subresource_tiling(&self, sub: u64) -> XgSubresourceTiling {
        let l = &self.layout;
        let mips = u64::from(l.desc.mips);
        let (slice, mip) = (sub / mips, (sub % mips) as usize);
        let m = &l.mips[mip];
        XgSubresourceTiling {
            width_in_tiles: m.pitch / l.block[0],
            height_in_tiles: (m.rows / l.block[1]) as u16,
            depth_in_tiles: 1,
            start_tile_index: (slice * (l.slice_size / TILE_BYTES) + m.offset / TILE_BYTES) as u32,
        }
    }
}
