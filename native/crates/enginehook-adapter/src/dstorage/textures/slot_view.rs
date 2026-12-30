//! The streamed slot's view, written natively.
//!
//! The engine writes a slot texture's SRV at two live decisions, both knowing the slot: the flush's
//! downgrade clamp (row `flush_view`) and the finalise (`textures::finalise`). A slot texture holds only
//! the chain from its top mip (`residency`), so the native write is the engine's desc with
//! `MostDetailedMip - top` (`MipLevels` already counts from `mip` to the chain's end); `top` is the book
//! entry's own mip count against the record's (`residency::current`).
//!
//! **No wait.** The drain runs the blocks that are ready, in flush order, before
//! the retire (it stops at a head job whose frame gate `job+0x88` is not reached or
//! whose readiness call does not answer 1, and retires all the same), and the flush
//! runs while blocks' loads are on their way, so the record's `+0x20` can be the
//! texture of a raise that has not ended. A later job's flush is always applied when
//! an earlier one retires; its block only when it has run. The mips the title names here are always ones it
//! was told of before, so a texture of the slot has them: the view is written on the
//! newest whose named mips are proven (`residency::showable`). The raise's own
//! finalise then writes it on the newer one.
//!
//! Engine desc: format = `+0x3F`, mapping `0x1688`, `mip == 15` -> `+0x42 - 1`; array `+0x3C`, kind
//! `+0x3E`, `+0x45` bit 7:
//! - array >= 2 and kind < 2, or kind 2 and array >= 7, or bit 7:
//!   `TEXTURE2DARRAY {mip, n - mip, 0, kind == 3 ? 1 : array, format == 22, 0}`;
//! - kind 2: `TEXTURECUBE {mip, n - mip, 0}`;
//! - kind 3 and array >= 2: `TEXTURE3D {mip, n - mip, 0}`;
//! - else `TEXTURE2D {mip, n - mip, format == 22, 0}`.

use enginehook_contract::refusal::{Refusal, Value, stop_with};
use enginehook_telemetry::count;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_SHADER_RESOURCE_VIEW_DESC, D3D12_SHADER_RESOURCE_VIEW_DESC_0, D3D12_SRV_DIMENSION, D3D12_TEX2D_ARRAY_SRV,
    D3D12_TEX2D_SRV, D3D12_TEX3D_SRV, D3D12_TEXCUBE_SRV,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use super::residency;
use super::sites::SEAM_STREAM;
use crate::device::{self, DeviceOwner};
use crate::texture::record::off;

/// The engine `mip` is above the texture's top: the view would name a mip
/// the texture does not hold.
pub const VIEW_BASE: Refusal = Refusal::new("texture-residency-view-base");
/// No texture of the slot has every mip the view names, written and proven.
pub const NOT_RESIDENT: Refusal = Refusal::new("texture-residency-not-resident");
/// The native SRV create refused the desc, or the record has no view object.
pub const VIEW: Refusal = Refusal::new("texture-residency-view");

/// The engine's "every mip from the last" view argument.
pub(super) const LAST_MIP: u32 = 15;
/// `D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING` (the engine's `5768`).
const MAPPING: u32 = 0x1688;
/// The engine format whose views read plane 1.
const PLANE_ONE_FORMAT: u8 = 22;
/// The view object's descriptor pointer (`view+0x18`) and the record's view
/// object (`rec+0x28`).
const VIEW_OBJECT: usize = 0x28;
const VIEW_DESCRIPTOR: usize = 0x18;

/// The record fields the engine's desc reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SlotShape {
    pub array: u16,
    pub kind: u8,
    pub format: u8,
    pub mips: u8,
    pub flags_d: u8,
}

impl SlotShape {
    /// # Safety
    /// `rec` is readable through `+0x45`.
    pub unsafe fn read(rec: *const u8) -> Self {
        // SAFETY: by this function's contract.
        unsafe {
            Self {
                array: rec.add(off::DEPTH_OR_ARRAY).cast::<u16>().read_unaligned(),
                kind: rec.add(off::KIND).read(),
                format: rec.add(off::FORMAT).read(),
                mips: rec.add(off::MIPS).read(),
                flags_d: rec.add(off::FLAGS_D).read(),
            }
        }
    }

    /// The engine's `mip` argument as the most detailed whole-chain mip.
    pub fn mip(&self, mip: u32) -> u32 {
        if mip == LAST_MIP { u32::from(self.mips).saturating_sub(1) } else { mip }
    }
}

