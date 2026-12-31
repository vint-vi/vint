// VINT, 2026-12-30. Preserve HDR10 through generation and compose to the active display.
// VINT, 2026-12-30. Generate paced FSR 2x pictures on the native direct queue.
// VINT, 2026-12-30. Support the shared pacing clocks in the native renderer.
//! The present lane: the engine's `PresentX` (console queue slot `0x100`) as
//! one PC present, or an interpolated picture followed by the original.
//!
//! The engine renders into its own DEFAULT display targets (texture arm E) and
//! keeps them. Per flip the lane records one direct list on the image DXGI
//! presents next, chosen once from the decoded planes:
//!
//! - **one plane** (the output is the plane): the display target
//!   `COMMON -> COPY_SOURCE`, the back buffer `PRESENT -> COPY_DEST`, one
//!   `CopyResource`, and both back;
//! - **one plane of another size**: the compose draw ([`super::compose`])
//!   with plane 0 alone, scaled to the image;
//! - **two planes** (game plane + UI plane, the title's default SDR path): one
//!   full-screen draw ([`super::compose`]) that samples both planes scaled to
//!   the image and blends plane 1 over plane 0 with premultiplied alpha;
//!
//! The list is
//! executed on the engine's direct queue through the queue's own order (so it
//! runs after the frame's lists, and the book's retirement clock sees the
//! copy's value), then the chain presents: `Present(0, ALLOW_TEARING)` when
//! the factory supports tearing, `Present(0, 0)` otherwise, `Present(1, 0)`
//! for the PC vsync choice ([`PresentSync`], read once per present from a [`SyncSource`]).
//!
//! **Source layout.** A display target is a title texture driven by enhanced
//! barriers only. The title's last barrier before `PresentX` names its layout
//! 31 (`PRESENT`, state 22), which the barrier slot records as the host
//! `COMMON` ([`SOURCE_LAYOUT`]). `COMMON` admits copy-source and shader-resource
//! reads on a direct list, and the frame's lists ran in earlier
//! `ExecuteCommandLists` calls, so the lane reads the planes with no barrier
//! of its own on them; only its back buffers (legacy states) move.
//!
//! **Images.** Always the window's client size, like a PC title's back
//! buffers: created at it, and resized when the window's `WM_SIZE` reports a
//! new one ([`client::ClientWatch`], one atomic load per present, no Win32
//! query). A size change waits the last list's fence (a real completion, once
//! per change), then resizes. At the title's native 2560x1440 client the game
//! plane maps 1:1 and the 4K UI plane is downsampled in the same draw.
//! `DXGI_SCALING_STRETCH` covers only the frames between a `WM_SIZE` and the
//! next present.
//!
//! **Latency.** The engine's back-buffer reuse wait (`WaitFrameEventX(2)`) waits
//! [`PresentLane::waitable`], the chain's frame-latency object (max latency 2). One
//! recording pair per image is reused after its last copy's fence; with three images and
//! latency 2 that fence is long reached, so the check is one `GetCompletedValue`.
//!
//! The default path has no readback or CPU wait in steady state. For VINT
//! display clocks, one slot follows the chain through the ordered present.

mod generated;

use crate::measure::gpu_events::own;
use enginehook_contract::picture::{picture, Picture};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use windows::Win32::Foundation::{HANDLE, HWND, WAIT_OBJECT_0, WAIT_TIMEOUT};
use windows::Win32::Graphics::Direct3D12::{
    ID3D12CommandAllocator, ID3D12CommandList, ID3D12Device, ID3D12GraphicsCommandList,
    ID3D12Resource, D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_RESOURCE_STATE_PRESENT,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_R10G10B10A2_TYPELESS,
    DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT,
    DXGI_FORMAT_R16G16B16A16_TYPELESS, DXGI_FORMAT_R8G8B8A8_TYPELESS,
    DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM_SRGB,
};
use windows::Win32::System::Threading::WaitForSingleObject;
use windows::core::HRESULT;

use super::compose::{plane_shape, ComposePlane, Composer, HostColour};
use super::sample::ScreenSample;
use client::ClientWatch;
use super::swapchain::WindowChain;
use super::{transition, PresentAnswer};
use crate::device::DeviceOpen;
use crate::error::{hr, Error, Result, Step};
use crate::fence::{self, FenceTimeline, STALL_MS};
use crate::queue::DirectQueue;

