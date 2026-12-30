//! Texture barriers that name a CPU-overwritten texture
//! (`crate::texture::common_rest`).
//!
//! The host texture stays in `COMMON`, which admits every access the engine
//! makes of it (shader resource, copy source, copy destination). The engine's
//! barriers name its own tracked layouts, so each is recorded `COMMON ->
//! COMMON` with the engine's syncs and `ACCESS_COMMON`. The one write layout
//! admitted is the engine's create layout, before only: the light-grid volume
//! starts in `UNORDERED_ACCESS`, where no GPU work ever wrote it. A barrier
//! into a layout the GPU writes means such a writer exists: it stops by name.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_LAYOUT, D3D12_BARRIER_LAYOUT_COMMON, D3D12_BARRIER_LAYOUT_COPY_DEST,
    D3D12_BARRIER_LAYOUT_COPY_SOURCE, D3D12_BARRIER_LAYOUT_DIRECT_QUEUE_GENERIC_READ,
    D3D12_BARRIER_LAYOUT_GENERIC_READ, D3D12_BARRIER_LAYOUT_SHADER_RESOURCE,
};

use super::barrier_groups::ConsoleTexture;
use super::barrier_table::{ACCESS_NO_ACCESS, LAYOUT_COMMON, LAYOUT_CONSOLE_PRESENT};

/// The refusal of a barrier `COMMON` does not stand for.
pub(super) const LAYOUT: &str = "barrier-common-rest-layout";

/// Whether a texture in `COMMON` admits the accesses the engine makes in
/// `layout`.
const fn stands_for(layout: u32) -> bool {
    layout == LAYOUT_CONSOLE_PRESENT
        || matches!(
            D3D12_BARRIER_LAYOUT(layout as i32),
            D3D12_BARRIER_LAYOUT_COMMON
                | D3D12_BARRIER_LAYOUT_GENERIC_READ
                | D3D12_BARRIER_LAYOUT_DIRECT_QUEUE_GENERIC_READ
                | D3D12_BARRIER_LAYOUT_SHADER_RESOURCE
                | D3D12_BARRIER_LAYOUT_COPY_SOURCE
                | D3D12_BARRIER_LAYOUT_COPY_DEST
        )
}

/// Whether the engine's `[before, after]` layouts on a texture it created in
/// `created` are ones `COMMON` stands for.
#[inline]
pub(super) const fn admitted(layout: [u32; 2], created: D3D12_BARRIER_LAYOUT) -> Result<(), &'static str> {
    if (stands_for(layout[0]) || layout[0] == created.0 as u32) && stands_for(layout[1]) { Ok(()) } else { Err(LAYOUT) }
}

/// The host form of the engine's `barrier` on a CPU-overwritten texture it
/// created in `created`.
#[inline]
pub(super) fn translate(barrier: &ConsoleTexture, created: D3D12_BARRIER_LAYOUT) -> Result<ConsoleTexture, &'static str> {
    admitted(barrier.layout, created)?;
    if barrier.flags != 0 {
        // A discard drops content only the CPU writes.
        return Err(LAYOUT);
    }
    // `SYNC_NONE` goes with `NO_ACCESS` alone; any other sync takes
    // `ACCESS_COMMON` (0), every access `COMMON` admits.
    let access = |a: u32| if a == ACCESS_NO_ACCESS { a } else { 0 };
    Ok(ConsoleTexture {
        layout: [LAYOUT_COMMON; 2],
        access: [access(barrier.access[0]), access(barrier.access[1])],
        ..*barrier
    })
}
