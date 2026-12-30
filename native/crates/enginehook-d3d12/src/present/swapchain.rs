// VINT, 2026-12-30. Preserve HDR10 through generation and compose to the active display.
//! The window swap chain `create/device` builds at bring-up: one flip-model
//! chain on the engine's own window, on the one direct queue.
//!
//! The console has no swap chain; the PC port makes it where the device is
//! made. This module is that creation and
//! nothing else. The present lane ([`super::lane::PresentLane`], console queue
//! slot `0x100`) owns it, copies the engine's display target into its images
//! and decides when [`WindowChain::present`] runs.
//!
//! It builds on the existing plan and chain ([`chain_plan`],
//! [`SwapChain`]) so there is one chain type and one description path; this
//! wrapper adds what bring-up owns on top of them:
//!
//! - **Format**: `R8G8B8A8_UNORM`, the display-target format of the default display mode 2. The present is
//!   one `CopyResource` of the display target into the back buffer, which needs the same format group; the
//!   `_SRGB` mode 3 target copies into the same UNORM chain (a flip chain is never sRGB). An HDR10 run
//!   makes the same chain in `R10G10B10A2_UNORM`, the title's display mode 0 under HDR; FP16 targets are
//!   refused by the lane (`present-fp16-unported`).
//! - **Images**: three, `FLIP_DISCARD`, stretch scaling, alpha ignored.
//! - **Tearing**: `DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING` when
//!   `DXGI_FEATURE_PRESENT_ALLOW_TEARING` is supported (recorded in
//!   [`WindowChain::tearing_supported`]); a chain without it never accepts a
//!   tearing present.
//! - **Latency**: `FRAME_LATENCY_WAITABLE_OBJECT` and
//!   `SetMaximumFrameLatency(2)`. [`WindowChain::waitable`] is the handle the
//!   engine's frame wait (console slot `0x280`) becomes; the chain owns it and
//!   closes it on drop.
//! - **Window association**: `MakeWindowAssociation(DXGI_MWA_NO_ALT_ENTER)`.
//!   The window and its message loop are the engine's; DXGI must not install
//!   its own Alt+Enter exclusive-fullscreen toggle on it. Fullscreen is the
//!   engine's borderless window, never exclusive mode.
//! - **Size**: the window's client rectangle, at creation and whenever the
//!   window's `WM_SIZE` reports a new one (the lane resizes through
//!   [`WindowChain::resize`]); `DXGI_SCALING_STRETCH` only covers the frames
//!   between a `WM_SIZE` and the next present. A minimised
//!   window counts with its restored size; any other zero client size is
//!   `present-window-size`.
//!
//! Every failure is a named [`Error`]; there is no fallback chain.

use std::ffi::c_void;

use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, RECT, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_B8G8R8X8_UNORM,
    DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_FORMAT_R8G8B8A8_UNORM,
    DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_FEATURE_PRESENT_ALLOW_TEARING, DXGI_MWA_NO_ALT_ENTER, DXGI_PRESENT,
    DXGI_PRESENT_ALLOW_TEARING, DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING,
    DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT,
    DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGISwapChain2,
};
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    GWL_EXSTYLE, GWL_STYLE, GetClientRect, GetWindowLongPtrW, GetWindowPlacement, IsIconic,
    WINDOW_EX_STYLE, WINDOW_STYLE, WINDOWPLACEMENT,
};
use windows::core::{BOOL, Interface};

use super::compose::{chain_color_space, HostColour};
use super::{PresentCall, PresentMode, PresentPlan, SwapChain};
use crate::device::DeviceOpen;
use crate::error::{Error, Result, Step, hr};
use crate::queue::DirectQueue;

/// The chain's image format (see the module doc).
pub const CHAIN_FORMAT: DXGI_FORMAT = DXGI_FORMAT_R8G8B8A8_UNORM;

/// Images the waitable chain lets the CPU queue ahead of the display.
pub const MAX_FRAME_LATENCY: u32 = 2;

fn refuse(step: Step, shape: &'static str) -> Error {
    Error::Unsupported { step, shape }
}

/// How many images the flip chain rotates: three, the paced flip-model chain
/// the desktop present uses.
pub const CHAIN_IMAGES: u32 = 3;

