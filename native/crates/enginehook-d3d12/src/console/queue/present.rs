// VINT, 2026-12-30. Generate paced FSR 2x pictures on the native direct queue.
//! Queue slot `0x100` `PresentX(planes, plane_array, parameters)`: decode the plane array once into
//! [`PresentPlanes`] and hand it to the process present lane ([`crate::present::lane`]).
//!
//! Plane `i` is a `D3D12XBOX_PRESENT_PLANE_PARAMETERS` at `plane_array + 0x48 * i`: `+0x00` u64 frame token,
//! `+0x08` u32 resource count (1), `+0x10` `ID3D12Resource* const*` (the display texture record's `+0x20`),
//! `+0x18` `D3D12_RECT*` source rectangle `{0, 0, w, h}`, `+0x20` `D3D12XBOX_VIEW_RECT*` destination placement
//! (the constant = `{0, 0, 1, 1}`), `+0x28` u32 colour space, `+0x2C` scale filter, `+0x30` extended-desc count,
//! `+0x38` extended descs, `+0x40` flags (all zeroed by the engine).
//!
//! Plane order (SDR arm): plane 0 is the game's display target, plane 1 the UI plane. The HDR arm swaps them and
//! gives the display target colour `0x0C`: the UI plane (colour 0) first, the display target second. Both arms
//! decode to the same [`PresentPlanes`]: the scene as `base`, the UI plane as `overlay`, and the scene's colour.
//! The parameters block (`r9`) is not read: its only field, `+0x18` "immediate", is a no-op on PC.
//!
//! **Zero planes.** Two more call sites pass `PresentX(0, null, null)`: the display-plane change (run when the
//! UI-plane choice no longer matches the planes that exist) and the device teardown. Both check the HRESULT with
//! an engine function and then release the display targets; neither closes a frame, names a frame token or waits
//! a frame event. The call is the engine telling the display to stop scanning out the planes before it frees them
//! ([`PresentRequest::Release`]). On PC the display never holds a title resource: the swap chain owns its images
//! and the lane's last copy out of a plane is a list on the direct queue's order, which every later
//! `book.release` books behind (`Backend::queue_issued`). So the native equivalent is no `Present` (no stale or
//! blank image is flipped; flip model keeps the last shown frame), no frame boundary and no CPU wait: the slot
//! answers `S_OK`.

use std::ffi::c_void;

use windows::Win32::Graphics::Direct3D12::{ID3D12CommandList, ID3D12Resource};
use windows::core::Interface;

use super::{stop, stop_for, ConsoleQueue};
use crate::error::{Error, Result, Step};
use crate::fence::Submit;
use crate::object::HRESULT;
use crate::present::compose::HostColour;
use crate::present::lane::{self, LanePlane, Presented};

/// Bytes of one `D3D12XBOX_PRESENT_PLANE_PARAMETERS`.
pub const PLANE_STRIDE: usize = 0x48;

/// One decoded plane.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlaneSource {
    /// The display target's native resource (`ID3D12Resource*`).
    pub resource: usize,
    /// The source rectangle's extent.
    pub extent: (u32, u32),
}

/// The planes `PresentX` names, decoded: the scene (`base`) and, on the
/// two-plane path, the UI plane blended over it (`overlay`). The scene is
/// plane 0 of an SDR present and plane 1 of an HDR one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PresentPlanes {
    /// The frame token at `+0x00` (equal on every plane): the generation this
    /// present ends.
    pub token: u64,
    /// The scene's colour, as its plane states it at `+0x28`.
    pub colour: HostColour,
    pub base: PlaneSource,
    pub overlay: Option<PlaneSource>,
}

fn named(shape: &'static str) -> Error {
    Error::Unsupported { step: Step::Present, shape }
}

/// What one `PresentX` asks for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresentRequest {
    /// `PresentX(0, null, _)`: stop showing the planes before the engine
    /// releases them (module doc, "Zero planes").
    Release,
    /// One or two planes to show.
    Show(PresentPlanes),
}

/// Decodes one `PresentX` call: zero planes with a null array is
/// [`PresentRequest::Release`]; zero planes with an array is `present-planes`;
/// otherwise [`decode_planes`].
///
/// # Safety
/// As [`decode_planes`].
pub unsafe fn decode_present(count: u32, planes: *const u8) -> Result<PresentRequest> {
    if count == 0 {
        return if planes.is_null() { Ok(PresentRequest::Release) } else { Err(named("present-planes")) };
    }
    // SAFETY: by this function's contract.
    unsafe { decode_planes(count, planes) }.map(PresentRequest::Show)
}

