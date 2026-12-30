//! The console-image load: the whole-resource detile straight into the
//! upload staging, in the copy engine's footprint layout, then one
//! `CopyTextureRegion` per subresource.
//!
//! The console image is decoded once, at upload, by the uploading thread
//! (with the [`super::detile_pool`] for a large one), by the contract's walk
//! ([`Layout::detile_into`], split by [`enginehook_contract::texture::split_jobs`]): every mip, array slice,
//! cube face and 3D slice lands at its `GetCopyableFootprints` placement in
//! the staging slice the copy reads. There is no intermediate image, no
//! scratch buffer and no second GPU pass: the bytes are written once into
//! upload memory and copied once into the texture. A linear console image
//! takes the same walk (its console pitch is not the card's row pitch).

use enginehook_contract::texture::{Layout, Placement};
use windows::Win32::Graphics::Direct3D12::D3D12_PLACED_SUBRESOURCE_FOOTPRINT;

use super::TextureRefusal;

/// The walk's placements for a whole-resource load: one per subresource in
/// D3D12 order (`mip + slice * mips`), from the copy engine's own answer for
/// this resource. Each footprint must hold exactly the layout's mip: its row
/// bytes, row count and depth are the layout's tight element row, rows and
/// depth, or the load is `texture-footprint` (never a clamp).
pub(super) fn placements(
    layout: &Layout,
    first: u32,
    footprints: &[D3D12_PLACED_SUBRESOURCE_FOOTPRINT],
    rows: &[u32],
    row_bytes: &[u64],
) -> Result<Vec<Placement>, TextureRefusal> {
    let mips = layout.mips.len();
    if mips == 0 || footprints.len() != rows.len() || footprints.len() != row_bytes.len() {
        return Err(TextureRefusal::Footprint);
    }
    let element_bytes = u64::from(layout.desc.element_bytes);
    let mut out = Vec::with_capacity(footprints.len());
    for (index, ((f, &row_count), &bytes)) in footprints.iter().zip(rows).zip(row_bytes).enumerate() {
        let m = &layout.mips[(first as usize + index) % mips];
        let pitch = u64::from(f.Footprint.RowPitch);
        if bytes != u64::from(m.width) * element_bytes
            || row_count != m.height
            || f.Footprint.Depth.max(1) != m.depth.max(1)
            || pitch < bytes
        {
            return Err(TextureRefusal::Footprint);
        }
        let depth_pitch = pitch.checked_mul(u64::from(row_count)).ok_or(TextureRefusal::Footprint)?;
        out.push(Placement {
            offset: usize::try_from(f.Offset).map_err(|_| TextureRefusal::Footprint)?,
            row_pitch: usize::try_from(pitch).map_err(|_| TextureRefusal::Footprint)?,
            depth_pitch: usize::try_from(depth_pitch).map_err(|_| TextureRefusal::Footprint)?,
        });
    }
    Ok(out)
}