enginehook_telemetry::counters! {
    pub PRESENT_REQUESTS = "present/requests";
    pub PRESENT_APPLIED = "present/applied";
    pub PRESENT_COPIED = "present/copied";
    pub PRESENT_COMPOSED = "present/composed";
    pub PRESENT_SCALED = "present/scaled";
    pub PRESENT_REFUSED = "present/refused";
    pub PRESENT_OCCLUDED = "present/occluded";
    pub PRESENT_TIME = "present/time";
    // The DXGI `Present` call alone (inside `present/time`): the driver's
    // part of a present, apart from the copy and its execute.
    pub PRESENT_DXGI = "present/dxgi-present";
    pub PRESENT_RESIZES = "present/resizes";
    pub PRESENT_ALLOCATOR_WAITS = "present/allocator-waits";
    pub PRESENT_STALL_FRAMES = "present/stall-frames";
    pub PRESENT_STALL_BUSY = "present/stall-busy";
    pub PRESENT_STALL_REFUSED = "present/stall-refused";
    // Measuring builds only (`present::screen_watch`).
    pub PRESENT_FOCUS_CHANGES = "present/focus-changes";
}

/// The enhanced layout a display target is in at `PresentX` (module doc,
/// "Source state"): the title's last barrier names its layout 31, the host
/// `COMMON`, in which a direct list copies and samples it with no barrier.
pub const SOURCE_LAYOUT: windows::Win32::Graphics::Direct3D12::D3D12_BARRIER_LAYOUT =
    windows::Win32::Graphics::Direct3D12::D3D12_BARRIER_LAYOUT_COMMON;

/// Images of the chain, one recording pair each.
const IMAGES: usize = 3;

/// Where the lane reads the user's present choice: one call per present (a
/// relaxed atomic load behind it), so a change in the settings menu takes
/// effect on the next frame.
pub type SyncSource = fn() -> PresentSync;

/// How the chain presents, from the user's setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresentSync {
    /// Uncapped: `Present(0, ALLOW_TEARING)` when the chain supports tearing,
    /// `Present(0, 0)` otherwise.
    Tearing,
    /// PC vsync: `Present(1, 0)`.
    Vsync,
}

/// What one present answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Presented {
    /// The image was shown (or the window was hidden / changing mode: the copy
    /// still ran and was fenced; nothing to redo).
    Shown,
    /// The device was removed, reset or hung, with the DXGI HRESULT: the
    /// caller stops ([`crate::removal::stop_present_lost`]).
    DeviceLost(HRESULT),
}

fn refuse(shape: &'static str) -> Error {
    Error::Unsupported { step: Step::Present, shape }
}

/// An SDR plane's check ([`check_plane`]).
pub fn check_source(desc: &D3D12_RESOURCE_DESC) -> Result<(u32, u32)> {
    check_plane(desc, HostColour::Sdr709)
}

/// A plane's check, from the description of the resource the texture seam
/// created: a whole 2D single-mip single-sample texture in the format group
/// of its colour, the R8G8B8A8 group for SDR (copyable into, or sampled for,
/// the UNORM chain) and R10G10B10A2 for HDR10 (the title's display mode 0).
/// A plane in the other colour's group is `present-hdr-mismatch`: the title
/// and the run's decision disagree. An
/// FP16 target (display mode 1) is `present-fp16-unported`; any other shape
/// is `present-plane-shape`.
pub fn check_plane(desc: &D3D12_RESOURCE_DESC, colour: HostColour) -> Result<(u32, u32)> {
    let sdr = matches!(
        desc.Format,
        DXGI_FORMAT_R8G8B8A8_TYPELESS | DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB
    );
    let hdr10 = matches!(desc.Format, DXGI_FORMAT_R10G10B10A2_TYPELESS | DXGI_FORMAT_R10G10B10A2_UNORM);
    if matches!(desc.Format, DXGI_FORMAT_R16G16B16A16_TYPELESS | DXGI_FORMAT_R16G16B16A16_FLOAT) {
        return Err(refuse("present-fp16-unported"));
    }
    let right = match colour {
        HostColour::Sdr709 => sdr,
        HostColour::Hdr10 => hdr10,
    };
    if !right && (sdr || hdr10) {
        return Err(refuse("present-hdr-mismatch"));
    }
    if !right || !plane_shape(desc) {
        return Err(refuse("present-plane-shape"));
    }
    let width = u32::try_from(desc.Width).map_err(|_| refuse("present-plane-shape"))?;
    Ok((width, desc.Height))
}

/// The `Present` arguments for a sync choice on a chain.
pub fn present_args(sync: PresentSync, tearing_supported: bool) -> (u32, bool) {
    match sync {
        PresentSync::Tearing => (0, tearing_supported),
        PresentSync::Vsync => (1, false),
    }
}

/// One decoded plane the lane presents: the display target the book
/// published and its source-rectangle extent.
#[derive(Clone, Copy)]
pub struct LanePlane<'a> {
    pub resource: &'a ID3D12Resource,
    pub extent: (u32, u32),
}

