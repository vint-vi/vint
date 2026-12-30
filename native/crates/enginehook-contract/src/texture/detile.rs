//! The one-time whole-resource decode: every mip of every array slice (cube
//! faces are array slices, a 3D mip holds all its depth slices) of a console
//! image into tightly packed linear subresources in D3D12 subresource order.
//!
//! This is the CPU reference for the import-time decode: the source is the
//! console image the resource file carries (the layout the engine's builder
//! chose, see [`builder_layout`] and [`suggest_swizzle`]); the output is the
//! host image an upload copies once. Nothing here is called per frame.

use super::*;
use crate::refusal::Refusal;

/// One host subresource in a [`Linear`] image. `width`/`height` count
/// elements (a block for a block-compressed format); rows are tightly packed
/// (`row_pitch = width * element_bytes`) and depth slices follow each other
/// (`depth_pitch = row_pitch * height`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Subresource {
    pub mip: u32,
    pub slice: u32,
    pub offset: usize,
    pub width: u32,
    pub height: u32,
    pub depth: u32,
    pub row_pitch: usize,
    pub depth_pitch: usize,
}

impl Subresource {
    pub fn bytes(&self) -> usize {
        self.depth_pitch * self.depth as usize
    }
}

/// A decoded host image: the bytes and where each subresource lives.
/// `subresources[mip + slice * mips]` is D3D12 subresource `mip + slice * mips`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Linear {
    pub bytes: Vec<u8>,
    pub subresources: Vec<Subresource>,
}

/// Why a whole-resource decode was refused. Each arm has a stable name
/// ([`DetileRefusal::refusal`]); nothing is clamped, zero-filled or guessed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetileRefusal {
    /// The swizzle has no proven address for this description: MSAA or a
    /// `*_X`/`*_T` mode.
    Unaddressable,
    /// The console image is shorter than the layout's whole size.
    SourceSize { need: u64, have: u64 },
    /// The host image would not fit in memory addressing.
    TooLarge,
    /// A caller's [`Placement`] list does not hold the layout's subresources:
    /// wrong count, a row pitch shorter than the tight row, a depth pitch
    /// shorter than the rows, or a placement outside the output.
    Footprint,
}

/// Where one host subresource lands in a caller's buffer: a D3D12 placed
/// footprint (`GetCopyableFootprints`) reduced to the three numbers the walk
/// needs. `offset` is from the start of the output slice; `depth_pitch` is
/// `row_pitch` times the footprint's row count.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Placement {
    pub offset: usize,
    pub row_pitch: usize,
    pub depth_pitch: usize,
}

impl DetileRefusal {
    pub const fn refusal(self) -> Refusal {
        Refusal::new(match self {
            DetileRefusal::Unaddressable => "texture-detile-unaddressable",
            DetileRefusal::SourceSize { .. } => "texture-detile-source-size",
            DetileRefusal::TooLarge => "texture-detile-too-large",
            DetileRefusal::Footprint => "texture-detile-footprint",
        })
    }
}

impl Layout {
    /// The number of array slices a host image of this layout holds (the 3D
    /// depth is inside each mip, so a 3D layout has one).
    pub fn host_slices(&self) -> u32 {
        if self.desc.dimension == Dimension::Tex3d {
            1
        } else {
            self.desc.depth
        }
    }

    /// The tightly packed host footprint in D3D12 subresource order.
    pub fn linear_footprint(&self) -> Result<Vec<Subresource>, DetileRefusal> {
        let n = self.desc.element_bytes as usize;
        let mut offset = 0usize;
        let mut out = Vec::with_capacity((self.host_slices() * self.desc.mips) as usize);
        for slice in 0..self.host_slices() {
            for (mip, m) in self.mips.iter().enumerate() {
                let row_pitch = (m.width as usize).checked_mul(n).ok_or(DetileRefusal::TooLarge)?;
                let depth_pitch = row_pitch.checked_mul(m.height as usize).ok_or(DetileRefusal::TooLarge)?;
                let s = Subresource {
                    mip: mip as u32,
                    slice,
                    offset,
                    width: m.width,
                    height: m.height,
                    depth: m.depth,
                    row_pitch,
                    depth_pitch,
                };
                offset = offset.checked_add(s.bytes()).ok_or(DetileRefusal::TooLarge)?;
                out.push(s);
            }
        }
        Ok(out)
    }

    pub(super) fn check_whole(&self, tiled_len: usize) -> Result<Vec<Subresource>, DetileRefusal> {
        if !self.addressable() {
            return Err(DetileRefusal::Unaddressable);
        }
        if (tiled_len as u64) < self.size {
            return Err(DetileRefusal::SourceSize {
                need: self.size,
                have: tiled_len as u64,
            });
        }
        self.linear_footprint()
    }

