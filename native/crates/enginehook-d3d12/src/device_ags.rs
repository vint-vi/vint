//! The hardware device through AMD GPU Services (AGS 6.3.1).
//!
//! The translated stages carry AMD driver-extension intrinsics
//! (`v_min3/med3/max3_f32` as one instruction each). AMD
//! documents the extension as enabled on a device made by
//! `agsDriverExtensionsDX12_CreateDevice`, so every hardware device is made
//! there; the product targets AMD only. Compiled with the feature `amd`
//! (without it: `device_standard.rs`). A host that cannot give that device
//! is a named refusal at [`super::open`] (`ags-*`, `ags-device-not-amd`),
//! never a plain device: there is no other path. The explicit software
//! request (WARP, tests) has no AGS and translates without the intrinsics.
//!
//! The runtime is `amd_ags_x64.dll` beside the binary (from `vendor/`,
//! placed by the app's build script); the crate's tests read the vendored one.

use std::path::PathBuf;

use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL;
use windows::Win32::Graphics::Direct3D12::ID3D12Device;
use windows::Win32::Graphics::Dxgi::IDXGIAdapter1;

use crate::error::{Error, Result, Step};

/// Where the AGS runtime is loaded from: beside the running binary.
#[cfg(not(any(test, feature = "test-vendor-ags")))]
fn library() -> PathBuf {
    let exe = std::env::current_exe().unwrap_or_default();
    exe.with_file_name(crate::ags::LIBRARY)
}

/// The tests' AGS runtime: the vendored one (`build.rs`, `AGS_TEST_DIR`).
#[cfg(any(test, feature = "test-vendor-ags"))]
fn library() -> PathBuf {
    std::path::Path::new(env!("AGS_TEST_DIR")).join(crate::ags::LIBRARY)
}

/// The AGS application name: the game's, with the generation of our pipeline
/// library ([`crate::driver_cache`]); the tests' own name, so that tests do not
/// grow the game's driver shader cache.
///
/// Refuses `pipeline-library-unprepared` when no generation was settled first
/// ([`crate::pipeline::prepare_driver_cache`]): the name would be a guess.
#[cfg(not(any(test, feature = "test-vendor-ags")))]
fn app_name() -> std::result::Result<String, &'static str> {
    let generation = crate::pipeline::driver_cache_generation().ok_or("pipeline-library-unprepared")?;
    Ok(crate::driver_cache::clean_old_generations(generation))
}
#[cfg(any(test, feature = "test-vendor-ags"))]
#[allow(clippy::unnecessary_wraps)] // the product's signature
fn app_name() -> std::result::Result<String, &'static str> {
    Ok(crate::ags::APP_NAME_TESTS.to_owned())
}

/// Creates the device on `adapter` (vendor `vendor`) through AGS at `level`,
/// with the AGS extension bits the driver reported (possibly none: each bit
/// only chooses the translator's intrinsic or plain form).
pub(super) fn create(adapter: &IDXGIAdapter1, vendor: u32, level: D3D_FEATURE_LEVEL) -> Result<(ID3D12Device, u32)> {
    let refuse = |shape: &'static str| Error::Unsupported { step: Step::DeviceCreation, shape };
    if let Some(shape) = crate::gpu_build::refusal(vendor) {
        return Err(refuse(shape));
    }
    let library = library();
    let name = app_name().map_err(refuse)?;
    tracing::info!(app_name = %name, "device open starts: the driver walks its shader cache, this may take seconds");
    let started = std::time::Instant::now();
    let made = crate::ags::create_device(&library, adapter, &name, level);
    let open_ms = started.elapsed().as_millis() as u64;
    match made {
        Ok(made) => {
            let missing = super::AGS_EXTENSIONS & !made.extensions;
            tracing::info!(
                open_ms,
                extensions = format_args!("{:#x}", made.extensions).to_string(),
                missing = format_args!("{missing:#x}").to_string(),
                "device made through AGS 6.3.1"
            );
            Ok((made.device, made.extensions))
        }
        Err(refusal) => {
            tracing::error!(open_ms, ?refusal, library = %library.display(), "AGS gave no device");
            Err(refuse(refusal.name()))
        }
    }
}

#[cfg(test)]
mod tests {
    /// The translator's AGS facts follow the device: a hardware adapter's
    /// device is made through AGS, WARP's never; the intrinsics are used only on
    /// an AMD adapter's AGS device that reported `intrinsics16`. No bit is
    /// required for the device itself.
    #[test]
    fn the_intrinsics_follow_the_ags_device() {
        use crate::ags::bits::INTRINSICS16;
        let adapter = |software: bool, vendor: u32| super::super::AdapterInfo {
            luid: 0,
            name: String::new(),
            dedicated_video_memory: 0,
            software,
            vendor,
        };
        assert!(adapter(false, 0x1002).through_ags());
        assert!(!adapter(true, 0x1414).through_ags());
        let cases = [
            // software, vendor, extensions reported, (AMD, intrinsics)
            (false, 0x1002, 0, (true, false)),
            (false, 0x1002, INTRINSICS16, (true, true)),
            (false, 0x1002, !INTRINSICS16, (true, false)),
            (true, 0x1002, u32::MAX, (true, false)),
            (true, 0x1414, 0, (false, false)),
            (false, 0x10de, u32::MAX, (false, false)),
        ];
        for (software, vendor, extensions, want) in cases {
            let a = adapter(software, vendor);
            let got = crate::pipeline::host_forms(a.vendor, a.through_ags(), extensions);
            assert_eq!(got, want, "software {software}, vendor {vendor:#x}, extensions {extensions:#x}");
        }
    }
}
