// VINT, 2026-12-30. Copy the scene under each translucent overlay.
//! A reusable buffer per back buffer and layer. Each copy is made just
//! before drawing that layer so overlapping panels retain their contents.
//! A back buffer is not recorded again until its previous list completes.

use super::{Result, Step, hr, refuse, transition};
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

pub(super) struct Scratch {
    buffer: ID3D12Resource,
    bytes: u64,
}

#[derive(Clone, Copy, Default)]
pub(crate) struct View {
    pub address: u64,
    pub pitch: u32,
    pub format: u32,
    pub size: u32,
}

fn region(at: u32, size: u32, extent: (u32, u32)) -> Option<D3D12_BOX> {
    let (left, top) = (at & 65535, at >> 16);
    let right = extent.0.min(left + (size & 65535));
    let bottom = extent.1.min(top + (size >> 16));
    (right > left && bottom > top).then_some(D3D12_BOX {
        left,
        top,
        front: 0,
        right,
        bottom,
        back: 1,
    })
}

impl Scratch {
    fn new(device: &ID3D12Device, bytes: u64) -> Result<Self> {
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: bytes,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let mut out = None;
        // SAFETY: a default-heap buffer of the checked footprint size.
        hr(Step::CommittedResource, unsafe {
            device.CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &mut out,
            )
        })?;
        Ok(Self {
            buffer: out.ok_or_else(|| refuse("overlay-blur-buffer"))?,
            bytes,
        })
    }
}

pub(super) fn capture(
    slot: &mut Option<Scratch>,
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    target: &ID3D12Resource,
    extent: (u32, u32),
    (at, size): (u32, u32),
) -> Result<View> {
    let Some(rect) = region(at, size, extent) else {
        return Ok(View::default());
    };
    let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
    // SAFETY: the live swap chain image for this draw.
    let desc = unsafe { target.GetDesc() };
    let (format, pixel) = match desc.Format {
        DXGI_FORMAT_R8G8B8A8_UNORM => (0, 4),
        DXGI_FORMAT_R10G10B10A2_UNORM => (1, 4),
        DXGI_FORMAT_R16G16B16A16_FLOAT => (2, 8),
        DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8X8_UNORM => (3, 4),
        _ => return Err(refuse("overlay-blur-format")),
    };
    let pitch = (width * pixel).next_multiple_of(D3D12_TEXTURE_DATA_PITCH_ALIGNMENT);
    let bytes = u64::from(pitch) * u64::from(height);
    if bytes > u64::from(u32::MAX) || rect.bottom > desc.Height || u64::from(rect.right) > desc.Width {
        return Err(refuse("overlay-blur-bounds"));
    }
    if slot.as_ref().is_none_or(|s| s.bytes < bytes) {
        *slot = Some(Scratch::new(device, bytes)?);
    }
    let buffer = &slot.as_ref().ok_or_else(|| refuse("overlay-blur-slot"))?.buffer;
    let footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
        Offset: 0,
        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
            Format: desc.Format,
            Width: width,
            Height: height,
            Depth: 1,
            RowPitch: pitch,
        },
    };
    // SAFETY: borrowed copy locations. Both resources are owned through
    // the image fence. This direct list has the target in RENDER_TARGET.
    let address = unsafe {
        let src = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(target),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        let dst = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(buffer),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: footprint,
            },
        };
        list.ResourceBarrier(&[
            transition(target, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_COPY_SOURCE),
            transition(buffer, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST),
        ]);
        list.CopyTextureRegion(&dst, 0, 0, 0, &src, Some(&rect));
        list.ResourceBarrier(&[
            transition(target, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_RENDER_TARGET),
            transition(
                buffer,
                D3D12_RESOURCE_STATE_COPY_DEST,
                D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
            ),
        ]);
        buffer.GetGPUVirtualAddress()
    };
    Ok(View {
        address,
        pitch,
        format,
        size: width | (height << 16),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn background_copy_clips_partial_and_offscreen_panels() {
        let size = 32 | (18 << 16);
        let rect = region(55 | (34 << 16), size, (64, 48)).unwrap();
        assert_eq!((rect.left, rect.top, rect.right, rect.bottom), (55, 34, 64, 48));
        assert!(region(64, size, (64, 48)).is_none());
        assert!(region(48 << 16, size, (64, 48)).is_none());
        assert!(region(0, 0, (64, 48)).is_none());
    }
}
