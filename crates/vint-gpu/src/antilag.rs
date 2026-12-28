//! AMD Radeon Anti-Lag 2 (`VINT_ANTILAG2=1`): the driver holds the game's frame start back so that input is read
//! as late as the card allows, which shortens the time from a key to the frame showing it. Through the driver's
//! own extension (`amdxc64.dll`, `AmdExtD3DCreateInterface`), as AMD's Anti-Lag 2 SDK does it
//! (`ffx_antilag2_dx12.h`, MIT): created on the host device, then one update a frame, at the title's frame start
//! (right before it reads its input). Nothing happens on a card or driver without it (said once in the log).
//! The FSR swap chain can send frame-type signals directly from its presenter.

use std::ffi::c_void;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering::Relaxed};

use windows::core::{GUID, HRESULT, Interface};

use crate::dlssfg::telemetry::{self, Event};

/// `IAmdExtAntiLagApi` (`44085fbe-e839-40c5-bf38-0ebc5ab4d0a6`).
const IID_ANTI_LAG: GUID = GUID::from_u128(0x44085fbe_e839_40c5_bf38_0ebc5ab4d0a6);

/// The SDK's `APIData_v1`: 32 bytes.
#[repr(C)]
struct ApiDataV1 {
    size: u32,
    version: u32,
    /// 1: on, 2: off.
    mode: u32,
    control: *const u8,
    control_len: u32,
    max_fps: u32,
}
const _: () = assert!(size_of::<ApiDataV1>() == 32);

impl ApiDataV1 {
    fn mode(enabled: bool) -> Self {
        Self {
            size: 32,
            version: 1,
            mode: if enabled { 1 } else { 2 },
            control: std::ptr::null(),
            control_len: 0,
            max_fps: 0,
        }
    }
}

/// The input thread changes the mode. Presentation reads only the last
/// mode the driver accepted, independently of the next settings request.
#[derive(Default)]
struct Mode {
    // Zero means disabled, one means unlimited, n + 1 means n FPS.
    requested: AtomicU32,
    accepted: AtomicU32,
}

impl Mode {
    fn initialize(send: impl FnOnce(ApiDataV1) -> HRESULT) -> Result<Self, HRESULT> {
        // SDK Initialize requires S_OK with Anti-Lag disabled. A menu or
        // OSD query may get here before the first simulation tick.
        let hr = send(ApiDataV1::mode(false));
        (hr.0 == 0).then(Self::default).ok_or(hr)
    }

    fn active(&self) -> bool {
        self.accepted.load(std::sync::atomic::Ordering::Acquire) != 0
    }

    fn enable_refused(&self) -> bool {
        self.requested.load(Relaxed) != 0 && !self.active()
    }

    /// Only the simulation thread writes these flags. Retry a refused
    /// transition only after the user's request or XeSS state changes.
    #[cfg(test)]
    fn set(&self, on: bool, send: impl FnOnce(ApiDataV1) -> HRESULT) -> Result<bool, HRESULT> {
        self.configure(on, 0, send)
    }

    fn configure(
        &self,
        on: bool,
        fps: u32,
        send: impl FnOnce(ApiDataV1) -> HRESULT,
    ) -> Result<bool, HRESULT> {
        let target = if on { fps + 1 } else { 0 };
        if self.requested.load(Relaxed) == target {
            return Ok(false);
        }
        self.requested.store(target, Relaxed);
        if self.accepted.load(Relaxed) == target {
            return Ok(false);
        }
        let mut data = ApiDataV1::mode(on);
        data.max_fps = if on { fps } else { 0 };
        let hr = send(data);
        if hr.is_err() {
            return Err(hr);
        }
        self.accepted
            .store(target, std::sync::atomic::Ordering::Release);
        Ok(true)
    }
}

/// `IUnknown` and its one method.
#[repr(C)]
struct Vtbl {
    _query: usize,
    _add_ref: usize,
    _release: usize,
    update: unsafe extern "system" fn(this: *mut c_void, data: *mut c_void) -> HRESULT,
}

/// SDK layout for AMD::AntiLag2DX12::Context. A proxy gets a permanent
/// view of the enabled, unlimited context. Its frame-type function only
/// reads the interface pointer. The per-frame flag below controls use.
#[repr(C)]
struct Api {
    interface: *mut c_void,
    enabled: bool,
    max_fps: u32,
}
const _: () = assert!(size_of::<Api>() == 16);