/// The chain's image format for a decoded plane format.
///
/// The flip model has a fixed family of image formats; a plane in one of them
/// presents in the same format, so the compose's identity draw writes the same
/// pixels it sampled. Every other format is `present-window-format`: the chain
/// cannot be created in it, and a converted chain buffer would be a different
/// present than the plan states. The sRGB twins are not in the family: a flip
/// chain's buffer is never an sRGB format, so an sRGB plane is refused here
/// rather than written through a chain that would relabel it.
pub fn chain_format(format: DXGI_FORMAT) -> Result<DXGI_FORMAT> {
    match format {
        DXGI_FORMAT_B8G8R8A8_UNORM
        | DXGI_FORMAT_B8G8R8X8_UNORM
        | DXGI_FORMAT_R8G8B8A8_UNORM
        | DXGI_FORMAT_R10G10B10A2_UNORM
        | DXGI_FORMAT_R16G16B16A16_FLOAT => Ok(format),
        _ => Err(refuse(Step::Present, "present-window-format")),
    }
}

/// The chain plan for a decoded present: its extent and image format.
///
/// The format is the base plane's own decoded format - the title's fact the
/// compose samples - so an equal-format identity draw needs no conversion. A
/// format outside the flip family is `present-window-format`, never converted
/// behind the plane's back. The title states no chain format of its own: the
/// display record's `+2` byte is the present interval tier (pacing,
/// `SetFrameIntervalX`), not a `DXGI_FORMAT`.
///
/// Every other field is the one flip-model present this product runs: three
/// images, `FLIP_DISCARD`, stretch scaling, alpha ignored, no tearing flag and
/// the FIFO present mode. The colour space is the host's policy for the image
/// format ([`super::compose::host_colour`]), so a format the host does not
/// configure is refused before a chain exists. The present's per-plane colour
/// value is not an input: a plane's colour is a source fact, not the
/// destination's.
pub fn chain_plan(extent: (u32, u32), format: DXGI_FORMAT) -> Result<PresentPlan> {
    if extent.0 == 0 || extent.1 == 0 {
        return Err(refuse(Step::Present, "present-window-size"));
    }
    let format = chain_format(format)?;
    Ok(PresentPlan {
        width: extent.0,
        height: extent.1,
        format,
        buffer_usage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
        sample: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        buffer_count: CHAIN_IMAGES,
        scaling: DXGI_SCALING_STRETCH,
        swap_effect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
        alpha_mode: DXGI_ALPHA_MODE_IGNORE,
        flags: 0,
        present_mode: PresentMode::Fifo,
        color_space: chain_color_space(format)?,
    })
}

/// The window's client size, or the named refusal.
///
/// A minimised window has an empty client area, so its size is the one it has
/// when it is restored ([`restored_extent`]): the game may be started from a
/// "Minimised" shortcut, or be minimised while the device opens. A window the
/// host cannot measure is `swap-chain-window-rect`; any other zero extent is
/// left to the plan, which answers `present-window-size`.
pub fn client_extent(hwnd: HWND) -> Result<(u32, u32)> {
    // SAFETY: a plain query; an invalid window answers false.
    if unsafe { IsIconic(hwnd) }.as_bool() {
        return restored_extent(hwnd);
    }
    let mut rect = RECT::default();
    // SAFETY: `rect` is a live out value; an invalid window makes the call
    // fail, which is the named answer below.
    unsafe { GetClientRect(hwnd, &mut rect) }
        .map_err(|_| refuse(Step::SwapChain, "swap-chain-window-rect"))?;
    let width = u32::try_from(rect.right - rect.left).unwrap_or(0);
    let height = u32::try_from(rect.bottom - rect.top).unwrap_or(0);
    Ok((width, height))
}

/// The client size a minimised window gets back when it is restored: its
/// normal placement without the frame of its own styles. The `WM_SIZE` of the
/// restore resizes the chain if the window comes back at another size.
fn restored_extent(hwnd: HWND) -> Result<(u32, u32)> {
    let failed = |_| refuse(Step::SwapChain, "swap-chain-window-rect");
    let mut placement = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    // SAFETY: a sized, live out value.
    unsafe { GetWindowPlacement(hwnd, &mut placement) }.map_err(failed)?;
    // SAFETY: plain queries on the window.
    let (style, ex_style, dpi) = unsafe {
        (
            WINDOW_STYLE(GetWindowLongPtrW(hwnd, GWL_STYLE) as u32),
            WINDOW_EX_STYLE(GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as u32),
            GetDpiForWindow(hwnd),
        )
    };
    let mut frame = RECT::default();
    // SAFETY: a live in/out value.
    unsafe { AdjustWindowRectExForDpi(&mut frame, style, false, ex_style, dpi) }.map_err(failed)?;
    let normal = placement.rcNormalPosition;
    let inner = |outer: i32, frame: i32| u32::try_from(outer - frame).unwrap_or(0);
    Ok((
        inner(normal.right - normal.left, frame.right - frame.left),
        inner(normal.bottom - normal.top, frame.bottom - frame.top),
    ))
}

