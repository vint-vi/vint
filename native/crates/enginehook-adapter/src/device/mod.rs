//! Seams `create/device`, `create/device-staging` and `create/window`: the
//! title's device, its 64 KiB staging block and its window, answered by one
//! native PC device.
//!
//! - **`create/device`** (the call of `D3D12XboxCreateDevice`): redirected to
//!   [`create_device`]. It checks the descriptor version and the IID, takes the native
//!   device the boot opened on the highest-performance hardware adapter
//!   ([`open_pipeline_device`], [`hand_over`]; FL 12.1, GPU-upload heaps and resource
//!   binding tier 3 required), creates the [`D3d12Backend`], the one direct queue with its
//!   frame host, the console device object over them, and the flip swap chain on the window
//!   the window seam recorded. Only when all of it exists is anything published: the owner
//!   is stored and the console device pointer goes to `*r9`. A failure stops by name with
//!   nothing published.
//! - **`create/device-staging`**: the engine's `XMemVirtualAlloc` of 64 KiB of CPU memory
//!   becomes `VirtualAlloc(MEM_COMMIT|MEM_RESERVE, PAGE_READWRITE)`. The engine zero-fills
//!   it and frees it itself; it is CPU memory outside the `ResourceBook`.
//! - **`create/window`**: see [`window`].
//!
//! # The owner
//!
//! [`owner`] is the one process-wide [`DeviceOwner`]: the book and its backend (device,
//! allocator, uploader, descriptor sink), the frame host, the direct queue,
//! the swap chain and the DXGI factory. Later seams (buffers, textures,
//! present) reach the host through it and book nothing of their own. It is
//! set once, by the device seam, and never replaced: a second device create
//! is `device-second-create`. The console device pointer it records is the
//! engine's reference (the engine releases it at its teardown); the owner
//! only remembers the address and never releases it.
//!
//! The present lane (the flip chain on the `ShowWindow` window, one recording
//! pair per image) is created here and registered with the console layer
//! once the owner is published: queue slot `0x100` `PresentX` presents
//! through it and the frame wait `0x280(2)` waits its latency object.
//! The sync choice is
//! [`present_sync`]: the user's present setting (tearing + VRR default).

pub mod collector;
pub mod display_mode;
pub mod fence_wait;
pub mod frame;
mod install;
pub mod keys;
pub mod labels;
pub mod marker;
mod given_back;
mod memory_report;
pub mod settle;
pub mod timestamps;
pub mod update;
pub mod window;
#[cfg(test)]
mod tests;
#[cfg(test)]
pub(crate) mod tests_host;

use enginehook_d3d12::resource::CopyQueueAsked;
use enginehook_settings::model::CopyRoute;
use std::ffi::c_void;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use enginehook_contract::refusal::{Refusal, stop};
use enginehook_core::resources::ResourceBook;
use enginehook_d3d12::console::device::{self as console_device, DEVICE_IID};
use enginehook_d3d12::console::queue::{FrameOrder, QueueOrder, RetireClocks};
use enginehook_d3d12::device::{AdapterRequest, DeviceOpen, DeviceRequirements, open};
use enginehook_d3d12::frame::FrameHost;
use enginehook_d3d12::present::lane::{self, PresentLane, PresentSync};
use enginehook_d3d12::queue::DirectQueue;
use enginehook_d3d12::resource::D3d12Backend;
use enginehook_telemetry::count;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_1;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_FEATURE_D3D12_OPTIONS, D3D12_FEATURE_DATA_D3D12_OPTIONS, D3D12_RAYTRACING_TIER_1_1, D3D12_RESOURCE_BINDING_TIER_3,
};
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc,
};

pub use install::{install, install_table};
pub use install::audit;

/// Seam of the device create.
pub const SEAM: &str = "create/device";
/// Seam of the 64 KiB staging allocation.
pub const SEAM_STAGING: &str = "create/device-staging";
/// Seam of the window hook.
pub const SEAM_WINDOW: &str = "create/window";

