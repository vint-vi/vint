//! AMD Anti-Lag 2 through the Radeon driver's own interface: the driver
//! holds the title's update thread at the start of a game tick until the card
//! can take the frame that tick makes.
//!
//! The interface is the driver's own: `amdxc64.dll` exports
//! `AmdExtD3DCreateInterface`, and the IID below gives `IAmdExtAntiLagApi`
//! (AMD's Anti-Lag 2 SDK, `ffx_antilag2_dx12.h`). No DLL is loaded, copied or
//! shipped by EngineHook: on an AMD host the D3D12 driver module is already in
//! the process. Off by default: every call here then returns on one atomic load.
//!
//! The SDK's end-of-frame marker is not sent: it is only needed with frame
//! generation, which EngineHook does not have. So one thread alone calls the
//! driver.

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D12::ID3D12Device;
use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
use windows::core::{GUID, HRESULT, Interface, s};

enginehook_telemetry::counters! {
    // Game ticks where the driver held the update thread, timed.
    pub TICK_DELAYS = "antilag/tick-delays";
    // Driver calls that returned an error.
    pub REFUSED = "antilag/refused";
}

/// No `amdxc64.dll` in the process (not AMD's D3D12 driver).
pub const DRIVER_MISSING: &str = "anti-lag-driver-missing";
/// The driver has no `AmdExtD3DCreateInterface` export.
pub const EXPORT_MISSING: &str = "anti-lag-export-missing";
/// The driver refused the device or has no `IAmdExtAntiLagApi` interface.
pub const INTERFACE_MISSING: &str = "anti-lag-interface-missing";
/// The initial off call (the SDK's initialize) failed.
pub const INIT_REFUSED: &str = "anti-lag-init-refused";
/// The call that turns Anti-Lag 2 on failed.
pub const REFUSED_MODE: &str = "anti-lag-refused";

/// `IAmdExtAntiLagApi`'s IID (AMD's Anti-Lag 2 SDK).
const IID_ANTI_LAG: GUID = GUID::from_u128(0x44085fbe_e839_40c5_bf38_0ebc5ab4d0a6);

/// `APIData_v1`: the mode (1 on, 2 off), an optional control string and a
/// frame rate limit (0 = none).
#[repr(C)]
#[derive(Debug, PartialEq, Eq)]
struct ApiDataV1 {
    size: u32,
    version: u32,
    mode: u32,
    control: *const u8,
    control_len: u32,
    max_fps: u32,
}

const _: () = assert!(std::mem::size_of::<ApiDataV1>() == 32);

/// The interface's vtable: IUnknown's three slots, then `UpdateAntiLagState`.
#[repr(C)]
struct Vtbl {
    query_interface: usize,
    add_ref: usize,
    release: unsafe extern "system" fn(*mut c_void) -> u32,
    update: unsafe extern "system" fn(*mut c_void, *mut c_void) -> HRESULT,
}

/// The driver's interface, kept for the process: the host device is too.
struct Api(*mut c_void);

// SAFETY: a driver COM object. The thread that makes the device calls it before
// the title runs a tick, and from then on only the tick's thread does.
unsafe impl Send for Api {}
unsafe impl Sync for Api {}

impl Api {
    fn update(&self, data: *mut c_void) -> HRESULT {
        // SAFETY: a live interface and a structure of the version it names,
        // or null (the delay).
        unsafe {
            let vtbl = *(self.0 as *const *const Vtbl);
            ((*vtbl).update)(self.0, data)
        }
    }

    fn release(&self) {
        // SAFETY: the reference the driver gave us.
        unsafe {
            let vtbl = *(self.0 as *const *const Vtbl);
            ((*vtbl).release)(self.0);
        }
    }
}

static API: OnceLock<Result<Api, &'static str>> = OnceLock::new();
static ACTIVE: AtomicBool = AtomicBool::new(false);
/// The frame rate limit last given to the driver, 0 for none; [`NO_LIMITS`]
/// once it refused one. Only the tick's thread touches it.
static LIMIT: AtomicU32 = AtomicU32::new(0);
const NO_LIMITS: u32 = u32::MAX;

