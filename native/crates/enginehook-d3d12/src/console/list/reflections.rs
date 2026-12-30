// VINT, 2026-12-30. Adapted from the VINT renderer for EngineHook.
//! Only direct pool lists carry a per-submission retirement clock.
use super::{ListKind, This, this_ref};
use crate::ray_regeneration as rays;
use windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList;

pub(super) fn after(this: This, native: &ID3D12GraphicsCommandList) -> Result<(), &'static str> {
    if !rays::enabled() {
        return Ok(());
    }
    let Some(list) = this_ref(this) else {
        return Ok(());
    };
    if !list.pool || list.kind() != Some(ListKind::Direct) {
        return Ok(());
    }
    let Some(barriers) = list.barriers.as_ref() else {
        return Ok(());
    };
    let bound = list.carry.get();
    if !bound.reflection_ready() {
        return Ok(());
    }
    let (Some(a), Some(b)) = (bound.compute.first_word(0), bound.compute.first_word(1)) else {
        return Ok(());
    };
    if rays::after(
        (this as usize, list.generation()),
        native,
        barriers,
        bound.pipeline_raw(),
        [a, b],
    ) {
        if !crate::descriptor::heaps::bind_to(native) {
            return Err("reflection-heaps");
        }
        bound.apply(native, true, list.newer.as_ref(), list.bias_list.as_ref())?;
    }
    Ok(())
}

pub(super) struct Lighting<'a> {
    native: &'a ID3D12GraphicsCommandList,
    original: u32,
}

pub(super) fn bind(this: This, native: &ID3D12GraphicsCommandList) -> Option<Lighting<'_>> {
    if !rays::enabled() {
        return None;
    }
    let list = this_ref(this)?;
    if !list.pool || list.kind() != Some(ListKind::Direct) {
        return None;
    }
    let bound = list.carry.get();
    if !bound.reflection_ready() {
        return None;
    }
    let channel = rays::lighting(bound.pipeline_raw())?;
    let original = bound.graphics.first_word(0)?;
    let replacement = rays::shadow((this as usize, list.generation()), original, channel)?;
    // SAFETY: the title already bound table zero here. The paired CBV
    // table stays as-is, since its constants have not changed.
    unsafe {
        native.SetGraphicsRoot32BitConstant(0, replacement, 0);
    }
    Some(Lighting { native, original })
}

impl Drop for Lighting<'_> {
    fn drop(&mut self) {
        // SAFETY: the synchronous draw has returned on the same open list.
        unsafe {
            self.native
                .SetGraphicsRoot32BitConstant(0, self.original, 0);
        }
    }
}