enginehook_telemetry::counters! {
    pub REQUESTS = "device/requests";
    pub APPLIED = "device/applied";
    pub REFUSED = "device/refused";
    pub STAGING_ALLOC = "device/staging-alloc";
    pub STAGING_REFUSED = "device/staging-refused";
    pub SHOW_CALLS = "device/show-window";
}

/// `D3D12XBOX_CREATE_DEVICE_PARAMETERS.Version` the engine passes (`+0x00`).
pub const PARAMS_VERSION: u32 = 0x20004;
/// `+0x28 DisableDXR`: the engine sets 1.
pub const PARAMS_DISABLE_DXR_OFFSET: usize = 0x28;
/// The staging block size (`rdx` at the call).
pub const STAGING_SIZE: usize = 0x10000;
/// The staging call's console type (`r8`), flags (`r9`) and protect (stack).
pub const STAGING_TYPE: u32 = 0x2040_1000;
pub const STAGING_FLAGS: u32 = 0x283;
pub const STAGING_PROTECT: u32 = 0x42404;

const PARAMS_NULL: Refusal = Refusal::new("device-params-null");
const PARAMS_VERSION_REFUSED: Refusal = Refusal::new("device-params-version");
const PARAMS_DXR: Refusal = Refusal::new("device-params-dxr");
const DEVICE_IID_REFUSED: Refusal = Refusal::new("device-iid");
const DEVICE_ADAPTER_ARG: Refusal = Refusal::new("device-adapter-arg");
const DEVICE_OUT: Refusal = Refusal::new("device-out");
const GPU_UPLOAD_REQUIRED: Refusal = Refusal::new("gpu-upload-required");
const BINDING_TIER: Refusal = Refusal::new("device-binding-tier");
const WINDOW_MISSING: Refusal = Refusal::new("device-window-missing");
const SECOND_CREATE: Refusal = Refusal::new("device-second-create");
const LANE_SECOND: Refusal = Refusal::new("present-lane-second");

/// How the lane presents: the user's present setting, read once per present
/// (one relaxed load, no lookup). no V-sync until the user picks it.
pub fn present_sync() -> PresentSync {
    if enginehook_settings::hub::present_vsync() { PresentSync::Vsync } else { PresentSync::Tearing }
}
const DEVICE_FEATURES: Refusal = Refusal::new("device-features");
/// The title's create came with no device opened by the boot.
const DEVICE_NOT_OPENED: Refusal = Refusal::new("device-not-opened");
const STAGING_SIZE_REFUSED: Refusal = Refusal::new("staging-size");
const STAGING_SHAPE: Refusal = Refusal::new("staging-shape");
const STAGING_HOST: Refusal = Refusal::new("staging-host-refused");

/// What the native device must offer, read once at creation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Capabilities {
    /// `D3D12_OPTIONS16.GPUUploadHeapSupported`.
    pub gpu_upload: bool,
    /// `D3D12_OPTIONS.ResourceBindingTier` as its number (1..=3).
    pub binding_tier: i32,
    /// `D3D12_OPTIONS5.RaytracingTier` as its number (11 is tier 1.1).
    pub raytracing_tier: i32,
}

/// The device's capabilities against what the port requires.
pub fn check_capabilities(capabilities: &Capabilities) -> Result<(), Refusal> {
    if !capabilities.gpu_upload {
        return Err(GPU_UPLOAD_REQUIRED);
    }
    if capabilities.binding_tier < D3D12_RESOURCE_BINDING_TIER_3.0 {
        return Err(BINDING_TIER);
    }
    if capabilities.raytracing_tier < D3D12_RAYTRACING_TIER_1_1.0 {
        return Err(crate::xdxr::TIER);
    }
    Ok(())
}

/// The shape of one device request, checked once. `iid` is the 16 bytes the
/// title passed.
pub fn validate_request(
    adapter: usize,
    version: u32,
    disable_dxr: u32,
    iid: &[u8; 16],
) -> Result<(), Refusal> {
    if adapter != 0 {
        return Err(DEVICE_ADAPTER_ARG);
    }
    if version != PARAMS_VERSION {
        return Err(PARAMS_VERSION_REFUSED);
    }
    if disable_dxr != 1 {
        return Err(PARAMS_DXR);
    }
    if *iid != DEVICE_IID {
        return Err(DEVICE_IID_REFUSED);
    }
    Ok(())
}