/// Whether the factory supports tearing presents.
fn tearing_supported(device: &DeviceOpen) -> Result<bool> {
    let mut allow = BOOL(0);
    // SAFETY: `allow` is a live `BOOL` and the size passed is its size, as the
    // feature's data type requires.
    hr(Step::SwapChain, unsafe {
        device.factory().CheckFeatureSupport(
            DXGI_FEATURE_PRESENT_ALLOW_TEARING,
            (&mut allow as *mut BOOL).cast::<c_void>(),
            std::mem::size_of::<BOOL>() as u32,
        )
    })?;
    Ok(allow.as_bool())
}

/// The plan of the chain this module creates: [`chain_plan`]'s three-image
/// flip chain plus the waitable flag and, when supported, the tearing flag.
pub fn window_plan(extent: (u32, u32), tearing: bool) -> Result<PresentPlan> {
    window_plan_for(extent, tearing, HostColour::Sdr709)
}

/// [`window_plan`] for the run's output colour: the HDR10 chain is the same
/// flip chain in ten bits with the ST 2084 / BT.2020 colour space.
pub fn window_plan_for(extent: (u32, u32), tearing: bool, colour: HostColour) -> Result<PresentPlan> {
    let mut plan = chain_plan(extent, colour.chain_format())?;
    plan.flags = DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 as u32;
    if tearing {
        plan.flags |= DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0 as u32;
        plan.present_mode = PresentMode::Immediate;
    }
    Ok(plan)
}

/// One flip chain on the engine's window with its frame-latency waitable.
pub struct WindowChain {
    chain: SwapChain,
    plan: PresentPlan,
    /// Owned: closed on drop.
    waitable: HANDLE,
    tearing_supported: bool,
}

// SAFETY: the DXGI chain is a free-threaded COM object and the waitable is a
// process-wide kernel handle; the wrapper holds no thread-affine state.
unsafe impl Send for WindowChain {}
// SAFETY: as above; every `&self` method is a thread-safe DXGI or kernel call.
unsafe impl Sync for WindowChain {}

impl WindowChain {
    /// Creates the chain on `hwnd` through the direct `queue`, sized from the
    /// window's client rectangle.
    pub fn create(device: &DeviceOpen, queue: &DirectQueue, hwnd: HWND) -> Result<Self> {
        Self::create_for(device, queue, hwnd, HostColour::Sdr709)
    }

    /// [`WindowChain::create`] in the run's output colour.
    pub fn create_for(device: &DeviceOpen, queue: &DirectQueue, hwnd: HWND, colour: HostColour) -> Result<Self> {
        let extent = client_extent(hwnd)?;
        Self::create_sized_for(device, queue, hwnd, extent, colour)
    }

    /// [`WindowChain::create`] with the extent given.
    pub fn create_sized(
        device: &DeviceOpen,
        queue: &DirectQueue,
        hwnd: HWND,
        extent: (u32, u32),
    ) -> Result<Self> {
        Self::create_sized_for(device, queue, hwnd, extent, HostColour::Sdr709)
    }

