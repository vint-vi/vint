//! The hardware device of the flavours without `amd` (standard, NVIDIA, Intel):
//! made by `D3D12CreateDevice`, with no vendor library loaded. The translator
//! emits no driver-extension intrinsic for it.

use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL;
use windows::Win32::Graphics::Direct3D12::ID3D12Device;
use windows::Win32::Graphics::Dxgi::IDXGIAdapter1;

use crate::error::{Error, Result, Step};

/// Creates the device on `adapter` (vendor `vendor`) at `level`; the
/// extension bits are none. An adapter this build is not for, a device with
/// other lane counts than the build's, and in the Intel flavour a card
/// without the atomics the title's programs use, are refused by name
/// ([`crate::gpu_build`]).
pub(super) fn create(adapter: &IDXGIAdapter1, vendor: u32, level: D3D_FEATURE_LEVEL) -> Result<(ID3D12Device, u32)> {
    if let Some(shape) = crate::gpu_build::refusal(vendor) {
        return Err(Error::Unsupported { step: Step::DeviceCreation, shape });
    }
    tracing::info!("device open starts: the driver walks its shader cache, this may take seconds");
    let started = std::time::Instant::now();
    let device = super::plain_device(adapter, level)?;
    tracing::info!(open_ms = started.elapsed().as_millis() as u64, "device made without AGS ({} flavour)", crate::gpu_build::FLAVOUR);
    if crate::gpu_build::LANES != 0 {
        // An unanswered query is no 32 lanes either: the same stop.
        let (least, most) = super::start::lanes(&device).unwrap_or((0, 0));
        if let Some(shape) = crate::gpu_build::lane_refusal(least, most) {
            return Err(Error::Unsupported { step: Step::DeviceCreation, shape });
        }
    }
    #[cfg(feature = "intel")]
    {
        if let Some(shape) = crate::gpu_build::intel_refusal(super::start::long_atomics(&device)) {
            // The stop report of a refused card says what the card is.
            super::start::device(&device);
            return Err(Error::Unsupported { step: Step::DeviceCreation, shape });
        }
    }
    Ok((device, 0))
}
