//! Slot 9, `CopyFromSubresource(linear, plane, subresource, sample, source,
//! row pitch, slice pitch)`: the rows of one subresource of the
//! computer's layout copied out to the caller's rows.
//!
//! The one title caller is the computer wrapper's slot 5 (`call [rax+48h]` and
//! `call [r10+48h]`), reached from the readback item's fill: it converts the
//! item's CPU source (`item+0x18`) into a fresh engine allocation the item then
//! reads texels from (`plane 0`, `sample 0`, subresource = wrapper `+0x18`).
//! Natively that computer is linear and describes only the mip the item reads
//! (`linear-computer-call` rewrites the item's description: layout word
//! `0x100`, one mip) and its source is that mip at the linear pitch of its own
//! shape (`texture::cpu_source`), so the answer is a row copy with the same
//! offsets `Layout::detile` uses for a linear layout: one CPU pass, once per
//! item, exactly what the title asked for.
//!
//! A swizzled layout (the native item never builds one), another plane or
//! sample, a subresource other than the first (the native computer holds one
//! mip and the item reads slice 0) or rows and slices narrower than the
//! subresource are named refusals.

use enginehook_contract::texture::{Dimension, Layout, Swizzle};

/// Refusal names of slot 9 (all `xg-` prefixed, unique).
pub(super) const NULL_ARGUMENT: &str = "xg-copy-from-subresource-null-argument";
pub(super) const SHAPE: &str = "xg-copy-from-subresource-shape";
pub(super) const SWIZZLED: &str = "xg-copy-from-subresource-swizzled";
pub(super) const PITCH: &str = "xg-copy-from-subresource-pitch";

/// The rows slot 9 copies: source offset of row 0, source row stride, bytes
/// per row, row count, and a volume's slice count and source slice stride.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Rows {
    pub offset: usize,
    pub stride: usize,
    pub bytes: usize,
    pub rows: usize,
    pub slices: usize,
    pub slice_stride: usize,
}

impl Rows {
    #[cfg(test)]
    /// The source bytes the copy reads (from the base address).
    pub fn source_end(&self) -> usize {
        self.offset + (self.slices - 1) * self.slice_stride + (self.rows - 1) * self.stride + self.bytes
    }
}

/// Decodes one call into its rows, or the refusal name. Pure.
pub(super) fn rows(layout: &Layout, plane: u32, subresource: u32, sample: u32, row_pitch: u32, slice_pitch: u32) -> Result<Rows, &'static str> {
    if plane != 0 || sample != 0 || subresource != 0 {
        return Err(SHAPE);
    }
    if layout.desc.swizzle != Swizzle::LINEAR {
        return Err(SWIZZLED);
    }
    let m = layout.mips.first().ok_or(SHAPE)?;
    let n = layout.desc.element_bytes as usize;
    let rows = Rows {
        offset: usize::try_from(m.offset).map_err(|_| SHAPE)?,
        stride: m.pitch as usize * n,
        bytes: m.width as usize * n,
        rows: m.height as usize,
        slices: if layout.desc.dimension == Dimension::Tex3d { m.depth as usize } else { 1 },
        slice_stride: usize::try_from(layout.slice_size).map_err(|_| SHAPE)?,
    };
    if rows.rows == 0 || rows.bytes == 0 || rows.slices == 0 {
        return Err(SHAPE);
    }
    let slice = (rows.rows - 1) * row_pitch as usize + rows.bytes;
    if (row_pitch as usize) < rows.bytes || (rows.slices > 1 && (slice_pitch as usize) < slice) {
        return Err(PITCH);
    }
    Ok(rows)
}

/// Copies `rows` from `source` to `linear` at `row_pitch` and `slice_pitch`.
///
/// # Safety
/// `source` is readable for `rows.source_end()` bytes and `linear` writable
/// for `(rows.slices - 1) * slice_pitch + (rows.rows - 1) * row_pitch + rows.bytes` bytes; the two do not overlap.
pub(super) unsafe fn copy(rows: &Rows, source: *const u8, linear: *mut u8, row_pitch: usize, slice_pitch: usize) {
    for z in 0..rows.slices {
        for y in 0..rows.rows {
            let from = rows.offset + z * rows.slice_stride + y * rows.stride;
            // SAFETY: inside the extents the caller guarantees.
            unsafe {
                std::ptr::copy_nonoverlapping(source.add(from), linear.add(z * slice_pitch + y * row_pitch), rows.bytes);
            }
        }
    }
}