/// IID_IFfxAntiLag2Data, from AMD's Anti-Lag 2 DX12 integration guide.
const IID_PROXY_DATA: GUID = GUID::from_u128(0x5083ae5b_8070_4fca_8ee5_3582dd367d13);

#[repr(C)]
struct ProxyData {
    context: *const Api,
    enabled: bool,
    padding: [u8; 7],
}
const _: () = assert!(size_of::<ProxyData>() == 16);

fn proxy_data(api: Option<&'static Api>, generating: bool, enabled: bool) -> Option<ProxyData> {
    Some(ProxyData {
        context: api?,
        enabled: generating && enabled,
        padding: [0; 7],
    })
}

/// The FSR swap chain signals each picture from its presentation thread.
/// Register on every generated pair and clear the flag on pause.
pub(crate) fn proxy_frame(
    chain: &windows::Win32::Graphics::Dxgi::IDXGISwapChain3,
    generating: bool,
) {
    let Some(data) = proxy_data(
        API.get()
            .and_then(Option::as_ref)
            .map(|driver| &driver.context),
        generating,
        signals_enabled() && signals(true) & FG_FRAME_TYPE != 0,
    ) else {
        return;
    };
    let noted = telemetry::watching(crate::stall::Doing::AntiLagSignal);
    // SAFETY: DXGI copies the descriptor. Only its context pointer is
    // retained, backed by the process-lifetime immutable API in OnceLock.
    let result = unsafe {
        chain.SetPrivateData(
            &IID_PROXY_DATA,
            size_of::<ProxyData>() as u32,
            (&raw const data).cast(),
        )
    };
    drop(noted);
    static REPORTED: AtomicBool = AtomicBool::new(false);
    static FAILED: AtomicBool = AtomicBool::new(false);
    match result {
        Ok(()) if data.enabled => {
            telemetry::record(Event::Registered);
            if !REPORTED.swap(true, Relaxed) {
                tracing::info!("Anti-Lag 2: registered frame types with the FSR swap chain");
            }
        }
        Err(error) => {
            telemetry::record(Event::Error);
            if !FAILED.swap(true, Relaxed) {
                tracing::warn!(%error, "Anti-Lag 2: FSR swap chain refused frame types");
            }
        }
        _ => {}
    }
}

// SAFETY: the context and its driver interface live until process exit.
// The SDK supports frame-start and proxy frame-type calls on separate
// threads. Both read the same immutable context.
unsafe impl Send for Api {}
// SAFETY: as above.
unsafe impl Sync for Api {}

impl Api {
    const fn new(interface: *mut c_void) -> Self {
        Self {
            interface,
            enabled: true,
            max_fps: 0,
        }
    }

    fn update(&self, data: *mut c_void) -> HRESULT {
        let _noted = telemetry::watching(if data.is_null() {
            crate::stall::Doing::AntiLagInput
        } else {
            crate::stall::Doing::AntiLagSignal
        });
        // SAFETY: a live interface from the driver; its first word is its method table.
        unsafe {
            let vtbl = *(self.interface as *const *const Vtbl);
            ((*vtbl).update)(self.interface, data)
        }
    }
}

/// The settings' Anti-Lag 2 line (the F10 menu, or the launcher through the settings file): 0 as `VINT_ANTILAG2`
/// says, 1 off, 2 on. Taken at the next frame start.
static ASKED: AtomicU8 = AtomicU8::new(0);

/// Asks for Anti-Lag 2 on or off (`None`: as `VINT_ANTILAG2` says), from any thread.
pub fn ask(on: Option<bool>) {
    ASKED.store(
        match on {
            None => 0,
            Some(false) => 1,
            Some(true) => 2,
        },
        Relaxed,
    );
}

/// Whether Anti-Lag 2 is asked for.
fn wanted() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    match ASKED.load(Relaxed) {
        1 => false,
        2 => true,
        _ => *ON.get_or_init(|| std::env::var_os("VINT_ANTILAG2").is_some_and(|v| v == "1")),
    }
}

struct Driver {
    context: Api,
    mode: Mode,
}

impl Api {
    fn configure(&self, mut data: ApiDataV1) -> HRESULT {
        self.update((&raw mut data).cast())
    }
}