/// The engine's console SRV desc of `shape` from whole-chain mip `mip` (after
/// [`SlotShape::mip`]) on a texture holding the chain from `top` (pure).
pub fn srv_desc(shape: &SlotShape, mip: u32, top: u32) -> Result<D3D12_SHADER_RESOURCE_VIEW_DESC, Refusal> {
    let n = u32::from(shape.mips);
    if mip < top || mip >= n {
        return Err(VIEW_BASE);
    }
    let (first, levels) = (mip - top, n - mip);
    let plane = u32::from(shape.format == PLANE_ONE_FORMAT);
    let array = u32::from(shape.array);
    let arrayed = (array >= 2 && shape.kind < 2) || (shape.kind == 2 && array >= 7) || shape.flags_d & 0x80 != 0;
    let (dimension, union) = if arrayed {
        let size = if shape.kind == 3 { 1 } else { array };
        let a = D3D12_TEX2D_ARRAY_SRV { MostDetailedMip: first, MipLevels: levels, FirstArraySlice: 0, ArraySize: size, PlaneSlice: plane, ResourceMinLODClamp: 0.0 };
        (5, D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture2DArray: a })
    } else if shape.kind == 2 {
        let c = D3D12_TEXCUBE_SRV { MostDetailedMip: first, MipLevels: levels, ResourceMinLODClamp: 0.0 };
        (9, D3D12_SHADER_RESOURCE_VIEW_DESC_0 { TextureCube: c })
    } else if shape.kind == 3 && array >= 2 {
        let v = D3D12_TEX3D_SRV { MostDetailedMip: first, MipLevels: levels, ResourceMinLODClamp: 0.0 };
        (8, D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture3D: v })
    } else {
        let t = D3D12_TEX2D_SRV { MostDetailedMip: first, MipLevels: levels, PlaneSlice: plane, ResourceMinLODClamp: 0.0 };
        (4, D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Texture2D: t })
    };
    Ok(D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT(i32::from(shape.format)),
        ViewDimension: D3D12_SRV_DIMENSION(dimension),
        Shader4ComponentMapping: MAPPING,
        Anonymous: union,
    })
}

/// [`write_held`] for mips the slot must have ([`NOT_RESIDENT`]).
///
/// # Safety
/// As [`write_held`].
pub unsafe fn write(owner: &DeviceOwner, rec: *const u8, mip: u32) -> Result<(), Refusal> {
    // SAFETY: by this function's contract.
    if unsafe { write_held(owner, rec, mip) }? { Ok(()) } else { Err(NOT_RESIDENT) }
}

/// Writes the slot record's view at the engine's `mip` (15: the last mip):
/// on the newest texture of the slot whose named mips are proven, re-based to
/// its top; the null descriptor when the record names no texture. False, and
/// the view as it was: no texture of the slot has them.
///
/// # Safety
/// `rec` is a live slot record (readable through `+0x45`) whose view object
/// `+0x28` holds its descriptor pointer at `+0x18`.
pub unsafe fn write_held(owner: &DeviceOwner, rec: *const u8, mip: u32) -> Result<bool, Refusal> {
    // SAFETY: by this function's contract.
    let shape = unsafe { SlotShape::read(rec) };
    let mip = shape.mip(mip);
    // SAFETY: as above.
    let view = unsafe { rec.add(VIEW_OBJECT).cast::<usize>().read_unaligned() };
    if view == 0 {
        return Err(VIEW);
    }
    // SAFETY: the engine's view object.
    let dst = unsafe { ((view + VIEW_DESCRIPTOR) as *const usize).read_unaligned() };
    // SAFETY: as above.
    let current = unsafe { residency::current(owner, rec, u16::from(shape.mips)) }?;
    let (raw, top) = match current {
        None => (0, 0),
        Some(now) => {
            let Some(shown) = residency::showable(owner, now, u16::from(shape.mips), mip)? else { return Ok(false) };
            if shown.key != now.key {
                count!(super::RESIDENCY_VIEWS_OLDER);
            }
            (shown.raw, shown.top)
        }
    };
    let desc = srv_desc(&shape, mip, top)?;
    // The slot is in use: a recording thread may be copying it into a table.
    enginehook_d3d12::descriptor::view::rewrite_srv(owner.backend().device(), raw as *mut core::ffi::c_void, &desc, dst).map_err(|why| {
        tracing::error!(seam = SEAM_STREAM, why, "texture-residency: slot view refused");
        VIEW
    })?;
    count!(super::RESIDENCY_VIEWS);
    Ok(true)
}

/// Redirect of the flush's call: the downgrade clamp's view, written natively.
pub extern "system" fn flush_view(slot_index: usize, mip: u32) -> u64 {
    let f = super::engine::facts();
    let owner = device::owner().unwrap_or_else(|| refuse(super::engine::DEVICE_MISSING, slot_index, mip, 0));
    // SAFETY: the thunk's own read (`movzx ecx, cx`; `shl ecx, 4`; slot
    // table qword): the flush's live slot and its record.
    let rec = unsafe { ((f.slot_table as *const usize).read() + 16 * (slot_index & 0xFFFF)) as *const *const u8 };
    // SAFETY: as above.
    let rec = unsafe { rec.read() };
    if rec.is_null() {
        refuse(super::engine::SLOT_UNCONSTRUCTED, slot_index, mip, 0);
    }
    // SAFETY: the slot's live record.
    if let Err(refusal) = unsafe { write(owner, rec, mip) } {
        refuse(refusal, slot_index, mip, rec as usize);
    }
    0
}

#[cold]
#[inline(never)]
fn refuse(refusal: Refusal, slot_index: usize, mip: u32, rec: usize) -> ! {
    count!(super::STREAM_REFUSED);
    stop_with(
        SEAM_STREAM,
        refusal,
        &[("call", Value::Name("flush-view")), ("slot_index", Value::U((slot_index & 0xFFFF) as u64)), ("mip", Value::U(u64::from(mip))), ("record", Value::Hex(rec as u64))],
    )
}

#[cfg(test)]
#[path = "tests_slot_view.rs"]
mod tests;
