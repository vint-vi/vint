//! Keep a refreshed, repeatedly sampled performance panel in CPU-visible
//! local memory. Never replace or edit a buffer an older list may read.
use super::{ID3D12Resource, Place, Surface};
use crate::{host::Host, hostmem::Pool};
use std::sync::{
    LazyLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};

pub(super) fn enabled() -> bool {
    static ON: LazyLock<bool> =
        LazyLock::new(|| std::env::var("VINT_NATIVE_PANEL_UPLOAD").as_deref() == Ok("1"));
    cfg!(test) && *ON
}

pub(super) fn eligible(place: Place, surface: Surface, masked: bool) -> bool {
    place == Place::Corner && surface == Surface::Hud(2) && masked
}

// A committed buffer rounds up to the default placement alignment. Allow
// room for the next immutable refresh as well as this one.
fn room(bytes: u64, memory: Option<[u64; 4]>) -> bool {
    const ALIGN: u64 = 64 * 1024;
    let Some([budget, used, ..]) = memory else {
        return false;
    };
    bytes != 0
        && bytes
            .checked_next_multiple_of(ALIGN)
            .and_then(|n| n.checked_mul(2))
            .is_some_and(|needed| budget.saturating_sub(used) >= needed)
}

pub(super) fn local(h: &Host, bytes: u64) -> Option<(ID3D12Resource, *mut u8)> {
    static ATTEMPTS: AtomicU64 = AtomicU64::new(0);
    static LOCAL: AtomicU64 = AtomicU64::new(0);
    let supported = h.gpu_upload_supported();
    let available = supported && room(bytes, h.video_memory());
    let allocation = if available {
        h.card_mapped_buffer(Pool::Upload, bytes)
    } else {
        None
    };
    if allocation.is_some() {
        crate::made::at("card-mapped buffer", bytes);
    }
    // One sample per new immutable panel image, not per presentation.
    let refreshes = ATTEMPTS.fetch_add(1, Relaxed) + 1;
    let yes = u64::from(allocation.is_some());
    let local = LOCAL.fetch_add(yes, Relaxed) + yes;
    if refreshes <= 3 || refreshes.is_multiple_of(16) || (yes == 1 && local == 1) {
        tracing::info!(
            refreshes,
            local,
            bytes,
            supported,
            available,
            "native panel upload"
        );
    }
    allocation
}

pub(super) fn finish(resource: &ID3D12Resource) {
    // At the refresh boundary publish all colour and coverage stores to
    // write-combined memory before any command list can sample the image.
    #[cfg(target_arch = "x86_64")]
    // SAFETY: SSE2 is baseline on x86-64.
    unsafe {
        std::arch::x86_64::_mm_sfence();
    }
    // SAFETY: the GPU upload resource was just mapped once. No CPU code
    // reads or writes its bytes once the immutable image is published.
    unsafe {
        resource.Unmap(0, None);
    }
}

#[test]
fn native_panel_upload_is_limited_to_masked_expanded_hud_with_room() {
    assert!(eligible(Place::Corner, Surface::Hud(2), true));
    assert!(!eligible(Place::Corner, Surface::Hud(2), false));
    for place in [Place::Middle, Place::Top] {
        assert!(!eligible(place, Surface::Hud(2), true));
    }
    for surface in [
        Surface::Hud(1),
        Surface::Picture(false),
        Surface::Panel,
        Surface::Picture(true),
        Surface::Settings(0, false),
        Surface::Notice,
    ] {
        assert!(!eligible(Place::Corner, surface, true));
    }
    let unit = 65536;
    let memory = Some([5 * unit, unit, 0, 0]);
    assert!(room(unit + 1, memory));
    assert!(room(2 * unit, memory));
    assert!(!room(2 * unit + 1, memory));
    assert!(!room(unit, Some([unit, unit + 1, 0, 0])));
    assert!(!room(u64::MAX, memory));
    assert!(!room(0, memory));
    assert!(!room(unit, None));
}
