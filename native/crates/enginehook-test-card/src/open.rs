//! The device of a test.

use std::ffi::CString;
use std::path::Path;

use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;
use windows::Win32::Graphics::Direct3D12::{
    CLSID_D3D12Debug, CLSID_D3D12SDKConfiguration, D3D12CreateDevice, D3D12GetDebugInterface, D3D12GetInterface,
    ID3D12Debug, ID3D12Debug1, ID3D12Device, ID3D12DeviceFactory, ID3D12InfoQueue, ID3D12SDKConfiguration1,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_CREATE_FACTORY_FLAGS, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
    IDXGIAdapter1, IDXGIFactory6,
};
use windows::core::{Interface, PCSTR};

/// The SDK version of `vendor/agility-sdk` (`apps/enginehook` `AGILITY_SDK`).
const SHIPPED_SDK: u32 = 621;

/// How a test's device is made: on which adapter, runtime and debug layer.
#[derive(Clone, Copy)]
#[must_use]
pub struct Open<'a> {
    on_card: bool,
    shipped: Option<&'a str>,
    debug: bool,
    validation: bool,
}

/// The software adapter: every test that WARP can run.
pub fn warp() -> Open<'static> {
    Open { on_card: false, shipped: None, debug: false, validation: false }
}

/// The card, inside a [`crate::card_test!`] or an example the user allowed;
/// anywhere else it panics, "needs the card".
#[track_caller]
pub fn card() -> Open<'static> {
    crate::before_hardware(&std::panic::Location::caller().to_string());
    Open { on_card: true, ..warp() }
}

impl<'a> Open<'a> {
    /// On the Direct3D runtime the product ships, not Windows' own. `dir` is
    /// `env!("AGILITY_TEST_DIR")` of the calling crate.
    pub fn shipped(self, dir: &str) -> Open<'_> {
        Open { shipped: Some(dir), on_card: self.on_card, debug: self.debug, validation: self.validation }
    }

    /// With the debug layer. Without [`Self::shipped`] the layer is the
    /// process's: run such a test alone.
    pub fn debug_layer(self) -> Self {
        Self { debug: true, ..self }
    }

    /// The debug layer, which also checks what the shaders read and write.
    pub fn gpu_validation(self) -> Self {
        Self { validation: true, ..self.debug_layer() }
    }

    /// The adapter this names.
    pub fn adapter(&self) -> IDXGIAdapter1 {
        // SAFETY: plain DXGI creation and queries on live objects.
        unsafe {
            let dxgi: IDXGIFactory6 = CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("a DXGI factory");
            let adapter: IDXGIAdapter1 = if self.on_card {
                dxgi.EnumAdapterByGpuPreference(0, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE).expect("needs the card: no adapter")
            } else {
                dxgi.EnumWarpAdapter().expect("the WARP adapter")
            };
            let software = adapter.GetDesc1().expect("the adapter's description").Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0;
            assert!(software != self.on_card, "{}", if software { "needs the card: this machine has none" } else { "DXGI gave a card for WARP" });
            adapter
        }
    }

    /// The device; a machine that cannot make it fails the test.
    pub fn device(&self) -> ID3D12Device {
        let adapter = self.adapter();
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: plain COM creation calls with valid out slots.
        unsafe {
            if let Some(dir) = self.shipped {
                let factory = shipped_runtime(dir);
                if self.debug {
                    self.enable(factory.GetConfigurationInterface(&CLSID_D3D12Debug).expect("the shipped debug layer"));
                }
                factory.CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).expect("a test device on the shipped runtime");
            } else {
                if self.debug {
                    let mut debug: Option<ID3D12Debug> = None;
                    D3D12GetDebugInterface(&mut debug).expect("the debug layer");
                    self.enable(debug.expect("the debug layer"));
                }
                D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_12_0, &mut device).expect("a test device");
            }
        }
        device.expect("a test device")
    }

    /// The device and the queue its debug layer reports to.
    pub fn device_and_messages(&self) -> (ID3D12Device, ID3D12InfoQueue) {
        let device = self.device();
        let queue = device.cast().expect("the info queue: is the debug layer on?");
        (device, queue)
    }

    fn enable(&self, debug: ID3D12Debug) {
        // SAFETY: a live debug interface, before the device exists.
        unsafe {
            debug.EnableDebugLayer();
            if self.validation {
                debug.cast::<ID3D12Debug1>().expect("ID3D12Debug1").SetEnableGPUBasedValidation(true);
            }
        }
    }
}

/// A factory of the runtime in `dir`: a test program has no `D3D12SDKVersion`
/// export, so Windows would give it its own.
fn shipped_runtime(dir: &str) -> ID3D12DeviceFactory {
    let dir = Path::new(dir).canonicalize().expect("the shipped Agility SDK runtime is unpacked in vendor/agility-sdk");
    let path = CString::new(format!("{}\\", dir.display().to_string().trim_start_matches(r"\\?\"))).expect("a path");
    crate::barrier::as_the_helper(|| {
        // SAFETY: plain COM creation calls with valid out slots; `path` outlives them.
        unsafe {
            let mut config: Option<ID3D12SDKConfiguration1> = None;
            D3D12GetInterface(&CLSID_D3D12SDKConfiguration, &mut config).expect("D3D12 SDK configuration");
            config
                .expect("D3D12 SDK configuration")
                .CreateDeviceFactory(SHIPPED_SDK, PCSTR(path.as_ptr().cast()))
                .expect("a device factory on the shipped Agility SDK runtime")
        }
    })
}