/// The one process-wide host the device seam builds (module doc).
pub struct DeviceOwner {
    /// The one book of every host resource; it owns the backend.
    book: ResourceBook<D3d12Backend>,
    /// `resource pointer -> Key` of what the adapters published to the engine.
    keys: keys::ResourceKeys,
    first_words: crate::buffer::first_word::Words,
    frame: Arc<FrameHost>,
    /// The engine direct queue's submission order and retirement clock: the
    /// console queue submits through it; the book reads it at a release.
    order: Arc<QueueOrder>,
    queue: Arc<DirectQueue>,
    present: Arc<PresentLane>,
    open: DeviceOpen,
    capabilities: Capabilities,
    hwnd: usize,
    console: usize,
}

// SAFETY: every field is a free-threaded COM object, an `Arc` of one, a plain
// integer, or the chain (which declares itself `Send + Sync`); the console
// address is a number the owner never dereferences.
unsafe impl Send for DeviceOwner {}
// SAFETY: as above; the owner exposes only shared, thread-safe access.
unsafe impl Sync for DeviceOwner {}

impl DeviceOwner {
    /// The backend (device, allocator, uploader) the book creates through.
    pub fn backend(&self) -> &D3d12Backend {
        self.book.backend()
    }

    /// The one `ResourceBook`: every seam books its resources here.
    pub fn book(&self) -> &ResourceBook<D3d12Backend> {
        &self.book
    }

    /// The exact `resource pointer -> Key` map of published resources.
    pub fn keys(&self) -> &keys::ResourceKeys {
        &self.keys
    }

    /// The first words of meshlet buffers, for the CPU.
    pub fn first_words(&self) -> &crate::buffer::first_word::Words {
        &self.first_words
    }

    /// The frame host (the one fence domain of the direct queue).
    pub fn frame(&self) -> &Arc<FrameHost> {
        &self.frame
    }

    /// The engine direct queue's order (its submissions and fence clock).
    pub fn order(&self) -> &Arc<QueueOrder> {
        &self.order
    }

    /// The one native direct queue.
    pub fn queue(&self) -> &Arc<DirectQueue> {
        &self.queue
    }

    /// The present lane (window chain + per-image copy lists).
    pub fn present(&self) -> &Arc<PresentLane> {
        &self.present
    }

    /// The opened device: adapter facts and the DXGI factory.
    pub fn open(&self) -> &DeviceOpen {
        &self.open
    }

    /// What the device offered at creation.
    pub fn capabilities(&self) -> &Capabilities {
        &self.capabilities
    }

    /// The engine's window.
    pub fn hwnd(&self) -> usize {
        self.hwnd
    }

    /// The console device address published to the engine (its reference;
    /// the owner never releases it).
    pub fn console_device(&self) -> usize {
        self.console
    }
}

static OWNER: OnceLock<DeviceOwner> = OnceLock::new();

/// The device owner, once the device seam has published.
pub fn owner() -> Option<&'static DeviceOwner> {
    OWNER.get()
}

fn read_capabilities(open: &DeviceOpen) -> Result<Capabilities, Refusal> {
    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS::default();
    // SAFETY: `options` is the live out value of the size the feature names.
    unsafe {
        open.device().CheckFeatureSupport(
            D3D12_FEATURE_D3D12_OPTIONS,
            (&mut options as *mut D3D12_FEATURE_DATA_D3D12_OPTIONS).cast::<c_void>(),
            std::mem::size_of::<D3D12_FEATURE_DATA_D3D12_OPTIONS>() as u32,
        )
    }
    .map_err(|_| DEVICE_FEATURES)?;
    Ok(Capabilities {
        gpu_upload: open.info().heap_facts.gpu_upload,
        binding_tier: options.ResourceBindingTier.0,
        raytracing_tier: open.info().raytracing_tier.0,
    })
}

