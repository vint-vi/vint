//! The screen sample: on request only (the stall watchdog asks every few
//! seconds while the boot has no menu yet, and once at a stall; module
//! `enginehook_contract::screen`), the present lane draws the planes it
//! presents into a 64x36 target with its own compose stage (the same scaled
//! draw the back buffer gets, one bilinear tap per sample pixel) and copies it
//! into a 9 KiB readback buffer on the same list. The watchdog thread reads it
//! once the list's fence value completed (`GetCompletedValue`, no wait).
//!
//! Per present without a request: one relaxed load. With one: one tiny draw
//! and one copy. Both objects are the lane's own, created with it, like the
//! chain's images and the compose heaps.

use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use enginehook_contract::picture::Picture;
use enginehook_contract::screen::{BYTES, HEIGHT, WIDTH};
use windows::Win32::Graphics::Direct3D12::{
    ID3D12Device, ID3D12GraphicsCommandList, ID3D12Resource, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES,
    D3D12_HEAP_TYPE_DEFAULT, D3D12_HEAP_TYPE_READBACK, D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RANGE,
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, D3D12_RESOURCE_STATES, D3D12_RESOURCE_STATE_COMMON,
    D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_PRESENT,
    D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0, D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
    D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, D3D12_TEXTURE_LAYOUT_ROW_MAJOR, D3D12_TEXTURE_LAYOUT_UNKNOWN,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_SAMPLE_DESC};

use super::compose::{ComposePlane, Composer};
use super::transition;
use crate::error::{hr, Error, Result, Step};

/// A sample was asked for and not recorded yet.
static REQUESTED: AtomicBool = AtomicBool::new(false);

/// `value` while the sample is recorded but its list not yet submitted.
const RECORDING: u64 = u64::MAX;

/// Asks the next present for a sample (registered with the watchdog).
pub fn request() {
    REQUESTED.store(true, Ordering::Relaxed);
}

/// The finished sample, if its present's list completed (registered with the
/// watchdog; never waits).
pub fn take() -> Option<Box<[u8; BYTES]>> {
    let lane = super::lane::installed()?;
    lane.take_sample()
}

/// The lane's sample target and readback buffer.
pub struct ScreenSample {
    /// Diagnostics build: the readback's range, named for the address report.
    #[cfg(feature = "diagnostics")]
    _named: crate::measure::va_check::NamedRange,
    target: ID3D12Resource,
    readback: ID3D12Resource,
    footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    total: u64,
    /// The target is the HDR10 chain's ten-bit format: [`eight_bits`].
    ten_bit: bool,
    /// 0: free; [`RECORDING`]; else the fence value of the list that copies it.
    value: AtomicU64,
}

// SAFETY: D3D12 resources are free-threaded; the recording side runs under the
// lane's state lock, the reading side only after `value` says the copy is done.
unsafe impl Send for ScreenSample {}
// SAFETY: as above.
unsafe impl Sync for ScreenSample {}

fn committed(device: &ID3D12Device, heap: D3D12_HEAP_PROPERTIES, desc: &D3D12_RESOURCE_DESC, state: D3D12_RESOURCE_STATES) -> Result<ID3D12Resource> {
    let mut out: Option<ID3D12Resource> = None;
    // SAFETY: complete descriptions; the out slot is owned here.
    hr(Step::CommittedResource, unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, desc, state, None, &mut out) })?;
    out.ok_or(Error::Unsupported { step: Step::CommittedResource, shape: "present-sample-resource" })
}