/// What the present records, decided once per present from the planes'
/// checked sizes and the images' extent (the window's client size).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresentPath {
    /// One plane of the images' size: `CopyResource` into the back buffer.
    Copy,
    /// One plane of another size: the compose draw with plane 0 alone.
    Scale,
    /// Two planes: the compose draw, both planes scaled to the images.
    Compose,
}

/// The path for the planes' checked sizes on images of `chain`'s extent.
pub fn present_path(base: (u32, u32), overlay: Option<(u32, u32)>, chain: (u32, u32)) -> PresentPath {
    match overlay {
        Some(_) => PresentPath::Compose,
        None if base == chain => PresentPath::Copy,
        None => PresentPath::Scale,
    }
}

/// A single full-size picture can bypass composition only when it is
/// already PQ, the ten-bit output is PQ, and no tone mapping is requested.
/// Even SDR on an SDR-tagged ten-bit chain needs a draw to convert R8 to R10.
fn hdr_path(path: PresentPath, input_pq: bool, output_pq: bool, map: bool) -> PresentPath {
    if path == PresentPath::Copy && (!input_pq || !output_pq || map) {
        PresentPath::Scale
    } else {
        path
    }
}

/// One image's recording pair and the fence value of its last copy.
struct Pair {
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    last: u64,
    // Keep the captured inputs alive until this list retires, even when
    // the dispatch only primes history and no extra flip is made.
    inputs: Option<Arc<crate::framegen::Inputs>>,
}

impl Pair {
    fn create(device: &ID3D12Device) -> Result<Self> {
        let _doing = enginehook_telemetry::doing::enter(enginehook_telemetry::doing::Doing::CommandOther);
        // SAFETY: a live device; the created objects are owned here.
        let allocator: ID3D12CommandAllocator = hr(Step::AllocatorCreation, unsafe {
            device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
        })?;
        crate::machine::memory::shared_ledger::object(crate::machine::memory::shared_ledger::Item::OtherAllocators, &allocator, 0);
        // SAFETY: as above; the list is created recording and closed at once.
        let list: ID3D12GraphicsCommandList = hr(Step::CommandListCreation, unsafe {
            device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
        })?;
        // SAFETY: a recording list.
        hr(Step::CommandListClose, unsafe { list.Close() })?;
        #[cfg(feature = "diagnostics")]
        crate::measure::debug_name::set(&list, format_args!("present list"));
        Ok(Pair { allocator, list, last: 0, inputs: None })
    }
}

struct LaneState {
    device: ID3D12Device,
    generator: crate::framegen::Generator,
    chain: WindowChain,
    monitor: u64,
    playback: super::pacer::playback::Playback,
    /// The window's client extent from its `WM_SIZE` (module doc, "Images").
    client: ClientWatch,
    /// The chain's images, fetched once per (re)size.
    images: Vec<ID3D12Resource>,
    pairs: Vec<Pair>,
    composer: Composer,
    presented: bool,
    /// The planes' extents of the last present (0: none yet, or one plane).
    planes: [(u32, u32); 2],
    /// Where the last present put the picture.
    picture: Picture,
}

impl LaneState {
    fn fetch_images(&mut self) -> Result<()> {
        self.images.clear();
        for index in 0..IMAGES as u32 {
            let image = self.chain.chain().back_buffer_at(index)?;
            self.composer.write_target(index, &image)?;
            self.images.push(image);
        }
        Ok(())
    }
}

/// The one present lane of the process (module doc).
pub struct PresentLane {
    /// The chain's frame-latency waitable, owned by the chain in `state`.
    waitable: HANDLE,
    tearing: bool,
    /// The run's output colour, read once when the lane is made: the chain's
    /// format and colour space, and what every present must agree with.
    colour: HostColour,
    sync: SyncSource,
    timeline: Arc<dyn FenceTimeline>,
    /// Whether a resource pointer is one EngineHook published (the book's).
    booked: Box<dyn Fn(usize) -> bool + Send + Sync>,
    /// The on-request screen sample ([`super::sample`]); composer slot
    /// [`SAMPLE_SLOT`].
    sample: ScreenSample,
    /// The direct queue again: what a loading frame ([`stall`]) that finds the
    /// device lost names in its report.
    stall_queue: DirectQueue,
    state: Mutex<LaneState>,
}

/// The composer slot of the screen sample target (after the chain's images).
const SAMPLE_SLOT: u32 = IMAGES as u32;

// SAFETY: the D3D12/DXGI objects are free-threaded; the recording pairs and
// the chain are used only under `state`'s lock; the waitable is a kernel
// handle valid for the chain's life, which is the lane's.
unsafe impl Send for PresentLane {}
// SAFETY: as above.
unsafe impl Sync for PresentLane {}