    /// Decodes the whole console image once into a [`Linear`] host image.
    pub fn detile_resource(&self, tiled: &[u8]) -> Result<Linear, DetileRefusal> {
        let subresources = self.check_whole(tiled.len())?;
        let total = subresources.last().map_or(0, |s| s.offset + s.bytes());
        let mut bytes = vec![0u8; total];
        let placements: Vec<Placement> = subresources
            .iter()
            .map(|s| Placement { offset: s.offset, row_pitch: s.row_pitch, depth_pitch: s.depth_pitch })
            .collect();
        self.detile_placed(tiled, &subresources, &mut bytes, &placements)?;
        Ok(Linear { bytes, subresources })
    }

    /// Decodes the whole console image once, straight into `out` at the
    /// caller's placements (one per subresource, D3D12 subresource order
    /// `mip + slice * mips`): the upload staging in the copy engine's
    /// footprint layout, with no intermediate image. Bytes between rows and
    /// between subresources are not written. Every row is written exactly
    /// once, in linear order.
    pub fn detile_into(
        &self,
        tiled: &[u8],
        out: &mut [u8],
        placements: &[Placement],
    ) -> Result<(), DetileRefusal> {
        let subresources = self.check_whole(tiled.len())?;
        self.detile_placed(tiled, &subresources, out, placements)
    }

    /// Decodes subresources `first..first + count`, mips of one host slice
    /// (the streamed-texture upgrade: one stream covers whole mips of every
    /// slice), straight into `out`
    /// at the caller's placements, one per mip in order. `tiled` is the whole console image
    /// buffer (only the bytes of those mips are read).
    pub fn detile_mips_into(
        &self,
        tiled: &[u8],
        first: u32,
        count: u32,
        out: &mut [u8],
        placements: &[Placement],
    ) -> Result<(), DetileRefusal> {
        let subresources = self.check_whole(tiled.len())?;
        let range = self.mip_range(first, count)?;
        self.detile_placed(tiled, &subresources[range], out, placements)
    }

    /// Subresources `first..first + count` of one host slice's mips, as an
    /// index range of the whole footprint (D3D12 order `mip + slice * mips`;
    /// the range never crosses a slice).
    pub(super) fn mip_range(&self, first: u32, count: u32) -> Result<std::ops::Range<usize>, DetileRefusal> {
        let end = first.checked_add(count).ok_or(DetileRefusal::Footprint)?;
        let mips = self.desc.mips;
        if count == 0 || mips == 0 || first % mips + count > mips || end > mips * self.host_slices() {
            return Err(DetileRefusal::Footprint);
        }
        Ok(first as usize..end as usize)
    }

    fn detile_placed(
        &self,
        tiled: &[u8],
        subresources: &[Subresource],
        out: &mut [u8],
        placements: &[Placement],
    ) -> Result<(), DetileRefusal> {
        if placements.len() != subresources.len() {
            return Err(DetileRefusal::Footprint);
        }
        for (s, p) in subresources.iter().zip(placements) {
            let need = placed_end(s, p)?;
            if need > out.len() {
                return Err(DetileRefusal::Footprint);
            }
            self.detile(tiled, s.mip, s.slice, &mut out[p.offset..need], p.row_pitch, p.depth_pitch)
                .map_err(|_| DetileRefusal::Unaddressable)?;
        }
        Ok(())
    }

    /// The inverse of [`Layout::detile_resource`]: writes a [`Linear`] host
    /// image into a console image of `self.size` bytes. Used by tests and by
    /// the dump tool's self-check; padding bytes the walk never addresses
    /// stay zero.
    pub fn tile_resource(&self, linear: &Linear) -> Result<Vec<u8>, DetileRefusal> {
        let size = usize::try_from(self.size).map_err(|_| DetileRefusal::TooLarge)?;
        let mut tiled = vec![0u8; size];
        let subresources = self.check_whole(size)?;
        if subresources != linear.subresources {
            return Err(DetileRefusal::Unaddressable);
        }
        for s in &subresources {
            let input = &linear.bytes[s.offset..s.offset + s.bytes()];
            self.tile(&mut tiled, s.mip, s.slice, input, s.row_pitch, s.depth_pitch)
                .map_err(|_| DetileRefusal::Unaddressable)?;
        }
        Ok(tiled)
    }
}

/// The end of subresource `s` placed at `p` in the output: its last row of
/// its last depth slice ends at the tight width. A row pitch shorter than
/// the tight row or a depth pitch shorter than the rows is `Footprint`.
pub(super) fn placed_end(s: &Subresource, p: &Placement) -> Result<usize, DetileRefusal> {
    let rows_fit = p.row_pitch >= s.row_pitch
        && p.depth_pitch >= p.row_pitch.checked_mul(s.height as usize).ok_or(DetileRefusal::Footprint)?;
    if !rows_fit {
        return Err(DetileRefusal::Footprint);
    }
    (s.depth as usize - 1)
        .checked_mul(p.depth_pitch)
        .and_then(|at| at.checked_add((s.height as usize - 1).checked_mul(p.row_pitch)?))
        .and_then(|at| at.checked_add(s.row_pitch))
        .and_then(|len| p.offset.checked_add(len))
        .ok_or(DetileRefusal::Footprint)
}