    /// [`WindowChain::create_sized`] in the run's output colour.
    pub fn create_sized_for(
        device: &DeviceOpen,
        queue: &DirectQueue,
        hwnd: HWND,
        extent: (u32, u32),
        colour: HostColour,
    ) -> Result<Self> {
        let tearing = tearing_supported(device)?;
        let mut plan = window_plan_for(extent, tearing, colour)?;
        // The title still produces HDR even if the monitor changes
        // between detection and chain creation. Establish a tagged SDR
        // destination first, then request PQ on this same 10-bit chain.
        if colour == HostColour::Hdr10 {
            plan.color_space = HostColour::Sdr709.dxgi();
        }
        let chain = SwapChain::create(device, queue, hwnd, &plan)?;
        // From here the chain exists; a failure below drops it.
        let chain2: IDXGISwapChain2 = chain
            .raw()
            .cast()
            .map_err(|e| Error::Hr { step: Step::SwapChain, code: e.code() })?;
        // SAFETY: a live chain created with the waitable flag.
        hr(Step::SwapChain, unsafe { chain2.SetMaximumFrameLatency(MAX_FRAME_LATENCY) })?;
        // SAFETY: as above; the returned handle is ours to close.
        let waitable = unsafe { chain2.GetFrameLatencyWaitableObject() };
        if waitable.is_invalid() {
            return Err(refuse(Step::SwapChain, "swap-chain-waitable"));
        }
        let mut this = WindowChain { chain, plan, waitable, tearing_supported: tearing };
        if colour == HostColour::Hdr10 {
            this.set_hdr10(true);
        }
        // SAFETY: a live factory and window; no alt-enter toggle on the
        // engine's window (module doc).
        hr(Step::SwapChain, unsafe {
            device.factory().MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER)
        })
        .map_err(|_| refuse(Step::SwapChain, "swap-chain-window-association"))?;
        Ok(this)
    }

    /// The frame-latency waitable object: signalled while the chain has fewer
    /// than [`MAX_FRAME_LATENCY`] frames queued. Owned by the chain; never
    /// close it.
    pub fn waitable(&self) -> HANDLE {
        self.waitable
    }

    /// Waits on the waitable for up to `timeout_ms`. `true` means it was
    /// signalled, `false` that the time ran out. The wait is not alertable:
    /// a queued APC on the calling thread would answer `WAIT_IO_COMPLETION`,
    /// which is neither of the two answers and would read as a failed wait.
    pub fn wait_frame(&self, timeout_ms: u32) -> Result<bool> {
        use enginehook_telemetry::hitch::{On, waiting};
        let _waiting = waiting(On::Display, "present/latency", self.waitable.0 as usize);
        // SAFETY: the waitable is live for the life of `self`.
        let wait = unsafe { WaitForSingleObject(self.waitable, timeout_ms) };
        if wait == WAIT_OBJECT_0 {
            Ok(true)
        } else if wait == WAIT_TIMEOUT {
            Ok(false)
        } else {
            Err(Error::WaitUnsatisfied { step: Step::FenceWait, value: 0 })
        }
    }

    /// Whether the factory reported tearing support at creation (and so
    /// whether the chain was created with `ALLOW_TEARING`).
    pub fn tearing_supported(&self) -> bool {
        self.tearing_supported
    }

    /// Called with exclusive ownership before the first present or at
    /// a settled boundary. Change the shader destination only after
    /// DXGI has accepted that encoding for this chain.
    pub(super) fn set_hdr10(&mut self, requested: bool) {
        use windows::Win32::Graphics::Dxgi::DXGI_SWAP_CHAIN_COLOR_SPACE_SUPPORT_FLAG_PRESENT;
        let chain = self.chain.raw();
        let pq = HostColour::Hdr10.dxgi();
        let sdr = HostColour::Sdr709.dxgi();
        // SAFETY: a live swap chain, used exclusively at a frame boundary.
        let accepted = requested && unsafe {
            chain.CheckColorSpaceSupport(pq).is_ok_and(|flags|
                flags & DXGI_SWAP_CHAIN_COLOR_SPACE_SUPPORT_FLAG_PRESENT.0 as u32 != 0)
                && chain.SetColorSpace1(pq).is_ok()
        };
        if accepted {
            self.plan.color_space = pq;
            return;
        }
        if requested {
            tracing::warn!("HDR10 unavailable on this output, requesting SDR tone mapping");
        }
        // SAFETY: the same live, exclusively held chain. On refusal leave
        // the previous encoding intact, including in the shader.
        if let Err(error) = unsafe { chain.SetColorSpace1(sdr) } {
            tracing::warn!(%error, "DXGI refused changing to SDR, keeping the current encoding. Restart after changing displays");
        } else {
            self.plan.color_space = sdr;
        }
    }

    /// The active plan, including any accepted display encoding change.
    pub fn plan(&self) -> &PresentPlan {
        &self.plan
    }

    /// The underlying chain (its images, `present`, `resize`).
    pub fn chain(&self) -> &SwapChain {
        &self.chain
    }

    /// Gives the images the window's client `extent`, keeping the
    /// format, count and flags. The caller has released every image reference
    /// and proved the GPU finished every list that used one.
    pub fn resize(&mut self, extent: (u32, u32)) -> Result<()> {
        let plan = self.plan;
        self.chain.resize(extent.0, extent.1, &plan)?;
        self.plan = plan.resized(extent.0, extent.1);
        Ok(())
    }

    /// The call that shows the image written since the last present.
    ///
    /// `tearing` asks for `DXGI_PRESENT_ALLOW_TEARING`: it is legal only on a
    /// chain created with the flag (`present-tearing-chain`) and with sync
    /// interval 0 (`present-tearing-sync-interval`).
    pub fn call(&self, sync_interval: u32, tearing: bool) -> Result<PresentCall> {
        if tearing && !self.chain.tearing_allowed() {
            return Err(refuse(Step::Present, "present-tearing-chain"));
        }
        if tearing && sync_interval != 0 {
            return Err(refuse(Step::Present, "present-tearing-sync-interval"));
        }
        let flags = if tearing { DXGI_PRESENT_ALLOW_TEARING } else { DXGI_PRESENT(0) };
        Ok(self.chain.call(sync_interval, flags))
    }
}