/// The whole-output placement `{0, 0, 1, 1}`.
const WHOLE: [f32; 4] = [0.0, 0.0, 1.0, 1.0];

/// Decodes the plane array, or refuses by name: a count other than 1 or 2, a
/// resource count other than one, or tokens that differ are
/// `present-planes`; a null resource is `present-plane-unknown`; a colour
/// space other than 0 and `0x0C` is `present-color-space`; an HDR plane that
/// is not the last one (the title puts the UI plane first under HDR), or two
/// HDR planes, is `present-hdr-plane-order`; a source rectangle not at the origin
/// `present-extent-mismatch`; a placement other than the whole output
/// `present-placement-unported`; a scale filter, extended desc or plane flag
/// `present-plane-option-unported`.
///
/// # Safety
/// `planes` is null or points at `count` plane entries whose pointers are
/// null or valid, as the engine builds them.
pub unsafe fn decode_planes(count: u32, planes: *const u8) -> Result<PresentPlanes> {
    if !matches!(count, 1 | 2) || planes.is_null() {
        return Err(named("present-planes"));
    }
    // SAFETY: by this function's contract (`count` entries).
    let (token, first_colour, first) = unsafe { decode_plane(planes) }?;
    if count == 1 {
        return Ok(PresentPlanes { token, colour: first_colour, base: first, overlay: None });
    }
    // SAFETY: as above, the second entry.
    let (second_token, second_colour, second) = unsafe { decode_plane(planes.add(PLANE_STRIDE)) }?;
    if second_token != token {
        return Err(named("present-planes"));
    }
    match (first_colour, second_colour) {
        // SDR arm: the display target, then the UI plane.
        (HostColour::Sdr709, HostColour::Sdr709) => {
            Ok(PresentPlanes { token, colour: HostColour::Sdr709, base: first, overlay: Some(second) })
        }
        // HDR arm: the UI plane, then the display target.
        (HostColour::Sdr709, HostColour::Hdr10) => {
            Ok(PresentPlanes { token, colour: HostColour::Hdr10, base: second, overlay: Some(first) })
        }
        (HostColour::Hdr10, _) => Err(named("present-hdr-plane-order")),
    }
}

/// Decodes one 0x48-byte plane entry.
///
/// # Safety
/// `plane` points at one entry whose pointers are null or valid.
unsafe fn decode_plane(plane: *const u8) -> Result<(u64, HostColour, PlaneSource)> {
    // SAFETY: by this function's contract (one 0x48-byte entry).
    let (token, resources, list, rect, place, color, filter, extended, flags) = unsafe {
        (
            plane.cast::<u64>().read_unaligned(),
            plane.add(0x08).cast::<u32>().read_unaligned(),
            plane.add(0x10).cast::<*const usize>().read_unaligned(),
            plane.add(0x18).cast::<*const i32>().read_unaligned(),
            plane.add(0x20).cast::<*const f32>().read_unaligned(),
            plane.add(0x28).cast::<u32>().read_unaligned(),
            plane.add(0x2C).cast::<u32>().read_unaligned(),
            plane.add(0x30).cast::<u32>().read_unaligned(),
            plane.add(0x40).cast::<u32>().read_unaligned(),
        )
    };
    if resources != 1 {
        return Err(named("present-planes"));
    }
    let Some(colour) = HostColour::of_plane(color) else {
        return Err(named("present-color-space"));
    };
    if filter != 0 || extended != 0 || flags != 0 {
        return Err(named("present-plane-option-unported"));
    }
    if list.is_null() {
        return Err(named("present-plane-unknown"));
    }
    // SAFETY: a non-null resource list of one entry.
    let resource = unsafe { list.read_unaligned() };
    if resource == 0 {
        return Err(named("present-plane-unknown"));
    }
    if rect.is_null() {
        return Err(named("present-extent-mismatch"));
    }
    // SAFETY: a non-null `D3D12_RECT` (four i32).
    let [left, top, right, bottom] = unsafe { rect.cast::<[i32; 4]>().read_unaligned() };
    if left != 0 || top != 0 || right <= 0 || bottom <= 0 {
        return Err(named("present-extent-mismatch"));
    }
    if place.is_null() {
        return Err(named("present-placement-unported"));
    }
    // SAFETY: a non-null `D3D12XBOX_VIEW_RECT` (four f32).
    if unsafe { place.cast::<[f32; 4]>().read_unaligned() } != WHOLE {
        return Err(named("present-placement-unported"));
    }
    Ok((token, colour, PlaneSource { resource, extent: (right as u32, bottom as u32) }))
}