impl ScreenSample {
    /// Creates the 64x36 target (in `COMMON`, the legacy `PRESENT`) and its
    /// readback buffer. The target has the chain's `format`: the composer's
    /// stages draw both.
    pub fn create(device: &ID3D12Device, format: DXGI_FORMAT) -> Result<Self> {
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: WIDTH as u64,
            Height: HEIGHT as u32,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
            ..Default::default()
        };
        let default = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
        let target = committed(device, default, &desc, D3D12_RESOURCE_STATE_COMMON)?;
        let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
        let mut total = 0u64;
        // SAFETY: a complete description and out pointers for one subresource.
        unsafe { device.GetCopyableFootprints(&desc, 0, 1, 0, Some(&mut footprint), None, None, Some(&mut total)) };
        let buffer = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: total,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let read = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
        let readback = committed(device, read, &buffer, D3D12_RESOURCE_STATE_COPY_DEST)?;
        Ok(Self {
            #[cfg(feature = "diagnostics")]
            _named: crate::measure::va_check::named(&readback, "present-sample-readback"),
            target,
            readback,
            footprint,
            total,
            ten_bit: format == DXGI_FORMAT_R10G10B10A2_UNORM,
            value: AtomicU64::new(0),
        })
    }

    /// The target the composer's sample slot renders into.
    pub fn target(&self) -> &ID3D12Resource {
        &self.target
    }

    /// On a present, under the lane's lock: when a sample was asked for and
    /// the previous one was read, records the 64x36 compose of the planes into
    /// composer slot `slot` and its copy into the readback buffer on `list`.
    /// Answers whether it recorded (the caller then reports the list's value
    /// with [`submitted`](Self::submitted)).
    #[inline]
    pub fn record(
        &self,
        list: &ID3D12GraphicsCommandList,
        composer: &Composer,
        slot: u32,
        base: ComposePlane<'_>,
        overlay: Option<ComposePlane<'_>>,
    ) -> Result<bool> {
        if !REQUESTED.load(Ordering::Relaxed) || self.value.load(Ordering::Acquire) != 0 {
            return Ok(false);
        }
        self.record_cold(list, composer, slot, base, overlay)
    }

    #[cold]
    #[inline(never)]
    fn record_cold(
        &self,
        list: &ID3D12GraphicsCommandList,
        composer: &Composer,
        slot: u32,
        base: ComposePlane<'_>,
        overlay: Option<ComposePlane<'_>>,
    ) -> Result<bool> {
        REQUESTED.store(false, Ordering::Relaxed);
        let extent = (WIDTH as u32, HEIGHT as u32);
        composer.record(list, slot, &self.target, extent, Picture::whole(extent), base, overlay)?;
        self.value.store(RECORDING, Ordering::Release);
        let dst = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::ManuallyDrop::new(Some(self.readback.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: self.footprint },
        };
        let src = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::ManuallyDrop::new(Some(self.target.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        let open = [transition(&self.target, D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_COPY_SOURCE)];
        let close = [transition(&self.target, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_PRESENT)];
        // SAFETY: a recording list; both resources are the lane's own and live
        // with it; the barriers borrow without references.
        unsafe {
            list.ResourceBarrier(&open);
            list.CopyTextureRegion(&dst, 0, 0, 0, &src, None);
            list.ResourceBarrier(&close);
        }
        // The two locations' references are released here (the lane keeps
        // both resources alive past the list's completion).
        drop(std::mem::ManuallyDrop::into_inner(dst.pResource));
        drop(std::mem::ManuallyDrop::into_inner(src.pResource));
        Ok(true)
    }

    /// The list that copies the sample was submitted at `value`.
    pub fn submitted(&self, value: u64) {
        self.value.store(value, Ordering::Release);
    }

    /// The sample, when its copy completed by `completed`; frees the slot.
    pub fn take(&self, completed: u64) -> Option<Box<[u8; BYTES]>> {
        let value = self.value.load(Ordering::Acquire);
        if value == 0 || value == RECORDING || completed < value {
            return None;
        }
        let mut data = std::ptr::null_mut();
        let range = D3D12_RANGE { Begin: 0, End: self.total as usize };
        // SAFETY: a readback buffer whose copy completed; read range given.
        let mapped = unsafe { self.readback.Map(0, Some(&range), Some(&mut data)) };
        let out = if mapped.is_ok() && !data.is_null() {
            let mut px = Box::new([0u8; BYTES]);
            let pitch = self.footprint.Footprint.RowPitch as usize;
            let row = WIDTH * 4;
            for y in 0..HEIGHT {
                // SAFETY: the footprint's rows lie inside the mapped buffer.
                let line = unsafe { std::slice::from_raw_parts(data.cast::<u8>().add(self.footprint.Offset as usize + y * pitch), row) };
                px[y * row..(y + 1) * row].copy_from_slice(line);
                if self.ten_bit {
                    eight_bits(&mut px[y * row..(y + 1) * row]);
                }
            }
            // SAFETY: mapped above; nothing written.
            unsafe { self.readback.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 })) };
            Some(px)
        } else {
            None
        };
        self.value.store(0, Ordering::Release);
        out
    }
}

/// A row of `R10G10B10A2` texels as RGBA8, in place: the top eight bits of
/// each colour (the PQ code on an HDR10 chain; the watchdog's classes, black,
/// flat, content, animating, read the same from it) and alpha 255.
fn eight_bits(row: &mut [u8]) {
    for texel in row.chunks_exact_mut(4) {
        let word = u32::from_le_bytes([texel[0], texel[1], texel[2], texel[3]]);
        texel.copy_from_slice(&[(word >> 2) as u8, (word >> 12) as u8, (word >> 22) as u8, 255]);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_ten_bit_row_becomes_its_top_eight_bits() {
        let texel = |r: u32, g: u32, b: u32| (r | g << 10 | b << 20 | 3 << 30).to_le_bytes();
        let mut row = [texel(1023, 0, 512), texel(594, 4, 3)].concat();
        super::eight_bits(&mut row);
        assert_eq!(row, [255, 0, 128, 255, 148, 1, 0, 255]);
    }
}