/// The adapter and requirements the device seam opens its device with; this crate's own tests get the software one.
const ADAPTER: AdapterRequest = if cfg!(test) { AdapterRequest::Software } else { AdapterRequest::Default };
const REQUIREMENTS: DeviceRequirements = DeviceRequirements {
    feature_level: D3D_FEATURE_LEVEL_12_1,
    resource_heap_tier2: true,
    debug_layer: cfg!(feature = "diagnostics"),
    typed_format_casting: true,
};

/// Sets the pipeline facts the stage store and the pre-create walk depend
/// on, from the opened device: the translator's host facts (its vendor,
/// whether it is made through AGS, which extension bits it reported,
/// whether its driver is RADV and whether its point samplers cut; part of
/// every stage key and of the store's identity), and whether the card takes
/// a pipeline's depth bias from the list (part of a biased pipeline's name).
fn set_pipeline_facts(open: &DeviceOpen) {
    let adapter = open.adapter();
    enginehook_d3d12::pipeline::set_host_device(
        adapter.vendor,
        adapter.through_ags(),
        open.ags_extensions(),
        adapter.radv(),
        open.info().points_cut,
    );
    enginehook_d3d12::pipeline::make::depth_bias::set_in_list(open.info().depth_bias_in_list);
}

/// Opens the title's device, without a window, a queue or the title: the
/// adapter, requirements and pipeline facts of [`build`]. The boot opens it
/// before the first window's stages (the shaders are keyed by the facts it
/// reports, the pipelines are made on it) and hands it over ([`hand_over`]);
/// `enginehook prewarm` and `enginehook precompile` open the same one. Stops
/// by name like [`build`]. A card that cannot run the title stops here, before
/// the preparation's long work and not after it.
///
/// `cache`: the cache folder, whose driver cache generation is settled first (the
/// driver cache's name goes with it); `fresh_driver_cache` starts an empty
/// one at the user's request (`enginehook_d3d12::pipeline::prepare_driver_cache`).
pub fn open_pipeline_device(cache: Option<&std::path::Path>, fresh_driver_cache: bool) -> DeviceOpen {
    if let Some(cache) = cache {
        enginehook_d3d12::pipeline::prepare_driver_cache(cache, fresh_driver_cache).unwrap_or_else(|e| e.stop_at(SEAM));
    }
    let open = open(ADAPTER, REQUIREMENTS).unwrap_or_else(|e| e.stop_at(SEAM));
    read_capabilities(&open).and_then(|found| check_capabilities(&found)).unwrap_or_else(|refusal| stop(SEAM, refusal));
    set_pipeline_facts(&open);
    open
}

/// VINT, 2026-12-30. Check the same hardware as play without starting
/// the title, opening a window or settling any cache generations.
pub fn inspect_preparation(
    root: &std::path::Path,
    stamp: &str,
    effects: enginehook_d3d12::pipeline::Effects,
) -> Result<Option<enginehook_d3d12::pipeline::Unprepared>, String> {
    let device = open(ADAPTER, REQUIREMENTS).map_err(|e| e.to_string())?;
    if device.adapter().vendor != 0x1002 {
        return Err("The full renderer requires an AMD graphics card".to_owned());
    }
    read_capabilities(&device).and_then(|caps| check_capabilities(&caps)).map_err(|why| {
        if why == GPU_UPLOAD_REQUIRED {
            "gpu-upload-required: check Resizable BAR and GPU upload heap support".to_owned()
        } else {
            why.name().to_owned()
        }
    })?;
    set_pipeline_facts(&device);
    enginehook_d3d12::pipeline::Preparation::inspect(root, ADAPTER, effects, stamp).map_err(|e| e.to_string())
}

/// The pipelines' preparation for the adapter [`open_pipeline_device`] will
/// choose, asked before it: no device is made. Stops by name like [`build`].
pub fn preparation(cache: &std::path::Path) -> enginehook_d3d12::pipeline::Preparation {
    enginehook_d3d12::pipeline::Preparation::of(cache, ADAPTER).unwrap_or_else(|e| e.stop_at(SEAM))
}

/// The device the boot opened, until the title's create takes it.
static OPENED: Mutex<Option<DeviceOpen>> = Mutex::new(None);