impl PresentLane {
    /// Creates the chain on `hwnd` (the `ShowWindow` window) on the direct
    /// `queue`, and one recording pair per image. `timeline` is the direct
    /// queue's fence (the frame host's),
    /// `booked` answers whether a plane's resource is one the book published.
    pub fn create(
        device: &DeviceOpen,
        queue: &DirectQueue,
        hwnd: HWND,
        timeline: Arc<dyn FenceTimeline>,
        sync: SyncSource,
        booked: Box<dyn Fn(usize) -> bool + Send + Sync>,
    ) -> Result<Self> {
        // The watch first, so no resize falls between the measure and it.
        let client = ClientWatch::install(hwnd)?;
        title_fps::start(hwnd);
        super::monitor::watch(hwnd);
        let colour = HostColour::of_run();
        let chain = WindowChain::create_for(device, queue, hwnd, colour)?;
        if colour == HostColour::Hdr10 {
            crate::overlay::set_output_pq(chain.plan().color_space == HostColour::Hdr10.dxgi());
            tracing::info!(
                format = chain.plan().format.0,
                color_space = chain.plan().color_space.0,
                "present: 10-bit chain"
            );
        }
        let extent = (chain.plan().width, chain.plan().height);
        client.seed(extent);
        let mut pairs = Vec::with_capacity(IMAGES);
        for _ in 0..IMAGES {
            pairs.push(Pair::create(device.device())?);
        }
        let format = colour.chain_format();
        let hdr10_white = enginehook_contract::hdr::output().map(|screen| screen.white_nits);
        let composer = Composer::create_for(device.device(), format, IMAGES as u32 + 1, hdr10_white)?;
        let sample = ScreenSample::create(device.device(), format)?;
        composer.write_target(SAMPLE_SLOT, sample.target())?;
        let mut state = LaneState {
            device: device.device().clone(),
            generator: Default::default(),
            chain,
            monitor: 0,
            playback: Default::default(),
            client,
            images: Vec::with_capacity(IMAGES),
            pairs,
            composer,
            presented: false,
            planes: [(0, 0); 2],
            picture: Picture::whole(extent),
        };
        state.fetch_images()?;
        Ok(PresentLane {
            waitable: state.chain.waitable(),
            tearing: state.chain.tearing_supported(),
            colour,
            sync,
            timeline,
            booked,
            sample,
            stall_queue: DirectQueue::from_raw(queue.raw().clone())?,
            state: Mutex::new(state),
        })
    }

    /// The chain's frame-latency waitable (owned by the lane; never close it).
    pub fn waitable(&self) -> HANDLE {
        self.waitable
    }

    /// Waits for the chain's frame-latency object: the frame of a present
    /// already made is off the queue ([`wait_shown`]). Not reached is
    /// [`Error::is_timeout`], a removed device [`Error::is_device_lost`].
    pub fn wait_latency(&self, still_ms: u32) -> Result<()> {
        use enginehook_telemetry::hitch::{On, waiting};
        let _waiting = waiting(On::Display, "present/latency", self.waitable.0 as usize);
        wait_shown(self.waitable, &*self.timeline, still_ms)
    }

    /// What a stalled latency wait reports: the direct fence's completed
    /// value and the newest copy value this lane submitted (`None` while the
    /// lane state is locked by a present or the fence is unreadable). Never
    /// blocks; read only for the stop line.
    pub fn stall_view(&self) -> (Option<u64>, Option<u64>) {
        let completed = self.timeline.completed().ok();
        let submitted = self
            .state
            .try_lock()
            .ok()
            .map(|state| state.pairs.iter().map(|pair| pair.last).max().unwrap_or(0));
        (completed, submitted)
    }

    /// Whether the chain was created with tearing.
    pub fn tearing_supported(&self) -> bool {
        self.tearing
    }

    /// The sync choice the lane presents with.
    pub fn sync(&self) -> PresentSync {
        (self.sync)()
    }

    /// The chain images' current extent.
    pub fn extent(&self) -> (u32, u32) {
        let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        (state.chain.plan().width, state.chain.plan().height)
    }

    /// The screen sample, once the list that copies it completed (no wait).
    pub fn take_sample(&self) -> Option<Box<[u8; enginehook_contract::screen::BYTES]>> {
        self.sample.take(self.timeline.completed().ok()?)
    }

    /// Whether `resource` is a resource EngineHook published.
    pub fn booked(&self, resource: usize) -> bool {
        (self.booked)(resource)
    }