/// Asks the driver for Anti-Lag 2 on `device`: finds its interface once,
/// gives it the initial off state (the SDK's initialize), then turns it on.
/// Fails with the refusal name when the driver or its interface is missing.
pub fn enable(device: &ID3D12Device) -> Result<(), &'static str> {
    if ACTIVE.load(Ordering::Acquire) {
        return Ok(());
    }
    let api = match API.get_or_init(|| load(device)) {
        Ok(api) => api,
        Err(name) => return Err(name),
    };
    let mut on = v1(true, 0);
    // SAFETY: a live interface and the version-1 structure.
    if api.update(&mut on as *mut ApiDataV1 as *mut c_void).is_err() {
        enginehook_telemetry::count!(REFUSED);
        return Err(REFUSED_MODE);
    }
    ACTIVE.store(true, Ordering::Release);
    tracing::info!("anti-lag: AMD Anti-Lag 2 on for this run");
    Ok(())
}

fn load(device: &ID3D12Device) -> Result<Api, &'static str> {
    // SAFETY: a lookup of a module the D3D12 runtime already loaded; no
    // module is loaded by us.
    let module: HMODULE = unsafe { GetModuleHandleA(s!("amdxc64.dll")) }.map_err(|_| DRIVER_MISSING)?;
    // SAFETY: the address of the driver's documented export.
    let export = unsafe { GetProcAddress(module, s!("AmdExtD3DCreateInterface")) }.ok_or(EXPORT_MISSING)?;
    type Create = unsafe extern "C" fn(*mut c_void, *const GUID, *mut *mut c_void) -> HRESULT;
    // SAFETY: `export` is the driver's `AmdExtD3DCreateInterface`.
    let create: Create = unsafe { std::mem::transmute(export) };
    let mut raw: *mut c_void = std::ptr::null_mut();
    // SAFETY: the live device as the outer object, the interface's IID and a
    // writable out slot.
    let hr = unsafe { create(device.as_raw(), &IID_ANTI_LAG, &mut raw) };
    if hr.is_err() || raw.is_null() {
        return Err(INTERFACE_MISSING);
    }
    let api = Api(raw);
    let mut off = v1(false, 0);
    // SAFETY: the interface just made and the version-1 structure.
    if api.update(&mut off as *mut ApiDataV1 as *mut c_void).is_err() {
        api.release();
        return Err(INIT_REFUSED);
    }
    Ok(api)
}

fn v1(on: bool, max_fps: u32) -> ApiDataV1 {
    ApiDataV1 {
        size: std::mem::size_of::<ApiDataV1>() as u32,
        version: 1,
        mode: if on { 1 } else { 2 },
        control: std::ptr::null(),
        control_len: 0,
        max_fps,
    }
}

/// Gives the driver the frame rate it is to hold (`None`: none), when it is
/// another than before, and answers whether the driver holds one. `false` while
/// Anti-Lag 2 is off, and for good once the driver refused a limit. Called by
/// the thread of [`tick`].
pub fn limit(fps: Option<u32>) -> bool {
    if !ACTIVE.load(Ordering::Acquire) {
        return false;
    }
    let Some(Ok(api)) = API.get() else { return false };
    let (asked, before) = (fps.unwrap_or(0), LIMIT.load(Ordering::Relaxed));
    if before == NO_LIMITS {
        return false;
    }
    if asked != before {
        let mut on = v1(true, asked);
        // SAFETY: a live interface and the version-1 structure.
        if api.update(&mut on as *mut ApiDataV1 as *mut c_void).is_err() {
            enginehook_telemetry::count!(REFUSED);
            tracing::warn!(fps = asked, "anti-lag: the driver refused a frame rate limit; the limiter of EngineHook holds the cap");
            LIMIT.store(NO_LIMITS, Ordering::Relaxed);
            return false;
        }
        LIMIT.store(asked, Ordering::Relaxed);
    }
    asked != 0
}

/// The title's update thread is about to run a game tick (and read the
/// pads): the driver's delay.
pub fn tick() {
    if !ACTIVE.load(Ordering::Acquire) {
        return;
    }
    let Some(Ok(api)) = API.get() else { return };
    enginehook_telemetry::timed!(TICK_DELAYS);
    let since = std::time::Instant::now();
    // SAFETY: a live interface; null asks for the delay (the SDK's Update).
    if api.update(std::ptr::null_mut()).is_err() {
        enginehook_telemetry::count!(REFUSED);
    }
    crate::present::record::held(since.elapsed().as_micros() as u64);
}

#[cfg(test)]
#[path = "antilag_tests.rs"]
mod tests;
