//! The AMD GPU Services (AGS 6.3.1, MIT) device creation the driver-extension
//! intrinsics of the translated stages need.
//!
//! The AMD driver turns the intrinsic pattern into the native instruction
//! only on a device made by `agsDriverExtensionsDX12_CreateDevice`. This
//! module loads `amd_ags_x64.dll` from the path its caller names, initialises
//! one AGS context per process (kept for the process's life: the devices it
//! makes hold it) and creates the device on the caller's adapter. It decides
//! nothing: the device seam (`device.rs`) names the refusal.
//!
//! Layouts and values from `ags_lib/inc/amd_ags.h` of AGS_SDK v6.3.1.

use std::ffi::{c_char, c_void};
use std::path::Path;
use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL;
use windows::Win32::Graphics::Direct3D12::ID3D12Device;
use windows::Win32::Graphics::Dxgi::IDXGIAdapter1;
use windows::core::{GUID, HSTRING, Interface, PCSTR};

/// The library's file name.
pub const LIBRARY: &str = "amd_ags_x64.dll";

/// `AGS_MAKE_VERSION(6, 3, 1)`: the header version the layouts below are.
const VERSION: i32 = (6 << 22) | (3 << 12) | 1;

/// `AGSDX12ExtensionsSupported` bits the translator's intrinsics use. None
/// is required: the driver reports what it enables, and a missing bit only
/// selects the translator's plain form.
pub mod bits {
    /// `intrinsics16`: ReadFirstLane, ReadLane, LaneID, Swizzle, Ballot,
    /// MBCount, Min3/Med3/Max3, barycentrics. Optional: without it the
    /// translator keeps the plain min/max/med3 forms.
    pub const INTRINSICS16: u32 = 1 << 0;
}

#[repr(C)]
struct Configuration {
    alloc: *const c_void,
    free: *const c_void,
}

#[repr(C)]
struct GpuInfo {
    driver_version: *const c_char,
    radeon_software_version: *const c_char,
    num_devices: i32,
    devices: *const c_void,
}

#[repr(C)]
struct CreationParams {
    adapter: *mut c_void,
    iid: GUID,
    feature_level: D3D_FEATURE_LEVEL,
}

#[repr(C)]
struct ExtensionParams {
    app_name: *const u16,
    engine_name: *const u16,
    app_version: u32,
    engine_version: u32,
    uav_slot: u32,
}

#[repr(C)]
struct ReturnedParams {
    device: *mut c_void,
    extensions: u32,
}

type Initialize = unsafe extern "C" fn(i32, *const Configuration, *mut *mut c_void, *mut GpuInfo) -> i32;
type CreateDevice =
    unsafe extern "C" fn(*mut c_void, *const CreationParams, *const ExtensionParams, *mut ReturnedParams) -> i32;

/// Why AGS made no device: each a stable name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// `amd_ags_x64.dll` is not at the path given.
    Library,
    /// The library lacks an export of AGS 6.3.1.
    Export,
    /// `agsInitialize` failed (`code`: `AGSReturnCode`; 6 = no AMD driver).
    Initialize(i32),
    /// `agsDriverExtensionsDX12_CreateDevice` failed (`AGSReturnCode`).
    Create(i32),
}

impl Refusal {
    pub const fn name(self) -> &'static str {
        match self {
            Refusal::Library => "ags-library-missing",
            Refusal::Export => "ags-library-export",
            Refusal::Initialize(_) => "ags-initialize-failed",
            Refusal::Create(_) => "ags-device-create-failed",
        }
    }
}

struct Context {
    context: usize,
    create: CreateDevice,
}

static CONTEXT: OnceLock<Result<Context, Refusal>> = OnceLock::new();

fn context(library: &Path) -> Result<&'static Context, Refusal> {
    CONTEXT.get_or_init(|| initialise(library)).as_ref().map_err(|e| *e)
}

