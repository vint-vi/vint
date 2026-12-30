//! Textures that views may read in a second format: what the device asks for
//! them. Their size and alignment are the device's to say with the format list
//! in hand; the answer for the same description alone is another question.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_ALLOCATION_INFO, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DESC1, ID3D12Device, ID3D12Device12,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

/// `desc` in the form the calls with layouts take.
pub(super) fn desc1(desc: &D3D12_RESOURCE_DESC) -> D3D12_RESOURCE_DESC1 {
    D3D12_RESOURCE_DESC1 {
        Dimension: desc.Dimension,
        Alignment: desc.Alignment,
        Width: desc.Width,
        Height: desc.Height,
        DepthOrArraySize: desc.DepthOrArraySize,
        MipLevels: desc.MipLevels,
        Format: desc.Format,
        SampleDesc: desc.SampleDesc,
        Layout: desc.Layout,
        Flags: desc.Flags,
        SamplerFeedbackMipRegion: Default::default(),
    }
}

/// What a texture of `desc` takes when views may also read it as `cast`.
pub(super) fn castable_info(device: &ID3D12Device12, desc: &D3D12_RESOURCE_DESC, cast: &DXGI_FORMAT) -> D3D12_RESOURCE_ALLOCATION_INFO {
    let (count, formats) = (1u32, std::ptr::from_ref(cast));
    // SAFETY: one description with its one list of one format; all outlive
    // the call.
    unsafe { device.GetResourceAllocationInfo3(0, 1, &desc1(desc), Some(&count), Some(&formats), None) }
}

/// What `desc` takes on the device, with its castable format when it has one.
/// A device without the call that takes one gives no size.
pub(super) fn placement_info(
    device: &ID3D12Device,
    device12: Option<&ID3D12Device12>,
    desc: &D3D12_RESOURCE_DESC,
    cast: Option<DXGI_FORMAT>,
) -> D3D12_RESOURCE_ALLOCATION_INFO {
    match (cast, device12) {
        // SAFETY: one initialised desc, read by value.
        (None, _) => unsafe { device.GetResourceAllocationInfo(0, std::slice::from_ref(desc)) },
        (Some(cast), Some(device)) => castable_info(device, desc, &cast),
        (Some(_), None) => D3D12_RESOURCE_ALLOCATION_INFO { SizeInBytes: u64::MAX, Alignment: 0 },
    }
}