impl Drop for WindowChain {
    fn drop(&mut self) {
        // SAFETY: the handle came from `GetFrameLatencyWaitableObject` and is
        // closed exactly once, here.
        let _ = unsafe { CloseHandle(self.waitable) };
    }
}

#[cfg(test)]
mod tests {
    //! `window_plan` is device-free. The chain tests run on the real default
    //! adapter and a hidden `STATIC` window of the test's own.

    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, WS_OVERLAPPEDWINDOW, WINDOW_EX_STYLE,
    };
    use windows::core::w;

    use super::*;
    use crate::device::{AdapterRequest, DeviceRequirements, open};
    use crate::queue::DirectQueue;

    fn shape(error: Error) -> &'static str {
        match error {
            Error::Unsupported { shape, .. } => shape,
            other => panic!("not a named refusal: {other:?}"),
        }
    }

    /// A never-shown top-level window with a 320 x 200 client area.
    struct TestWindow(HWND);

    impl TestWindow {
        fn new() -> Self {
            // SAFETY: the system `STATIC` class needs no window procedure of
            // ours; the window is destroyed by `Drop` on this thread.
            let hwnd = unsafe {
                CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("STATIC"),
                    w!("enginehook test"),
                    WS_OVERLAPPEDWINDOW,
                    0,
                    0,
                    336,
                    239,
                    None,
                    None,
                    None,
                    None,
                )
            }
            .expect("a hidden test window");
            TestWindow(hwnd)
        }
    }

    impl Drop for TestWindow {
        fn drop(&mut self) {
            // SAFETY: the window this value created, destroyed once.
            let _ = unsafe { DestroyWindow(self.0) };
        }
    }

    #[test]
    fn the_plan_is_the_waitable_flip_chain_with_tearing_when_supported() {
        let plain = window_plan((1920, 1080), false).expect("a whole plan");
        assert_eq!(plain.format, CHAIN_FORMAT);
        assert_eq!(plain.buffer_count, 3);
        assert_eq!(
            plain.flags,
            DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0 as u32
        );
        assert_eq!(plain.present_mode, PresentMode::Fifo);
        let tearing = window_plan((1920, 1080), true).expect("a whole plan");
        assert_eq!(
            tearing.flags,
            (DXGI_SWAP_CHAIN_FLAG_FRAME_LATENCY_WAITABLE_OBJECT.0
                | DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0) as u32
        );
        assert_eq!(tearing.present_mode, PresentMode::Immediate);
        tearing.check().expect("a complete plan");
    }

    #[test]
    fn a_zero_extent_is_named() {
        assert_eq!(shape(window_plan((0, 1080), true).unwrap_err()), "present-window-size");
    }

    #[test]
    fn the_extent_is_the_client_rectangle() {
        let window = TestWindow::new();
        let (width, height) = client_extent(window.0).expect("a client rectangle");
        assert!(width > 0 && height > 0);
        assert_eq!(
            shape(client_extent(HWND(std::ptr::null_mut())).unwrap_err()),
            "swap-chain-window-rect"
        );
    }

    #[test]
    fn a_chain_on_the_software_adapter_is_waitable_and_records_tearing() {
        let device = open(AdapterRequest::Software, DeviceRequirements::NATIVE)
            .expect("the software adapter");
        let queue = DirectQueue::create(device.device()).expect("a direct queue");
        let window = TestWindow::new();
        let chain = WindowChain::create(&device, &queue, window.0).expect("a flip chain");
        let (width, height) = client_extent(window.0).unwrap();
        assert_eq!((chain.plan().width, chain.plan().height), (width, height));
        assert_eq!(chain.plan().buffer_count, 3);
        assert_eq!(chain.chain().tearing_allowed(), chain.tearing_supported());
        assert!(!chain.waitable().is_invalid());
        // Nothing is queued yet: the waitable is signalled at once.
        assert!(chain.wait_frame(0).expect("a wait answer"));
        // Three images, each a resource of the chain's size.
        for index in 0..3 {
            let image = chain.chain().back_buffer_at(index).expect("a chain image");
            let desc = unsafe { image.GetDesc() };
            assert_eq!(desc.Width, u64::from(width));
            assert_eq!(desc.Height, height);
            assert_eq!(desc.Format, CHAIN_FORMAT);
        }
    }

    #[test]
    fn a_ten_bit_chain_can_fall_back_to_sdr_without_replacing_its_images() {
        let device = open(AdapterRequest::Software, DeviceRequirements::NATIVE)
            .expect("the software adapter");
        let queue = DirectQueue::create(device.device()).expect("a direct queue");
        let window = TestWindow::new();
        let mut chain = WindowChain::create_for(&device, &queue, window.0, HostColour::Hdr10)
            .expect("a ten-bit flip chain");
        let before = chain.chain().back_buffer_at(0).unwrap();
        chain.set_hdr10(false);
        assert_eq!(chain.plan().color_space, HostColour::Sdr709.dxgi());
        assert_eq!(chain.plan().format, DXGI_FORMAT_R10G10B10A2_UNORM);
        // A PQ request may validly select either encoding on this monitor.
        chain.set_hdr10(true);
        assert!([HostColour::Sdr709.dxgi(), HostColour::Hdr10.dxgi()].contains(&chain.plan().color_space));
        let after = chain.chain().back_buffer_at(0).unwrap();
        assert_eq!(before, after);
    }

    #[test]
    fn tearing_is_refused_with_a_wait_interval_and_on_a_chain_without_the_flag() {
        let device = open(AdapterRequest::Software, DeviceRequirements::NATIVE)
            .expect("the software adapter");
        let queue = DirectQueue::create(device.device()).expect("a direct queue");
        let window = TestWindow::new();
        let chain = WindowChain::create(&device, &queue, window.0).expect("a flip chain");
        let error = chain.call(1, true).err().unwrap();
        if chain.tearing_supported() {
            assert_eq!(shape(error), "present-tearing-sync-interval");
        } else {
            assert_eq!(shape(error), "present-tearing-chain");
        }
        assert_eq!(shape(chain.call(5, false).unwrap().make().unwrap_err()), "present-sync-interval");
    }
}