/// The interface, made once on the host device.
static API: OnceLock<Option<Driver>> = OnceLock::new();

fn api() -> Option<&'static Driver> {
    if let Some(driver) = API.get() {
        return driver.as_ref();
    }
    let device = &crate::host::host()?.device;
    API.get_or_init(|| {
        let made = create(device);
        if let Err(why) = &made {
            tracing::warn!("Anti-Lag 2 asked for, but not there: {why}");
        }
        made.ok()
    })
    .as_ref()
}

fn signals_enabled() -> bool {
    wanted()
        && !fg_active()
        && API
            .get()
            .and_then(Option::as_ref)
            .is_some_and(|d| d.mode.active())
}

fn create(device: &windows::Win32::Graphics::Direct3D12::ID3D12Device) -> Result<Driver, String> {
    use windows::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    use windows::core::s;
    type Create = unsafe extern "system" fn(
        outer: *mut c_void,
        riid: *const GUID,
        out: *mut *mut c_void,
    ) -> HRESULT;
    // SAFETY: plain lookups of a module the AMD driver loads with the device.
    let module = unsafe { GetModuleHandleA(s!("amdxc64.dll")) }
        .map_err(|_| "no amdxc64.dll (not an AMD driver)".to_owned())?;
    // SAFETY: as above.
    let proc = unsafe { GetProcAddress(module, s!("AmdExtD3DCreateInterface")) }
        .ok_or("the driver has no AmdExtD3DCreateInterface")?;
    // SAFETY: the driver's export, with the signature AMD's SDK gives it.
    let create: Create = unsafe { std::mem::transmute(proc) };
    let mut out = std::ptr::null_mut();
    // SAFETY: the host device as the outer object, as the SDK passes it; out is local.
    let hr = unsafe { create(device.as_raw(), &IID_ANTI_LAG, &mut out) };
    if out.is_null() || hr.is_err() {
        return Err(format!("the driver gave no Anti-Lag 2 interface ({hr:?})"));
    }
    let context = Api::new(out);
    let initialized = if hr.0 == 0 {
        Mode::initialize(|data| context.configure(data))
    } else {
        Err(hr)
    };
    match initialized {
        Ok(mode) => Ok(Driver { context, mode }),
        Err(hr) => {
            // SAFETY: creation returned an owned interface. The failed
            // initialization never published its address to the swap chain.
            drop(unsafe { windows::core::IUnknown::from_raw(out) });
            Err(format!("the driver refused Anti-Lag 2 ({hr:?})"))
        }
    }
}

/// XeSS pacing supplies no frame-type signals for Anti-Lag 2.
/// Our FSR and DLSS paths mark the end of rendering. On AMD's
/// swap chain the SDK also reports which picture is generated.
fn fg_active() -> bool {
    crate::xefg::on()
}

/// The SDK's `APIData_v2`: 176 bytes, the frame generation signals.
#[repr(C)]
struct ApiDataV2 {
    size: u32,
    version: u32,
    flags: u32,
    frame_index: u64,
    reserved: [u64; 19],
}
const _: () = assert!(size_of::<ApiDataV2>() == 176);

/// `APIData_v2::Flags` bits: signalFgFrameType, isInterpolatedFrame, signalEndOfFrameIdx.
const FG_FRAME_TYPE: u32 = 1 << 2;
const INTERPOLATED: u32 = 1 << 3;
const END_OF_FRAME: u32 = 1 << 5;

/// Signal masks for [manual, FSR proxy]. Sending types from the manual
/// pacer stalled each present for 100â€“200 ms on an RX 9070 XT (26.11).
/// The proxy can signal both types on its own presentation thread.
fn signal_masks(which: &str) -> [u32; 2] {
    let types = FG_FRAME_TYPE | INTERPOLATED;
    let both = types | END_OF_FRAME;
    match which.trim() {
        "end" => [END_OF_FRAME; 2],
        "type" => [types; 2],
        "both" => [both; 2],
        "none" => [0; 2],
        _ => [END_OF_FRAME, both],
    }
}

fn signals(proxy: bool) -> u32 {
    static MASKS: OnceLock<[u32; 2]> = OnceLock::new();
    let masks =
        MASKS.get_or_init(|| signal_masks(&std::env::var("VINT_AL2_FG").unwrap_or_default()));
    masks[usize::from(proxy)]
}