/// Hands the device the boot opened ([`open_pipeline_device`]) to the
/// title's own create ([`build`]). Before the title starts.
pub fn hand_over(open: DeviceOpen) {
    *OPENED.lock().unwrap_or_else(PoisonError::into_inner) = Some(open);
}

/// The device for the create: the one the boot handed over. Only the
/// in-process unit tests build an owner without a boot (`booted` false); they
/// open their own.
fn take_opened(booted: bool) -> Result<DeviceOpen, Refusal> {
    match OPENED.lock().unwrap_or_else(PoisonError::into_inner).take() {
        Some(open) => Ok(open),
        None if booted => Err(DEVICE_NOT_OPENED),
        None => Ok(open_pipeline_device(None, false)),
    }
}

/// Builds the whole host for the window `hwnd`; nothing is published here.
/// A failure drops what was built so far.
pub fn build(hwnd: usize) -> Result<DeviceOwner, Refusal> {
    if hwnd == 0 {
        return Err(WINDOW_MISSING);
    }
    // The pipeline disk tier is already installed on it, before the first
    // PSO create (the boot, after its shader stage). `boot::install` records
    // the cache folder before it installs the device hook, so on the title's
    // path it is always set.
    let open = take_opened(crate::boot::cache_root().is_some())?;
    // Checked when it was opened ([`open_pipeline_device`]).
    let capabilities = read_capabilities(&open)?;
    crate::antilag::start(&open);
    let queue = Arc::new(DirectQueue::create(open.device()).unwrap_or_else(|e| e.stop_at(SEAM)));
    // GPU timestamps of the measuring build only (`gpu_time`); nothing otherwise.
    queue.time_gpu(open.device(), enginehook_d3d12::measure::gpu_time::Lane::Direct);
    enginehook_d3d12::measure::gpu_time::init(open.device(), queue.raw());
    let frame = Arc::new(FrameHost::new(open.device(), &queue).unwrap_or_else(|e| e.stop_at(SEAM)));
    let order = Arc::new(QueueOrder::new(Arc::clone(&frame)));
    let clock: Arc<dyn RetireClocks> = order.clone();
    enginehook_d3d12::resource::ask_copy_queue(match enginehook_settings::hub::settings().copy_queue {
        CopyRoute::Auto => CopyQueueAsked::Auto,
        CopyRoute::Own => CopyQueueAsked::Own,
        CopyRoute::Direct => CopyQueueAsked::Direct,
    });
    let backend = D3d12Backend::new(open.device().clone(), *open.info(), clock, &queue)
        .unwrap_or_else(|e| e.stop_at(SEAM));
    // A plane resource is presentable only if the book published it.
    let booked = Box::new(|resource: usize| {
        owner().is_some_and(|owner| owner.keys().get(resource).is_some())
    });
    let present = Arc::new(
        PresentLane::create(
            &open,
            &queue,
            HWND(hwnd as *mut c_void),
            frame.timeline(),
            present_sync,
            booked,
        )
        .unwrap_or_else(|e| e.stop_at(SEAM)),
    );
    let console_order: Arc<dyn FrameOrder> = order.clone();
    let console = console_device::create(
        open.device(),
        Arc::clone(&queue),
        console_order,
        Arc::clone(order.clocks()),
        Arc::clone(backend.allocator()),
    );
    Ok(DeviceOwner {
        book: ResourceBook::new(backend),
        keys: keys::ResourceKeys::new(),
        first_words: Default::default(),
        frame,
        order,
        queue,
        present,
        open,
        capabilities,
        hwnd,
        console: console as usize,
    })
}