#[cfg(test)]
mod chain_tests {
    use super::*;
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_FORMAT_B8G8R8A8_UNORM_SRGB, DXGI_FORMAT_R32_FLOAT,
    };

    fn shape(error: Error) -> &'static str {
        match error {
            Error::Unsupported { step, shape } => {
                assert_eq!(step, Step::Present);
                shape
            }
            other => panic!("unexpected {other:?}"),
        }
    }

    #[test]
    fn the_chain_format_is_the_plane_format_or_named() {
        assert_eq!(
            chain_format(DXGI_FORMAT_B8G8R8A8_UNORM).expect("a flip family format"),
            DXGI_FORMAT_B8G8R8A8_UNORM
        );
        assert_eq!(
            chain_format(DXGI_FORMAT_R10G10B10A2_UNORM).expect("ten-bit is a chain format"),
            DXGI_FORMAT_R10G10B10A2_UNORM
        );
        // An sRGB chain buffer is not a flip-model image format: the plane is
        // refused by name rather than written through a relabelling chain.
        assert_eq!(
            shape(chain_format(DXGI_FORMAT_B8G8R8A8_UNORM_SRGB).unwrap_err()),
            "present-window-format"
        );
        assert_eq!(
            shape(chain_format(DXGI_FORMAT_R32_FLOAT).unwrap_err()),
            "present-window-format"
        );
    }

    #[test]
    fn the_chain_plan_is_the_three_image_flip_chain() {
        let plan = chain_plan((1920, 1080), DXGI_FORMAT_B8G8R8A8_UNORM).expect("a whole plan");
        assert_eq!(plan.width, 1920);
        assert_eq!(plan.height, 1080);
        assert_eq!(plan.format, DXGI_FORMAT_B8G8R8A8_UNORM);
        assert_eq!(plan.buffer_count, CHAIN_IMAGES);
        assert_eq!(plan.swap_effect, DXGI_SWAP_EFFECT_FLIP_DISCARD);
        assert_eq!(plan.present_mode, PresentMode::Fifo);
        assert_eq!(plan.flags, 0, "no tearing flag on a FIFO chain");
        assert_eq!(plan.sample.Count, 1);
        plan.check().expect("a complete chain plan");
    }

    #[test]
    fn the_hdr10_plan_is_the_same_chain_in_ten_bits_and_pq() {
        use windows::Win32::Graphics::Dxgi::Common::DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020;
        let sdr = window_plan((2560, 1440), true).expect("a whole plan");
        let hdr = window_plan_for((2560, 1440), true, HostColour::Hdr10).expect("a whole plan");
        assert_eq!(hdr.format, DXGI_FORMAT_R10G10B10A2_UNORM);
        assert_eq!(hdr.color_space, DXGI_COLOR_SPACE_RGB_FULL_G2084_NONE_P2020);
        // Nothing else differs: same images, flip model, flags and tearing.
        assert_eq!(PresentPlan { format: sdr.format, color_space: sdr.color_space, ..hdr }, sdr);
        hdr.check().expect("a complete chain plan");
        assert_eq!(window_plan_for((2560, 1440), true, HostColour::Sdr709).unwrap(), sdr, "SDR is today's plan");
    }

    #[test]
    fn an_incomplete_plan_is_named_before_the_host_is_asked() {
        let plan = chain_plan((1920, 1080), DXGI_FORMAT_B8G8R8A8_UNORM).expect("a whole plan");
        let step_shape = |plan: PresentPlan| match plan.check().unwrap_err() {
            Error::Unsupported { step: Step::SwapChain, shape } => shape,
            other => panic!("unexpected {other:?}"),
        };
        assert_eq!(step_shape(PresentPlan { buffer_count: 0, ..plan }), "present-buffer-count");
        assert_eq!(step_shape(PresentPlan { buffer_count: 1, ..plan }), "present-flip-buffer-count");
        let blit = windows::Win32::Graphics::Dxgi::DXGI_SWAP_EFFECT_DISCARD;
        assert_eq!(step_shape(PresentPlan { swap_effect: blit, ..plan }), "present-swap-effect");
        // A resize moves the size only.
        let resized = plan.resized(1280, 720);
        assert_eq!((resized.width, resized.height), (1280, 720));
        assert_eq!(PresentPlan { width: 1920, height: 1080, ..resized }, plan);
    }

    #[test]
    fn a_zero_extent_or_an_hdr_chain_is_named() {
        assert_eq!(
            shape(chain_plan((0, 1080), DXGI_FORMAT_B8G8R8A8_UNORM).unwrap_err()),
            "present-window-size"
        );
        // Ten-bit images are a chain format, but the host configures no colour
        // space for them: the plan refuses the pair, not the chain.
        assert_eq!(
            shape(chain_plan((1920, 1080), DXGI_FORMAT_R16G16B16A16_FLOAT).unwrap_err()),
            "present-host-colour-unconfigured"
        );
    }

    /// A window minimised before the chain exists is measured at its restored
    /// size: the same answer as before it was minimised.
    #[test]
    fn a_minimised_window_is_measured_at_its_restored_size() {
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE, ShowWindow,
            WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_OVERLAPPEDWINDOW, WS_POPUP,
        };
        use windows::core::w;
        for style in [WS_OVERLAPPEDWINDOW, WS_POPUP] {
            // SAFETY: a plain window of a system class, used on this thread.
            unsafe {
                let ex = WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE;
                let hwnd = CreateWindowExW(ex, w!("Static"), w!(""), style, 10, 10, 640, 360, None, None, None, None)
                    .expect("a window");
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
                let shown = client_extent(hwnd).unwrap();
                let _ = ShowWindow(hwnd, SW_SHOWMINNOACTIVE);
                let iconic = IsIconic(hwnd).as_bool();
                let minimised = client_extent(hwnd).unwrap();
                DestroyWindow(hwnd).unwrap();
                assert!(iconic && shown.0 > 0 && shown.1 > 0, "{shown:?}");
                assert_eq!(minimised, shown, "{style:?}");
            }
        }
    }
}