fn signal(flags: u32) {
    if flags & signals(false) == 0 || !signals_enabled() {
        return;
    }
    if let Some(driver) = API.get().and_then(Option::as_ref) {
        let mut data = ApiDataV2 {
            size: 176,
            version: 2,
            flags,
            frame_index: 0,
            reserved: [0; 19],
        };
        let hr = driver.context.update((&raw mut data).cast());
        if hr.is_err() {
            telemetry::record(Event::Error);
            static WARNED: AtomicBool = AtomicBool::new(false);
            if !WARNED.swap(true, Relaxed) {
                tracing::warn!(?hr, flags, "Anti-Lag 2: frame marker refused");
            }
        } else if flags == END_OF_FRAME {
            telemetry::record(Event::End);
        }
    }
}

/// Frame generation of ours: the title's frame has been rendered (the SDK's `MarkEndOfFrameRendering`).
pub(crate) fn end_of_rendering() {
    signal(END_OF_FRAME);
}

/// Frame generation of ours: the picture presented next is a generated one or the title's own (the SDK's
/// `SetFrameGenFrameType`), before its present.
pub(crate) fn frame_type(interpolated: bool) {
    signal(FG_FRAME_TYPE | if interpolated { INTERPOLATED } else { 0 });
}

/// For the settings menu: `status`.
pub fn state() -> (bool, bool, u64) {
    status()
}

/// For the overlay: asked for, and whether the driver took it.
pub(crate) fn status() -> (bool, bool, u64) {
    let want = wanted() && !fg_active();
    (
        want,
        want && api().is_some_and(|d| !d.mode.enable_refused()),
        UPDATES.load(std::sync::atomic::Ordering::Relaxed),
    )
}

/// The driver's per-frame updates so far (the overlay shows them growing while Anti-Lag 2 works).
static UPDATES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

// Let the driver own the last part of the tick only after an accepted
// configuration AND a successful per-frame update. Never round odd caps.
static LIMIT: AtomicU32 = AtomicU32::new(0);

fn pair_rate(step: std::time::Duration) -> u32 {
    let output = (1.0 / step.as_secs_f64()).round() as u32;
    if output.is_multiple_of(2) {
        output / 2
    } else {
        0
    }
}

fn requested_limit() -> u32 {
    static TRIAL: OnceLock<bool> = OnceLock::new();
    if *TRIAL.get_or_init(|| std::env::var_os("VINT_AL2_LIMIT").is_some_and(|s| s == "1"))
        && crate::dlssfg::PROXY_GENERATED.load(Relaxed)
        && crate::pacing::requested()
    {
        return crate::frame::output_interval().map_or(0, pair_rate);
    }
    0
}

pub(crate) fn limiting(step: std::time::Duration) -> bool {
    let fps = LIMIT.load(Relaxed);
    fps != 0 && crate::dlssfg::PROXY_GENERATED.load(Relaxed) && fps == pair_rate(step)
}