/// Handles one device request end to end: validate, build, publish. `Ok`
/// means the owner is stored and `*out` holds the console device.
///
/// # Safety
/// `params` points at the engine's 0x50-byte descriptor, `iid` at 16 bytes and
/// `out` at a writable pointer slot (or each is null and refused).
pub unsafe fn create(
    adapter: usize,
    params: *const u8,
    iid: *const [u8; 16],
    out: *mut *mut c_void,
) -> Result<(), Refusal> {
    if params.is_null() {
        return Err(PARAMS_NULL);
    }
    if iid.is_null() {
        return Err(DEVICE_IID_REFUSED);
    }
    if out.is_null() {
        return Err(DEVICE_OUT);
    }
    // SAFETY: by this function's contract; the descriptor is 0x50 bytes.
    let (version, dxr, iid) = unsafe {
        (
            params.cast::<u32>().read_unaligned(),
            params.add(PARAMS_DISABLE_DXR_OFFSET).cast::<u32>().read_unaligned(),
            iid.read_unaligned(),
        )
    };
    validate_request(adapter, version, dxr, &iid)?;
    if OWNER.get().is_some() {
        return Err(SECOND_CREATE);
    }
    let hwnd = window::recorded().ok_or(WINDOW_MISSING)?;
    let owner = build(hwnd)?;
    let console = owner.console;
    let present = Arc::clone(&owner.present);
    OWNER.set(owner).map_err(|_| SECOND_CREATE)?;
    memory_report::register();
    // The streamed-texture status completes on the copy clock.
    crate::dstorage::textures::engine::register_probe();
    // Stored mips load with DirectStorage on this device; on the title's path the boot recorded the
    // cache root before the device hook was installed.
    crate::dstorage::texture_store::stored::install(OWNER.get().ok_or(SECOND_CREATE)?)?;
    frame::install_boundary(OWNER.get().ok_or(SECOND_CREATE)?)?;
    lane::install(present).map_err(|_| LANE_SECOND)?;
    // The ray-tracing build pipelines (ours and the driver's own) compile
    // while the title loads, not in its first build.
    let backend = OWNER.get().ok_or(SECOND_CREATE)?.backend();
    enginehook_d3d12::acceleration::warm::start(backend.device(), backend.info());
    // SAFETY: `out` is the engine's writable output slot.
    unsafe { out.write(console as *mut c_void) };
    Ok(())
}

/// The call-site hook of `D3D12XboxCreateDevice(adapter, params, iid, out)`:
/// answers `S_OK` with the console device in `*out`, or stops by name.
pub extern "system" fn create_device(
    adapter: usize,
    params: *const u8,
    iid: *const [u8; 16],
    out: *mut *mut c_void,
) -> i32 {
    count!(REQUESTS);
    // SAFETY: the engine's call passes its stack descriptor, the IID constant and
    // its global output slot.
    match unsafe { create(adapter, params, iid, out) } {
        Ok(()) => {
            count!(APPLIED);
            0
        }
        Err(refusal) => {
            count!(REFUSED);
            stop(SEAM, refusal)
        }
    }
}

/// The shape of the staging request, checked once.
pub fn validate_staging(
    addr: usize,
    size: usize,
    type_: u32,
    flags: u32,
    protect: u32,
) -> Result<(), Refusal> {
    if size != STAGING_SIZE {
        return Err(STAGING_SIZE_REFUSED);
    }
    if addr != 0 || type_ != STAGING_TYPE || flags != STAGING_FLAGS || protect != STAGING_PROTECT
    {
        return Err(STAGING_SHAPE);
    }
    Ok(())
}

/// Allocates the staging block: `VirtualAlloc` of 64 KiB, read-write.
pub fn staging_block(
    addr: usize,
    size: usize,
    type_: u32,
    flags: u32,
    protect: u32,
) -> Result<*mut c_void, Refusal> {
    validate_staging(addr, size, type_, flags, protect)?;
    // SAFETY: a fresh allocation in this process, no address requested.
    let base = unsafe {
        VirtualAlloc(std::ptr::null(), STAGING_SIZE, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE)
    };
    if base.is_null() {
        return Err(STAGING_HOST);
    }
    Ok(base)
}

/// The call-site hook of the staging `XMemVirtualAlloc(addr, size, type,
/// flags, protect)`.
pub extern "system" fn staging_alloc(
    addr: usize,
    size: usize,
    type_: u32,
    flags: u32,
    protect: u32,
) -> *mut c_void {
    match staging_block(addr, size, type_, flags, protect) {
        Ok(base) => {
            count!(STAGING_ALLOC, size);
            base
        }
        Err(refusal) => {
            count!(STAGING_REFUSED);
            stop(SEAM_STAGING, refusal)
        }
    }
}
