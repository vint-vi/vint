//! The textures the CPU rewrites for their whole life (`Purpose::Upload`: the
//! light-grid volumes, the UI atlases, the video planes) and their one host
//! layout, `COMMON`.
//!
//! Each write is a copy on an upload queue while lists of an earlier frame may
//! still sample the texture. In `COMMON` the copy moves no layout and discards
//! nothing. The engine keeps its own state for the texture and its barriers
//! name that state, so each live one is published here by its native pointer
//! with the layout the engine created it in;
//! `console::list::barrier_common` reads it to translate them. Registered at
//! create, removed in the owner's `Drop` before the texture is freed.

use std::ffi::c_void;
use std::sync::atomic::{AtomicI32, Ordering};

use enginehook_contract::refusal::Refusal;
use windows::Win32::Graphics::Direct3D12::D3D12_BARRIER_LAYOUT;

use super::ptr_table::PtrTable;

/// More live CPU-written textures than the table has indices for
/// (`ptr_table::MAX_KEYS`, 65,536). Live runs hold about 40 and 100 video
/// planes; each is a texture of its own, 64 KiB at least, so the memory budget
/// ends first.
pub const FULL: Refusal = Refusal::new("texture-common-rest-full");

/// The engine's create layout of each live one.
static TEXTURES: PtrTable<AtomicI32> = PtrTable::new();

pub(super) fn register(texture: usize, created: D3D12_BARRIER_LAYOUT) -> Result<(), Refusal> {
    if TEXTURES.insert(texture, |layout| layout.store(created.0, Ordering::Release)) { Ok(()) } else { Err(FULL) }
}

pub(super) fn unregister(texture: usize) {
    TEXTURES.remove(texture, |_| ());
}

/// The layout the engine created the live CPU-overwritten `texture` in;
/// `None` for any other texture.
#[inline]
pub fn of(texture: *mut c_void) -> Option<D3D12_BARRIER_LAYOUT> {
    TEXTURES.find(texture as usize).map(|(_, layout)| D3D12_BARRIER_LAYOUT(layout.load(Ordering::Acquire)))
}