/// At the title's frame start, before reading input. The driver may wait here.
pub fn frame_start() {
    let enable = wanted() && !fg_active();
    let Some(driver) = (if enable {
        api()
    } else {
        API.get().and_then(Option::as_ref)
    }) else {
        return;
    };
    let fps = if enable { requested_limit() } else { 0 };
    match driver
        .mode
        .configure(enable, fps, |data| driver.context.configure(data))
    {
        Ok(true) if enable => tracing::info!(fps, "Anti-Lag 2 on (settings or VINT_ANTILAG2=1)"),
        Ok(true) => tracing::info!("Anti-Lag 2 off (settings or XeSS)"),
        Ok(false) => {}
        Err(hr) => {
            telemetry::record(Event::Error);
            LIMIT.store(0, Relaxed);
            tracing::warn!(?hr, enable, fps, "Anti-Lag 2: mode change refused");
            return;
        }
    }
    if !enable || !driver.mode.active() {
        LIMIT.store(0, Relaxed);
        return;
    }
    let before = telemetry::start();
    let hr = driver.context.update(std::ptr::null_mut());
    if hr.is_ok() {
        LIMIT.store(
            if driver.mode.accepted.load(Relaxed) == fps + 1 {
                fps
            } else {
                0
            },
            Relaxed,
        );
        UPDATES.fetch_add(1, Relaxed);
        if let Some(start) = before {
            telemetry::record(Event::Input(start.elapsed()));
        }
    } else {
        LIMIT.store(0, Relaxed);
        telemetry::record(Event::Error);
        static WARNED: AtomicBool = AtomicBool::new(false);
        if !WARNED.swap(true, Relaxed) {
            tracing::warn!(?hr, "Anti-Lag 2: frame-start update failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rate_changes_and_refusal_preserve_the_accepted_mode() {
        for (rate, expected) in [(60, 30), (80, 40), (75, 0)] {
            assert_eq!(
                pair_rate(std::time::Duration::from_secs_f64(1.0 / rate as f64)),
                expected
            );
        }
        let mode = Mode::initialize(|_| HRESULT(0)).unwrap();
        mode.configure(true, 40, |d| {
            assert_eq!(d.max_fps, 40);
            HRESULT(0)
        })
        .unwrap();
        mode.configure(true, 40, |_| panic!()).unwrap();
        assert!(mode.configure(true, 30, |_| HRESULT(-1)).is_err());
        assert_eq!(mode.accepted.load(Relaxed), 41);
        mode.configure(true, 0, |d| {
            assert_eq!(d.max_fps, 0);
            HRESULT(0)
        })
        .unwrap();
        assert!(mode.active());
    }

    #[test]
    fn initialize_disabled_then_change_once_per_input_mode_transition() {
        let mut modes = Vec::new();
        let mut send = |data: ApiDataV1| {
            modes.push((data.mode, data.max_fps));
            HRESULT(0)
        };
        let mode = Mode::initialize(&mut send).unwrap();
        assert!(!mode.active());
        for on in [false, true, true, false, false, true] {
            mode.set(on, &mut send).unwrap();
            assert_eq!(mode.active(), on);
        }
        assert_eq!(modes, [(2, 0), (1, 0), (2, 0), (1, 0)]);
    }

    #[test]
    fn frame_markers_require_an_acknowledged_enable() {
        assert!(Mode::initialize(|_| HRESULT(1)).is_err());
        let mode = Mode::initialize(|_| HRESULT(0)).unwrap();
        let rejected = HRESULT(0x80004005u32 as i32);
        assert_eq!(mode.set(true, |_| rejected), Err(rejected));
        assert!(mode.enable_refused());
        assert!(!mode.active());
        mode.set(true, |_| panic!("must not flood a rejecting driver"))
            .unwrap();
        assert!(!mode.active());
        mode.set(false, |_| panic!("already off")).unwrap();
        assert!(!mode.enable_refused());
        mode.set(true, |_| HRESULT(0)).unwrap();
        assert_eq!(mode.set(false, |_| rejected), Err(rejected));
        assert!(mode.active());
        mode.set(false, |_| panic!("must wait for a mode change"))
            .unwrap();
        mode.set(true, |_| panic!("already on")).unwrap();
        mode.set(false, |_| HRESULT(0)).unwrap();
        assert!(!mode.active());
    }

    #[test]
    fn only_the_proxy_sends_frame_types_by_default() {
        let types = FG_FRAME_TYPE | INTERPOLATED;
        let both = types | END_OF_FRAME;
        assert_eq!(signal_masks(""), [END_OF_FRAME, both]);
        assert_eq!(signal_masks("end"), [END_OF_FRAME; 2]);
        assert_eq!(signal_masks("type"), [types; 2]);
        assert_eq!(signal_masks("both"), [both; 2]);
        assert_eq!(signal_masks("none"), [0; 2]);
    }

    #[test]
    fn proxy_signals_follow_generation_and_driver_state() {
        // The SDK receives a pointer to its persistent context, never
        // a temporary or the vtable pointer itself.
        static API: Api = Api::new(std::ptr::null_mut());
        let context = Some(&API);
        assert!(proxy_data(None, true, true).is_none());
        for (generating, enabled) in [(true, true), (true, false), (false, true), (false, false)] {
            let data = proxy_data(context, generating, enabled).unwrap();
            assert_eq!(data.context, &raw const API);
            assert_eq!(data.enabled, generating && enabled);
            assert_eq!(data.padding, [0; 7]);
        }
        assert_eq!(std::mem::offset_of!(Api, enabled), 8);
        assert_eq!(std::mem::offset_of!(Api, max_fps), 12);
        assert_eq!(std::mem::offset_of!(ProxyData, enabled), 8);
    }
}