/// The slot body: decode, check the resource is one the book published,
/// present through the lane on this queue's order, record the copy's order
/// value as the present proof of the plane token's generation
/// ([`FrameOrder::presented`](super::FrameOrder::presented); a refusal stops by
/// the frame host's own name), then run the frame boundary once and close the
/// telemetry frame. A device-lost `Present`
/// stops as `device-lost` with the removal report.
pub(super) fn present_x(queue: &ConsoleQueue, count: u32, planes: *const u8) -> HRESULT {
    let Some(order) = queue.order.as_ref() else {
        stop("queue-kind");
    };
    // SAFETY: the engine's plane array (`r8`; null at the zero-plane sites).
    let planes = match unsafe { decode_present(count, planes) } {
        Ok(PresentRequest::Show(planes)) => planes,
        Ok(PresentRequest::Release) => {
            // Nothing to flip and no frame ended (module doc, "Zero
            // planes"): the planes' retirement is the book's.
            tracing::info!("present: zero-plane PresentX (planes released by the engine next)");
            return crate::object::S_OK;
        }
        Err(error) => stop_for(error),
    };
    let Some(lane) = lane::installed() else {
        stop("present-lane-missing");
    };
    let base_raw = planes.base.resource as *mut c_void;
    let overlay_raw = planes.overlay.map_or(std::ptr::null_mut(), |plane| plane.resource as *mut c_void);
    if !lane.booked(planes.base.resource) || planes.overlay.is_some_and(|plane| !lane.booked(plane.resource)) {
        stop("present-plane-unknown");
    }
    // SAFETY: resources the book published, alive while the engine presents
    // them; borrowed without a reference.
    let Some(base) = (unsafe { ID3D12Resource::from_raw_borrowed(&base_raw) }) else {
        stop("present-plane-unknown");
    };
    // SAFETY: as above (null on the one-plane path).
    let overlay = unsafe { ID3D12Resource::from_raw_borrowed(&overlay_raw) };
    let base = LanePlane { resource: base, extent: planes.base.extent };
    let overlay = match (planes.overlay, overlay) {
        (Some(plane), Some(resource)) => Some(LanePlane { resource, extent: plane.extent }),
        (None, _) => None,
        (Some(_), None) => stop("present-plane-unknown"),
    };
    // Only the last list closes a title frame. A preceding generated
    // picture shares this direct order and is covered by the same proof.
    let mut copied = 0;
    let mut submit = |list: &ID3D12CommandList| {
        let value = order.submit(&Submit::Lists(&[Some(list.clone())]), &mut |_| {})?;
        copied = value;
        Ok(value)
    };
    // The measuring build's present-call time (`frame-times.tsv`).
    enginehook_telemetry::present_begin();
    let answer = lane.present_frame(planes.token, planes.colour, base, overlay, &mut submit);
    if copied != 0 {
        // The copy is in the queue whatever the chain answered: its value
        // ends the generation, so the per-slot history retires.
        if let Err(error) = order.presented(planes.token, copied) {
            stop_for(error);
        }
    }
    match answer {
        Ok(Presented::Shown) => {
            crate::console::device::frame_presented();
            enginehook_telemetry::frame_end();
            #[cfg(feature = "telemetry")]
            crate::measure::sync_trace::frame_presented();
            crate::descriptor::arena_census::frame_end();
            crate::measure::gpu_time::frame_presented();
            // The frame cap outside the game, whose frames it holds at their
            // start (`frame/start`).
            if let Err(name) = crate::present::pacer::pace() {
                stop(name);
            }
            enginehook_telemetry::paced();
            crate::object::S_OK
        }
        Ok(Presented::DeviceLost(code)) => crate::removal::stop_present_lost(queue.queue.raw(), code),
        Err(error) => stop_for(error),
    }
}

#[cfg(test)]
mod tests;