    /// Presents the decoded planes (`base` = plane 0, `overlay` = the UI
    /// plane 1): copy, scale or compose into the next image ([`present_path`]),
    /// execute through `submit` (which runs the list on the engine's direct
    /// queue under the queue's order and answers its fence value), then
    /// `Present`.
    pub fn present(
        &self,
        base: LanePlane<'_>,
        overlay: Option<LanePlane<'_>>,
        submit: &mut dyn FnMut(&ID3D12CommandList) -> Result<u64>,
    ) -> Result<Presented> {
        self.present_as(HostColour::Sdr709, base, overlay, submit)
    }

    /// [`PresentLane::present`] of a picture in `colour`, the title's own
    /// statement at `PresentX` (the base plane's colour code): `base` is the
    /// scene, `overlay` its SDR interface plane. The HDR lane also maps
    /// a temporary eight-bit SDR scene into the ten-bit destination.
    pub fn present_as(
        &self,
        colour: HostColour,
        base: LanePlane<'_>,
        overlay: Option<LanePlane<'_>>,
        submit: &mut dyn FnMut(&ID3D12CommandList) -> Result<u64>,
    ) -> Result<Presented> {
        self.present_frame(0, colour, base, overlay, submit)
    }

    pub(crate) fn present_frame(
        &self,
        token: u64,
        colour: HostColour,
        base: LanePlane<'_>,
        overlay: Option<LanePlane<'_>>,
        submit: &mut dyn FnMut(&ID3D12CommandList) -> Result<u64>,
    ) -> Result<Presented> {
        enginehook_telemetry::count!(PRESENT_REQUESTS);
        enginehook_telemetry::timed!(PRESENT_TIME);
        let answer = if colour == self.colour || self.colour == HostColour::Hdr10 {
            self.present_inner(token, colour, base, overlay, submit)
        } else {
            Err(refuse("present-hdr-mismatch"))
        };
        match answer {
            Ok(_) => {
                enginehook_telemetry::count!(PRESENT_APPLIED);
                crate::pipeline::title_presented(title_fps::presented());
                super::late::presented();
            }
            Err(_) => enginehook_telemetry::count!(PRESENT_REFUSED),
        }
        answer
    }