fn initialise(library: &Path) -> Result<Context, Refusal> {
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    let path = HSTRING::from(library.as_os_str());
    // SAFETY: a plain library load of the vendored MIT runtime by full path.
    let module = unsafe { LoadLibraryW(&path) }.map_err(|_| Refusal::Library)?;
    // SAFETY: the export names are NUL-terminated literals; the signatures are
    // the header's (`amd_ags.h` 6.3.1, `AMD_AGS_API` = the C convention).
    let (init, create) = unsafe {
        let init = GetProcAddress(module, PCSTR(c"agsInitialize".as_ptr().cast())).ok_or(Refusal::Export)?;
        let create = GetProcAddress(module, PCSTR(c"agsDriverExtensionsDX12_CreateDevice".as_ptr().cast()))
            .ok_or(Refusal::Export)?;
        (std::mem::transmute::<_, Initialize>(init), std::mem::transmute::<_, CreateDevice>(create))
    };
    let config = Configuration { alloc: std::ptr::null(), free: std::ptr::null() };
    let mut context: *mut c_void = std::ptr::null_mut();
    let mut info = GpuInfo {
        driver_version: std::ptr::null(),
        radeon_software_version: std::ptr::null(),
        num_devices: 0,
        devices: std::ptr::null(),
    };
    // SAFETY: live out pointers of the header's layouts.
    let code = unsafe { init(VERSION, &config, &mut context, &mut info) };
    if code != 0 || context.is_null() {
        return Err(Refusal::Initialize(code));
    }
    Ok(Context { context: context as usize, create })
}

/// A device AGS made, and the extension bits the driver reported.
pub struct Device {
    pub device: ID3D12Device,
    pub extensions: u32,
}

/// The AGS application name of the game and the prewarm. The driver keys its
/// on-disk shader cache by it.
pub const APP_NAME_GAME: &str = "EngineHook";
/// The AGS application name of tests, so they do not
/// grow the game's driver shader cache.
#[cfg(any(test, feature = "test-vendor-ags"))]
pub const APP_NAME_TESTS: &str = "EngineHookTests";

/// Creates the D3D12 device on `adapter` at `level` through AGS under the
/// application name `app_name`, loading the library from `library` on the
/// first call. The extension bits the driver reports (possibly none) are
/// returned in [`Device::extensions`]: no bit is required, the translator
/// uses a form only for the bits reported.
pub fn create_device(library: &Path, adapter: &IDXGIAdapter1, app_name: &str, level: D3D_FEATURE_LEVEL) -> Result<Device, Refusal> {
    let ctx = context(library)?;
    let creation = CreationParams { adapter: adapter.as_raw(), iid: ID3D12Device::IID, feature_level: level };
    let name: Vec<u16> = app_name.encode_utf16().chain(std::iter::once(0)).collect();
    let ext = ExtensionParams {
        app_name: name.as_ptr(),
        engine_name: name.as_ptr(),
        app_version: 0,
        engine_version: 0,
        // 0: the reserved UAV is `u0` in space `AMD_EXT_SPACE`.
        uav_slot: 0,
    };
    let mut out = ReturnedParams { device: std::ptr::null_mut(), extensions: 0 };
    // AGS documents no thread safety for device creation: one at a time.
    static CREATE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = CREATE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    // SAFETY: the context is live for the process; the parameters are live
    // locals of the header's layouts.
    let code = unsafe { (ctx.create)(ctx.context as *mut c_void, &creation, &ext, &mut out) };
    if code != 0 || out.device.is_null() {
        return Err(Refusal::Create(code));
    }
    // SAFETY: AGS hands back one owned reference of the `iid` asked for.
    let device = unsafe { ID3D12Device::from_raw(out.device) };
    Ok(Device { device, extensions: out.extensions })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_layouts_match_the_header_on_x64() {
        assert_eq!(std::mem::size_of::<CreationParams>(), 32);
        assert_eq!(std::mem::size_of::<ExtensionParams>(), 32);
        assert_eq!(std::mem::size_of::<ReturnedParams>(), 16);
        assert_eq!(std::mem::size_of::<GpuInfo>(), 32);
        assert_eq!(VERSION, 0x0180_3001);
    }

    #[test]
    fn a_missing_library_is_refused_by_name() {
        assert_eq!(initialise(Path::new("no-such-dir/amd_ags_x64.dll")).err(), Some(Refusal::Library));
    }
}