    fn present_inner(
        &self,
        token: u64,
        input: HostColour,
        base: LanePlane<'_>,
        overlay: Option<LanePlane<'_>>,
        submit: &mut dyn FnMut(&ID3D12CommandList) -> Result<u64>,
    ) -> Result<Presented> {
        // SAFETY: live resources the book published.
        let base_desc = unsafe { base.resource.GetDesc() };
        checked_extent(&base_desc, base.extent, input)?;
        let overlay = match overlay {
            Some(plane) => {
                // SAFETY: as above.
                let desc = unsafe { plane.resource.GetDesc() };
                // The interface plane is SDR in both outputs.
                checked_extent(&desc, plane.extent, HostColour::Sdr709)?;
                Some((plane, desc))
            }
            None => None,
        };
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(code) = self.settled()? {
            return Ok(Presented::DeviceLost(code));
        }
        let current = (state.chain.plan().width, state.chain.plan().height);
        // A minimised window has no extent: the chain keeps its size.
        let output = state.client.extent().unwrap_or(current);
        if current != output {
            self.resize(&mut state, output)?;
            state.playback = Default::default();
        }
        let mut path = present_path(
            base.extent,
            overlay.as_ref().map(|(plane, _)| plane.extent),
            output,
        );
        if self.colour == HostColour::Hdr10 {
            let monitor = super::monitor::output();
            if state.monitor != monitor || current != output {
                // The watch reports colour changes independently of WM_SIZE.
                // Keep the title and SDK in their original encoding and
                // translate to the accepted DXGI encoding at the last draw.
                if current == output {
                    self.wait_images(&state)?;
                }
                state.monitor = monitor;
                state.chain.set_hdr10(monitor == 0 || monitor & 1 != 0);
                let pq = state.chain.plan().color_space == HostColour::Hdr10.dxgi();
                crate::overlay::set_output_pq(pq);
                tracing::info!(pq, monitor, "present: display encoding");
            }
            let output_pq = state.chain.plan().color_space == HostColour::Hdr10.dxgi();
            let input_pq = input == HostColour::Hdr10;
            state.composer.colours(input_pq, output_pq);
            path = hdr_path(path, input_pq, output_pq, crate::hdr::requires_compose());
        }
        state.composer.begin_frame(input, super::pacer::held_at_start());
        // The first present of each plane count, once (the UI plane's size
        // proves the legacy-UI layout).
        match overlay.as_ref() {
            Some((plane, _)) => enginehook_telemetry::once! {
                tracing::info!(planes = 2, base = ?base.extent, ui_plane = ?plane.extent, output = ?output, colour = ?self.colour, "present: first two-plane present");
            },
            None => enginehook_telemetry::once! {
                tracing::info!(planes = 1, base = ?base.extent, output = ?output, colour = ?self.colour, "present: first one-plane present");
            },
        }
        // The title made its display targets again at another size.
        let planes = [base.extent, overlay.as_ref().map_or((0, 0), |(plane, _)| plane.extent)];
        if planes != state.planes {
            let before = std::mem::replace(&mut state.planes, planes);
            if before[0] != (0, 0) {
                tracing::info!(?before, now = ?planes, output = ?output, "present: plane sizes changed");
            }
        }
        // The game plane has the shape of the title's output, and the UI plane
        // lies over all of it.
        let picture = picture(output, base.extent);
        if picture != std::mem::replace(&mut state.picture, picture) {
            tracing::info!(?picture, window = ?output, title = ?base.extent, "present: the picture's place in the window");
        }
        debug_assert_eq!(state.chain.plan().format, self.colour.chain_format());
        let state = &mut *state;
        let newest = state.pairs.iter().map(|pair| pair.last).max().unwrap_or(0);
        let completed = if newest != 0 { self.timeline.completed()? } else { 0 };
        super::late::gpu_behind(completed < newest);
        let mut index = self.open_image(state, completed)?;
        let mut paired = false;
        if token != 0 && crate::framegen::enabled() && input != self.colour {
            // A temporary SDR plane on a PQ run can be a loading picture.
            // Consume its proof without reinterpreting the plane as HDR.
            let _ = crate::framegen::take(token, completed);
            state.generator.skip("temporary SDR scene on an HDR run");
        } else if token != 0 && crate::framegen::enabled() {
            match self.generate(state, token, index, base, &base_desc, overlay.as_ref(), output, completed, submit)? {
                generated::Next::Original => {}
                generated::Next::Lost(code) => return Ok(Presented::DeviceLost(code)),
                generated::Next::Advance => {
                    // Only after the first Present was actually made is
                    // DXGI's next index valid, including occluded windows.
                    index = self.open_image(state, self.timeline.completed()?)?;
                    paired = true;
                }
            }
        }
        let image = &state.images[index];
        let pair = &mut state.pairs[index];
        let stretch = crate::measure::gpu_trail::present_begin(&pair.list);
        if path == PresentPath::Copy {
            enginehook_telemetry::count!(PRESENT_COPIED);
            record_copy(pair, image, base.resource);
        } else {
            match path {
                PresentPath::Compose => enginehook_telemetry::count!(PRESENT_COMPOSED),
                _ => enginehook_telemetry::count!(PRESENT_SCALED),
            }
            let recorded = state.composer.record(
                &pair.list,
                index as u32,
                image,
                output,
                picture,
                ComposePlane { resource: base.resource, desc: &base_desc },
                overlay.as_ref().map(|(plane, desc)| ComposePlane { resource: plane.resource, desc }),
            );
            if let Err(why) = recorded {
                // Closed (never executed) so the pair's allocator and list
                // can be reset by the next present: a list left recording
                // would refuse both. The record refusal is the answer.
                // SAFETY: a recording list.
                let _ = unsafe { pair.list.Close() };
                return Err(why);
            }
        }
        // The settings overlay over the composed image (one load when off).
        if let Err(why) = crate::overlay::record(&pair.list, index as u32, image, output) {
            // SAFETY: a recording list (closed, never executed, as above).
            let _ = unsafe { pair.list.Close() };
            return Err(why);
        }
        // The screen sample, only when one was asked for (one load otherwise).
        let sampled = self.sample.record(
            &pair.list,
            &state.composer,
            SAMPLE_SLOT,
            ComposePlane { resource: base.resource, desc: &base_desc },
            overlay.as_ref().map(|(plane, desc)| ComposePlane { resource: plane.resource, desc }),
        );
        let sampled = match sampled {
            Ok(sampled) => sampled,
            Err(why) => {
                // Closed (never executed), as for a refused compose above.
                // SAFETY: a recording list.
                let _ = unsafe { pair.list.Close() };
                return Err(why);
            }
        };
        // SAFETY: a recording list. A failed `Close` still leaves the list
        // closed (D3D12 reports the recording error there), so the next
        // present's reset is legal.
        #[cfg(feature = "diagnostics")]
        let probe = super::probe::tick().map(|frame| {
            let mut sources: Vec<(&'static str, &ID3D12Resource)> = vec![("plane0", base.resource)];
            if let Some((plane, _)) = overlay.as_ref() {
                sources.push(("plane1", plane.resource));
            }
            sources.push(("back-buffer", image));
            super::probe::record(frame, &pair.list, &sources)
        });
        crate::measure::gpu_trail::present_end(&pair.list, stretch);
        hr(Step::CommandListClose, unsafe { pair.list.Close() })?;
        // The static upcast: no `QueryInterface` per present.
        pair.last = submit(<&ID3D12CommandList>::from(&pair.list))?;
        // The frame's mesh records are final when this value completes.
        #[cfg(any(feature = "telemetry", feature = "diagnostics"))]
        crate::measure::mesh_groups::present(&self.timeline, pair.last);
        if sampled {
            self.sample.submitted(pair.last);
        }
        #[cfg(feature = "diagnostics")]
        if let Ok(completed) = self.timeline.completed() {
            super::probe::finish_passes(completed);
        }
        #[cfg(feature = "diagnostics")]
        if let Some(capture) = probe {
            if self.timeline.wait_while_moving(pair.last, STALL_MS).is_ok() {
                super::probe::finish(capture);
            }
        }
        #[cfg(feature = "diagnostics")]
        {
            crate::measure::debug_messages::presented();
            crate::device::drop_debug_messages();
        }
        state.presented = true;
        let (interval, tearing) = present_args((self.sync)(), self.tearing);
        super::record::handed();
        // `None`: the frame before it still waits on the CPU. The answer then
        // comes to the next present.
        let mut call = state.chain.call(interval, tearing)?;
        call.timing = if paired {
            state.playback.follow()
        } else {
            state.playback.schedule(&self.timeline, &pair.allocator, pair.last)
        };
        let answer = self.timeline.present(call);
        answered(answer, "present-failed")
    }

    /// Waits until the present before this frame was made: only then may the
    /// chain be used. Not made, with the queue's fence still for [`STALL_MS`],
    /// is `present-held`. A device that present found lost.
    fn settled(&self) -> Result<Option<HRESULT>> {
        let made = self.timeline.presented(STALL_MS).map_err(|why| if why.is_device_lost() { refuse(WAIT_DEVICE_REMOVED) } else { why });
        match answered(made, "present-failed")? {
            Presented::Shown => Ok(None),
            Presented::DeviceLost(code) => Ok(Some(code)),
        }
    }

    fn wait_images(&self, state: &LaneState) -> Result<()> {
        // Every earlier list, the title's and the loading frames' alike.
        let last = state.pairs.iter().map(|pair| pair.last).max().unwrap_or(0);
        if let (true, Some(pair)) = (last != 0, state.pairs.first()) {
            wait_copied(&*self.timeline, &pair.allocator, last, STALL_MS)?;
        }
        Ok(())
    }

    /// Resizes the images to `size`: after every earlier copy completed (no
    /// image is referenced by queued work), with every image reference dropped.
    fn resize(&self, state: &mut LaneState, size: (u32, u32)) -> Result<()> {
        enginehook_telemetry::count!(PRESENT_RESIZES);
        self.wait_images(state)?;
        state.images.clear();
        state.chain.resize(size)?;
        state.fetch_images()
    }
}

/// What the lane answers for a `Present` made (`None`: not yet).
fn answered(answer: Result<Option<PresentAnswer>>, failed: &'static str) -> Result<Presented> {
    match answer {
        Ok(None | Some(PresentAnswer::Presented)) => Ok(Presented::Shown),
        Ok(Some(PresentAnswer::Occluded | PresentAnswer::ModeChanged)) => {
            enginehook_telemetry::count!(PRESENT_OCCLUDED);
            Ok(Presented::Shown)
        }
        Err(Error::Hr { step: Step::Present, code }) if crate::removal::present_lost(code) => Ok(Presented::DeviceLost(code)),
        Err(Error::Hr { step: Step::Present, code }) => {
            tracing::error!(hresult = format_args!("{:#010x}", code.0), why = failed, "present: DXGI Present failed");
            Err(refuse(failed))
        }
        Err(other) => Err(other),
    }
}

/// The device was removed under one of the lane's waits.
const WAIT_DEVICE_REMOVED: &str = "present-wait-device-removed";
/// A copy did not complete and the direct queue's fence stood still.
const WAIT_STALLED: &str = "present-wait-timeout";

/// Waits for the chain's frame-latency object, `waitable`. It shows no
/// progress of its own, so the direct queue's fence stands for it: a frame is
/// shown only after its work, and with no present left to show nothing is
/// submitted, the fence stops and the wait ends after `still_ms`.
fn wait_shown(waitable: HANDLE, timeline: &dyn FenceTimeline, still_ms: u32) -> Result<()> {
    fence::wait_while_moving(still_ms, || timeline.passed(), |ms| {
        // SAFETY: the chain's waitable, live for the lane's (process) life.
        match unsafe { WaitForSingleObject(waitable, ms) } {
            WAIT_OBJECT_0 => Ok(()),
            // A removed device leaves the object as it is; its fence tells.
            WAIT_TIMEOUT => Err(timeline.completed().err().unwrap_or(Error::WaitUnsatisfied { step: Step::FenceWait, value: 0 })),
            _ => Err(Error::Hr { step: Step::FenceWait, code: windows::core::Error::from_thread().code() }),
        }
    })
}

/// Waits for a copy of the lane, `value` on the direct timeline: an image's
/// last one before its allocator is reused, every one before a resize. It
/// ends unreached only when the fence stood still for `still_ms`: a hung
/// device, or work held for a label nobody writes. That asks the device
/// (through `child`, one of its objects) whether it was removed:
/// [`WAIT_DEVICE_REMOVED`] when it was, else [`WAIT_STALLED`]. Nothing
/// proceeds on an unreached value.
pub(super) fn wait_copied(
    timeline: &dyn FenceTimeline,
    child: &ID3D12CommandAllocator,
    value: u64,
    still_ms: u32,
) -> Result<()> {
    // For the stall report, the whole wait: each look lists its own.
    let _waiting = enginehook_contract::progress::waiting("present-copy", value, 0, None);
    match timeline.wait_while_moving(value, still_ms) {
        Err(why) if why.is_timeout() || why.is_device_lost() => {
            let mut device: Option<ID3D12Device> = None;
            // SAFETY: a live device child; `GetDevice` adds the reference the
            // returned interface releases.
            let removed = why.is_device_lost() || match unsafe { child.GetDevice(&mut device) }.ok().and(device) {
                // SAFETY: a live device.
                Some(device) => unsafe { device.GetDeviceRemovedReason() }.is_err(),
                None => true,
            };
            let shape = if removed { WAIT_DEVICE_REMOVED } else { WAIT_STALLED };
            tracing::error!(why = shape, value, "present: the wait for a copy failed");
            if !removed {
                // A removal logs its own trail (`removal`).
                crate::measure::gpu_trail::log(WAIT_STALLED);
            }
            Err(refuse(shape))
        }
        other => other,
    }
}

/// A plane's source rectangle must be the whole display target
/// (`present-extent-mismatch`), after the shape check ([`check_plane`]).
fn checked_extent(desc: &D3D12_RESOURCE_DESC, extent: (u32, u32), colour: HostColour) -> Result<()> {
    if check_plane(desc, colour)? != extent {
        return Err(refuse("present-extent-mismatch"));
    }
    Ok(())
}

/// Reopens `pair`'s list (the caller proved its last list completed).
fn reset(pair: &mut Pair) -> Result<()> {
    let _doing = enginehook_telemetry::doing::enter(enginehook_telemetry::doing::Doing::CommandOther);
    // SAFETY: the allocator's last list completed (checked by the caller).
    hr(Step::AllocatorReset, unsafe { pair.allocator.Reset() })?;
    // SAFETY: a closed list onto its own allocator.
    hr(Step::CommandListReset, unsafe { pair.list.Reset(&pair.allocator, None) })
}

/// Records the copy of `source` into `image` on `pair`'s open list.
fn record_copy(pair: &Pair, image: &ID3D12Resource, source: &ID3D12Resource) {
    let _event = own::scope(&pair.list, &own::PRESENT_COPY);
    // The source is a title texture in the enhanced layout `COMMON`
    // ([`SOURCE_LAYOUT`]), which a copy reads with no barrier; only the back
    // buffer (the lane's own, legacy states) moves.
    let open = [transition(image, D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_COPY_DEST)];
    let close = [transition(image, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_PRESENT)];
    // SAFETY: a recording list; both resources are live for the call and the
    // barriers borrow them without references (`transition`).
    unsafe {
        pair.list.ResourceBarrier(&open);
        pair.list.CopyResource(image, source);
        pair.list.ResourceBarrier(&close);
    }
}

static LANE: OnceLock<Arc<PresentLane>> = OnceLock::new();

/// Registers the process's present lane (the device owner does, once). A
/// second registration is `present-lane-second`.
pub fn install(lane: Arc<PresentLane>) -> std::result::Result<(), &'static str> {
    #[cfg(feature = "telemetry")]
    super::screen_watch::start(lane.state.lock().unwrap_or_else(PoisonError::into_inner).chain.chain().raw());
    LANE.set(lane).map_err(|_| "present-lane-second")?;
    enginehook_contract::screen::set_source(super::sample::request, super::sample::take);
    stall::start();
    Ok(())
}

/// The registered present lane.
pub fn installed() -> Option<&'static Arc<PresentLane>> {
    LANE.get()
}

mod client;
pub use client::window_dpi;
pub mod stall;
pub mod title_fps;

#[cfg(test)]
pub(crate) mod tests;
