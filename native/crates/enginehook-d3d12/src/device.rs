//! The host device: one D3D12 device on the adapter the caller selected.
//!
//! The backend does not choose an adapter by guesswork. [`AdapterRequest`]
//! says what the caller needs — the host's highest-performance hardware
//! adapter, the hardware adapter with a given LUID, or the software rasterizer
//! — and [`open`] either creates the device on exactly that adapter or answers
//! a named [`Error`]. There is no fallback adapter, no software device behind a
//! missing hardware one and no feature-level downgrade: a default or LUID
//! request that lands on a software adapter is [`Error::NoAdapter`], and only
//! the explicit [`AdapterRequest::Software`] may select one.
//!
//! The facts the device decides — its feature level, resource heap tier,
//! descriptor increments, and the heap shapes it grants — are read once here,
//! at the decision that knows what the host can do, and handed to the caller as
//! [`DeviceInfo`]. Operations afterwards read those facts from `DeviceInfo`;
//! they never re-query the device per object.
//!
//! # The debug layer
//!
//! With [`DeviceRequirements::debug_layer`], the layer is configured before the
//! device exists, and the device's message queue is kept on [`DeviceOpen`] and
//! published for failure reports: a failing host call writes the messages it
//! queued at once, and a `STRICT STOP` appends the ones still stored. A
//! diagnostics build also tells every different message when it first comes
//! (`crate::measure::debug_messages`). Only
//! corruption breaks into a debugger. A configured layer whose queue nobody
//! holds would be a layer whose messages are never read, so it is an open
//! failure, not a silently quieter run.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Graphics::Direct3D::{
    D3D_FEATURE_LEVEL, D3D_FEATURE_LEVEL_11_0, D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_12_0,
    D3D_FEATURE_LEVEL_12_1, D3D_FEATURE_LEVEL_12_2,
};
use windows::Win32::Graphics::Direct3D12::{
    D3D12CreateDevice, D3D12GetDebugInterface, D3D12_FEATURE_DATA_D3D12_OPTIONS,
    D3D12_FEATURE_DATA_SHADER_MODEL, D3D12_FEATURE_SHADER_MODEL, D3D_SHADER_MODEL, D3D_SHADER_MODEL_6_7,
    D3D12_FEATURE_DATA_D3D12_OPTIONS16, D3D12_FEATURE_DATA_D3D12_OPTIONS19, D3D12_FEATURE_DATA_D3D12_OPTIONS3, D3D12_FEATURE_DATA_D3D12_OPTIONS5,
    D3D12_FEATURE_DATA_FEATURE_LEVELS, D3D12_FEATURE, D3D12_FEATURE_D3D12_OPTIONS,
    D3D12_FEATURE_D3D12_OPTIONS16, D3D12_FEATURE_D3D12_OPTIONS19, D3D12_FEATURE_D3D12_OPTIONS3, D3D12_FEATURE_D3D12_OPTIONS5,
    D3D12_FEATURE_FEATURE_LEVELS, D3D12_RAYTRACING_TIER,
    D3D12_RESOURCE_HEAP_TIER, D3D12_RESOURCE_HEAP_TIER_2, D3D12_TILED_RESOURCES_TIER,
    ID3D12Debug, ID3D12Debug1, ID3D12Device, ID3D12InfoQueue, D3D12_DESCRIPTOR_HEAP_TYPE,
    D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, D3D12_DESCRIPTOR_HEAP_TYPE_DSV,
    D3D12_DESCRIPTOR_HEAP_TYPE_RTV, D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER,
    D3D12_MESSAGE_SEVERITY, D3D12_MESSAGE_SEVERITY_CORRUPTION, D3D12_MESSAGE_SEVERITY_ERROR,
    D3D12_MESSAGE_SEVERITY_INFO, D3D12_MESSAGE_SEVERITY_WARNING, D3D12_MESSAGE,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_ADAPTER_FLAG3_SOFTWARE, DXGI_CREATE_FACTORY_FLAGS,
    DXGI_ERROR_UNSUPPORTED, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE, IDXGIAdapter1, IDXGIAdapter4,
    IDXGIFactory4, IDXGIFactory6,
};
use windows::core::Interface;

#[cfg(feature = "amd")]
#[path = "device_ags.rs"]
mod ags;
#[cfg(feature = "amd")]
use ags as hardware;
#[cfg(not(feature = "amd"))]
#[path = "device_standard.rs"]
mod standard;
#[cfg(not(feature = "amd"))]
use standard as hardware;
#[path = "device_start.rs"]
mod start;
mod upload_heaps;
pub use start::{NO_SHADING_RATE, shades_at_rates};

#[cfg(test)]
#[path = "device_tests.rs"]
mod tests;

use crate::descriptor::slot_of;
use crate::error::{hr, Error, Result, Step};
use crate::heap::HeapFacts;
use windows::Win32::Foundation::E_INVALIDARG;

/// The feature levels the open asks the device to report. 12.2 first, so the
/// answer is the highest the device supports among them.
const FEATURE_LEVELS: [D3D_FEATURE_LEVEL; 5] = [
    D3D_FEATURE_LEVEL_12_2,
    D3D_FEATURE_LEVEL_12_1,
    D3D_FEATURE_LEVEL_12_0,
    D3D_FEATURE_LEVEL_11_1,
    D3D_FEATURE_LEVEL_11_0,
];

/// The adapter a device must be created on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AdapterRequest {
    /// The host's highest-performance **hardware** adapter. A software adapter
    /// is never selected by this request.
    Default,
    /// The adapter with this LUID ([`luid_bits`]), or [`Error::NoAdapter`]. A
    /// software adapter is never selected by this request.
    Luid(u64),
    /// The host's software rasterizer, or [`Error::NoAdapter`].
    Software,
}

impl AdapterRequest {
    /// The request's name, as a report prints it.
    pub const fn name(self) -> &'static str {
        match self {
            AdapterRequest::Default => "default",
            AdapterRequest::Luid(_) => "luid",
            AdapterRequest::Software => "software",
        }
    }
}

/// What the caller needs the device to be.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceRequirements {
    /// The lowest feature level the caller's shaders and resource shapes need.
    pub feature_level: D3D_FEATURE_LEVEL,
    /// Whether resource heap tier 2 (textures and buffers in one heap) is
    /// required. A caller that never mixes them may pass `false`.
    pub resource_heap_tier2: bool,
    /// Whether the D3D12 debug layer is loaded and configured before the
    /// device is created. Off in the product build.
    pub debug_layer: bool,
    /// Whether views of a fully typed resource in another member of its cast set
    /// are required (`OPTIONS3.CastingFullyTypedFormatSupported`). The title asks
    /// for them. The view check (`descriptor::compat`) admits a same-family pair
    /// on this fact.
    pub typed_format_casting: bool,
}

impl DeviceRequirements {
    /// The product requirements: feature level 12.0, tier 2, no debug layer.
    pub const NATIVE: DeviceRequirements = DeviceRequirements {
        feature_level: D3D_FEATURE_LEVEL_12_0,
        resource_heap_tier2: true,
        debug_layer: false,
        typed_format_casting: true,
    };
}

/// A LUID as one number: the high part above the low part. Both halves name
/// the adapter; the low one alone is the same on two adapters whose high
/// parts differ.
pub const fn luid_bits(luid: windows::Win32::Foundation::LUID) -> u64 {
    ((luid.HighPart as u32 as u64) << 32) | luid.LowPart as u64
}

/// The adapter a device was created on, as the host described it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdapterInfo {
    /// The adapter's LUID, whole ([`luid_bits`]).
    pub luid: u64,
    /// The adapter's name, decoded from the host's wide string.
    pub name: String,
    /// The adapter's dedicated video memory in bytes.
    pub dedicated_video_memory: u64,
    /// Whether the host flags this adapter as the software rasterizer.
    pub software: bool,
    /// The adapter's PCI vendor id (`0x1002` AMD, `0x10de` NVIDIA, `0x8086` Intel).
    pub vendor: u32,
}

impl AdapterInfo {
    /// Whether [`open`] makes this adapter's device through AGS: in the
    /// `amd` flavour every hardware adapter (a non-AMD one is refused
    /// there), never the software rasterizer; in the standard one none. The translator's host facts follow it
    /// (`pipeline::set_host_device`).
    pub const fn through_ags(&self) -> bool {
        crate::gpu_build::AGS && !self.software
    }

    /// Whether the adapter's driver is Mesa RADV: Linux gives the Vulkan
    /// device's name here, which RADV ends with its own mark ("AMD Radeon RX
    /// 7900 XTX (RADV NAVI31)"). The Windows driver's names have none.
    pub fn radv(&self) -> bool {
        !self.software && self.vendor == crate::gpu_build::AMD_VENDOR && self.name.contains("(RADV ")
    }
}

/// What the device the backend opened reports.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceInfo {
    /// The highest feature level the device reports. Never below the level the
    /// caller required: a device that reports lower is refused at open.
    pub feature_level: D3D_FEATURE_LEVEL,
    /// The device's resource heap tier.
    pub resource_heap_tier: D3D12_RESOURCE_HEAP_TIER,
    /// The device's tiled-resources tier.
    pub tiled_resources_tier: D3D12_TILED_RESOURCES_TIER,
    /// The device's ray-tracing tier, read once from
    /// `D3D12_FEATURE_D3D12_OPTIONS5`. An acceleration-structure create reads
    /// this fact here; it never re-queries the device for it.
    pub raytracing_tier: D3D12_RAYTRACING_TIER,
    /// The device's maximum GPU virtual address bits per resource.
    pub max_gpu_va_bits: u32,
    /// The heap shapes the device grants.
    pub heap_facts: HeapFacts,
    /// A point sampler never takes the texel above the place
    /// (`D3D12_OPTIONS19.PointSamplingAddressesNeverRoundUp`), where the
    /// console's rounds the place first. `false` without an answer: before
    /// that word D3D12 asked for the rounding.
    pub points_cut: bool,
    /// The card takes a pipeline's depth bias, clamp and slope from the list
    /// (`D3D12_OPTIONS16.DynamicDepthBiasSupported`). `false` without an
    /// answer. What is done with it: `pipeline::make::depth_bias`.
    pub depth_bias_in_list: bool,
    descriptor_increments: [u32; 4],
}

impl DeviceInfo {
    /// Reads the device facts from an already-created device, sharing every
    /// query and named refusal with [`open`].
    ///
    /// The device did not pass through [`open`]'s requirement checks, so this
    /// validates the product requirements ([`DeviceRequirements::NATIVE`]):
    /// feature level 12.0 and resource heap tier 2. Every fact is read from
    /// the device through the same `read_device_info` implementation; nothing
    /// is defaulted.
    pub fn from_device(device: &ID3D12Device) -> Result<Self> {
        read_device_info(device, DeviceRequirements::NATIVE)
    }

    /// The device's descriptor increment in bytes for `heap_type`.
    ///
    /// A type with no slot is [`Error::Unsupported`] named
    /// `descriptor-heap-type`; no increment is guessed.
    pub fn descriptor_increment(&self, heap_type: D3D12_DESCRIPTOR_HEAP_TYPE) -> Result<u32> {
        let slot = slot_of(heap_type)?;
        Ok(self.descriptor_increments[slot])
    }
}

/// The feature level's D3D name, as a report prints it.
pub const fn feature_level_name(level: D3D_FEATURE_LEVEL) -> &'static str {
    match level.0 {
        0xC000 => "11_0",
        0xC100 => "11_1",
        0xC200 => "12_0",
        0xC300 => "12_1",
        0xC400 => "12_2",
        _ => "unrecognized",
    }
}

/// The configured debug layer, kept alive with the device.
pub struct DebugLayer {
    queue: ID3D12InfoQueue,
}

impl DebugLayer {
    /// The layer's message queue.
    pub fn message_queue(&self) -> &ID3D12InfoQueue {
        &self.queue
    }
}

/// Every AGS extension bit the translator can use
/// (`crate::ags::bits`); the ones a device lacks are logged. None
/// in the standard flavour.
#[cfg(not(feature = "amd"))]
pub const AGS_EXTENSIONS: u32 = 0;
#[cfg(feature = "amd")]
pub const AGS_EXTENSIONS: u32 = crate::ags::bits::INTRINSICS16;

/// The opened backend: the factory the adapter came from, the device, the
/// facts learned at creation, and the configured debug layer when one was
/// asked for.
pub struct DeviceOpen {
    device: ID3D12Device,
    factory: IDXGIFactory6,
    adapter: AdapterInfo,
    info: DeviceInfo,
    debug: Option<Arc<DebugLayer>>,
    /// The AGS extension bits reported at creation; 0 for a device not made
    /// through AGS.
    ags_extensions: u32,
}

impl DeviceOpen {
    /// The device, by reference.
    pub fn device(&self) -> &ID3D12Device {
        &self.device
    }

    /// The adapter the device was created on.
    pub fn adapter(&self) -> &AdapterInfo {
        &self.adapter
    }

    /// What the device reports.
    pub fn info(&self) -> &DeviceInfo {
        &self.info
    }

    /// The DXGI factory the present path builds its swap chain from.
    pub fn factory(&self) -> &IDXGIFactory6 {
        &self.factory
    }

    /// The AGS extension bits reported at creation (`crate::ags::bits`;
    /// 0 for a device not made through AGS). The translator's intrinsics
    /// follow the reported bits (`pipeline::set_host_device`).
    pub const fn ags_extensions(&self) -> u32 {
        self.ags_extensions
    }

    /// The configured debug layer, when one was asked for.
    pub fn debug(&self) -> Option<&Arc<DebugLayer>> {
        self.debug.as_ref()
    }

    /// Takes the device and factory handles. The debug layer stays inside this
    /// value; a caller that needs it keeps the `DeviceOpen` or clones
    /// [`DeviceOpen::debug`] first.
    pub fn into_parts(self) -> (ID3D12Device, IDXGIFactory6) {
        (self.device, self.factory)
    }

    /// Adopts an already-created device instead of creating a second one.
    ///
    /// The factory is created locally through the same `CreateDXGIFactory2`
    /// path [`open`] uses, and the adapter facts are read from the factory's
    /// adapter for the device's own LUID. The device facts are read through
    /// [`DeviceInfo::from_device`], so the product feature-level and heap-tier
    /// checks are the same named errors.
    ///
    /// The original [`AdapterRequest`] cannot be recovered from an existing
    /// device, so its hardware/software selection policy is not re-checked
    /// and is named as unavailable rather than guessed. An adapter the
    /// factory does not report for the device's LUID is refused
    /// [`Error::NoAdapter`] named `adopted-luid`. A debug layer is configured
    /// before creation and cannot be attached here, so [`DeviceOpen::debug`]
    /// is `None` for an adopted device.
    pub fn from_device(device: ID3D12Device) -> Result<Self> {
        let factory = open_factory()?;
        let luid = unsafe { device.GetAdapterLuid() };
        let adapter: IDXGIAdapter1 = match hr(
            Step::AdapterSelection,
            unsafe { factory.EnumAdapterByLuid(luid) },
        ) {
            Ok(adapter) => adapter,
            Err(_) => return Err(Error::NoAdapter {
                kind: "adopted-luid",
            }),
        };
        let adapter_info = describe(&adapter)?;
        drop(adapter);
        let info = DeviceInfo::from_device(&device)?;
        Ok(DeviceOpen {
            device,
            factory,
            adapter: adapter_info,
            info,
            debug: None,
            ags_extensions: 0,
        })
    }
}

/// Creates the factory and the device on exactly the requested adapter: a
/// hardware adapter through AGS (AMD only; any other vendor or a host
/// without the AGS runtime is the named refusal `ags-*`), or directly in the
/// standard flavour (AMD only too, `standard-device-not-amd`), the NVIDIA
/// one (`nvidia-device-not-nvidia`, `nvidia-lane-count`) and the Intel one
/// (`intel-device-not-intel`, `intel-lane-count`,
/// `intel-card-without-64-bit-atomics-on-typed-views`), the
/// software adapter always directly.
///
/// The device is created at `requirements.feature_level` and then queried for
/// the highest level it reports. A device that reports lower than required is
/// [`Error::Unsupported`] at [`Step::DeviceCreation`] named
/// `feature-level-<level>`; there is no retry at a lower level.
pub fn open(request: AdapterRequest, requirements: DeviceRequirements) -> Result<DeviceOpen> {
    let _doing = enginehook_telemetry::doing::enter(enginehook_telemetry::doing::Doing::DeviceOpen);
    let validation = GPU_VALIDATION.load(Ordering::Relaxed);
    if requirements.debug_layer {
        enable_debug_layer(validation)?;
        tracing::info!(gpu_validation = validation, "debug layer on");
    } else if validation {
        tracing::warn!("gpu_validation is asked for, but only a build with the diagnostics feature has the debug layer");
    }
    #[cfg(any(feature = "telemetry", feature = "diagnostics"))]
    hr(Step::DebugLayer, crate::measure::dred::enable())?;

    let factory = open_factory()?;

    let (adapter, adapter_info) = select_adapter(&factory, request)?;
    // Test builds: only the one test the user named gets past here with a
    // hardware adapter (`enginehook_contract::test_card`).
    #[cfg(any(test, feature = "test-vendor-ags"))]
    if !adapter_info.software {
        enginehook_contract::test_card::before_hardware("device::open");
    }
    start::adapter(&adapter, &adapter_info.name);
    // A hardware device is made by the build's flavour (`device_ags.rs`,
    // `device_standard.rs`), the explicit software request without either
    // (WARP has no driver extension).
    let (device, ags_extensions) = if adapter_info.software {
        (plain_device(&adapter, requirements.feature_level)?, 0)
    } else {
        upload_heaps::ask();
        // The driver walks its on-disk shader cache while the device is made
        // (seconds, tens on a loaded machine): the open is work in flight,
        // bounded by `DEVICE_OPEN_LIMIT_MS` (`device-open-stalled`).
        let _opening = enginehook_contract::progress::DeviceOpening::enter();
        hardware::create(&adapter, adapter_info.vendor, requirements.feature_level)?
    };
    drop(adapter);
    crate::measure::gpu_events::start(&device);
    start::device(&device);
    crate::removal::watch(&device);
    #[cfg(feature = "nvidia")]
    crate::card_probe::start(&device);
    #[cfg(any(feature = "telemetry", feature = "diagnostics"))]
    crate::measure::dred::publish(&device);
    // The removal's lines reach every stop, with or without the debug layer.
    enginehook_contract::sink::set_host_detail(stop_detail);
    enginehook_contract::sink::set_lost_device_detail(crate::removal::crash_lines);
    let debug = if requirements.debug_layer {
        Some(Arc::new(debug_message_queue(&device)?))
    } else {
        None
    };

    let info = read_device_info(&device, requirements)?;
    Ok(DeviceOpen {
        device,
        factory,
        adapter: adapter_info,
        info,
        debug,
        ags_extensions,
    })
}

/// The device `D3D12CreateDevice` makes on `adapter`.
fn plain_device(adapter: &IDXGIAdapter1, level: D3D_FEATURE_LEVEL) -> Result<ID3D12Device> {
    let mut device: Option<ID3D12Device> = None;
    hr(Step::DeviceCreation, unsafe { D3D12CreateDevice(adapter, level, &mut device) })?;
    device.ok_or(Error::Hr {
        step: Step::DeviceCreation,
        code: windows::core::HRESULT(0),
    })
}

/// Creates the DXGI factory both [`open`] and [`DeviceOpen::from_device`] use.
fn open_factory() -> Result<IDXGIFactory6> {
    let base: IDXGIFactory4 = hr(
        Step::DxgiFactory,
        unsafe { CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)) },
    )?;
    base.cast().map_err(|e| Error::Hr {
        step: Step::DxgiFactory,
        code: e.code(),
    })
}

/// Whether the debug layer also checks on the GPU what the shaders read and
/// write ([`ask_gpu_validation`]).
static GPU_VALIDATION: AtomicBool = AtomicBool::new(false);

/// Asks for GPU-based validation, before the device is made (`[diagnostics]
/// gpu_validation` of the settings file). The layer then puts checks of its own
/// into every program and the driver compiles each a second time: slow, and a
/// driver may fail at a program that runs without them.
pub fn ask_gpu_validation() {
    GPU_VALIDATION.store(true, Ordering::Relaxed);
}

/// Loads the D3D12 debug layer before the device exists, with GPU-based
/// validation when `validation` says so. Its messages are read from the
/// device's queue ([`debug_message_queue`]).
fn enable_debug_layer(validation: bool) -> Result<()> {
    let mut debug: Option<ID3D12Debug> = None;
    hr(Step::DebugLayer, unsafe { D3D12GetDebugInterface(&mut debug) })?;
    let debug = debug.ok_or(Error::Hr {
        step: Step::DebugLayer,
        code: windows::core::HRESULT(0),
    })?;
    unsafe { debug.EnableDebugLayer() };
    if !validation {
        return Ok(());
    }
    let debug1: ID3D12Debug1 = debug.cast().map_err(|e| Error::Hr {
        step: Step::DebugLayer,
        code: e.code(),
    })?;
    unsafe { debug1.SetEnableGPUBasedValidation(true) };
    Ok(())
}

/// The debug layer's message queue, which the device (not the debug
/// interface) serves, configured and published for failure reports.
///
/// Corruption breaks into an attached debugger; error, warning and info do
/// not: a run has no debugger, and an unhandled break would end the process
/// without a line. Errors are reported instead, synchronously, by the stop
/// that follows them ([`note_host_failure`], [`stop_detail`]).
fn debug_message_queue(device: &ID3D12Device) -> Result<DebugLayer> {
    let queue: ID3D12InfoQueue = device.cast().map_err(|e| Error::Hr {
        step: Step::DebugMessageQueue,
        code: e.code(),
    })?;
    hr(Step::DebugMessageQueue, unsafe {
        queue.SetBreakOnSeverity(D3D12_MESSAGE_SEVERITY_CORRUPTION, true)
    })?;
    for quiet in [D3D12_MESSAGE_SEVERITY_ERROR, D3D12_MESSAGE_SEVERITY_WARNING, D3D12_MESSAGE_SEVERITY_INFO] {
        hr(Step::DebugMessageQueue, unsafe { queue.SetBreakOnSeverity(quiet, false) })?;
    }
    #[cfg(feature = "diagnostics")]
    crate::measure::debug_messages::listen(&queue)?;
    *DEBUG_QUEUE.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Published(queue.clone()));
    enginehook_contract::sink::set_host_detail(stop_detail);
    Ok(DebugLayer { queue })
}

/// The open debug layer's queue, read only at a host failure or a stop.
struct Published(ID3D12InfoQueue);
// SAFETY: the info queue is a free-threaded D3D12 interface; it is only read
// under the mutex below.
unsafe impl Send for Published {}

static DEBUG_QUEUE: std::sync::Mutex<Option<Published>> = std::sync::Mutex::new(None);

/// The most messages one report carries: the latest ones explain the failure.
const DEBUG_MESSAGES_MOST: u64 = 32;

/// Appends the debug layer's stored messages (the latest
/// [`DEBUG_MESSAGES_MOST`]) to `out`, one per line, and clears the queue. No
/// debug layer: nothing.
pub(crate) fn drain_debug_messages(out: &mut String) {
    use std::fmt::Write;
    let guard = DEBUG_QUEUE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(Published(queue)) = guard.as_ref() else {
        return;
    };
    let stored = unsafe { queue.GetNumStoredMessages() };
    for index in stored.saturating_sub(DEBUG_MESSAGES_MOST)..stored {
        let mut len = 0usize;
        if unsafe { queue.GetMessage(index, None, &mut len) }.is_err() || len == 0 {
            continue;
        }
        let mut storage = vec![0u64; len.div_ceil(8)];
        let message = storage.as_mut_ptr().cast::<D3D12_MESSAGE>();
        if unsafe { queue.GetMessage(index, Some(message), &mut len) }.is_err() {
            continue;
        }
        // SAFETY: the host wrote a whole message, its text inside `storage`.
        let message = unsafe { &*message };
        let text = if message.pDescription.is_null() {
            String::new()
        } else {
            let bytes = unsafe {
                std::slice::from_raw_parts(message.pDescription, message.DescriptionByteLength.saturating_sub(1))
            };
            String::from_utf8_lossy(bytes).into_owned()
        };
        let _ = writeln!(out, "d3d12-debug severity={} id={} {text}", severity_name(message.Severity), message.ID.0);
    }
    unsafe { queue.ClearStoredMessages() };
}

/// The severity's name, as a report prints it.
pub(crate) const fn severity_name(severity: D3D12_MESSAGE_SEVERITY) -> &'static str {
    match severity {
        D3D12_MESSAGE_SEVERITY_CORRUPTION => "corruption",
        D3D12_MESSAGE_SEVERITY_ERROR => "error",
        D3D12_MESSAGE_SEVERITY_WARNING => "warning",
        D3D12_MESSAGE_SEVERITY_INFO => "info",
        _ => "message",
    }
}

/// A frame was presented: its stored messages were told as they came
/// (`crate::measure::debug_messages`), so a failure after this reports only
/// what it queued itself.
#[cfg(feature = "diagnostics")]
pub(crate) fn drop_debug_messages() {
    let guard = DEBUG_QUEUE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(Published(queue)) = guard.as_ref() {
        // SAFETY: the live device's own queue.
        unsafe { queue.ClearStoredMessages() };
    }
}

/// The backend's failure-detail source for a `STRICT STOP`
/// (`enginehook_contract::sink`): the debug layer's messages still queued, the
/// memory figures ([`crate::machine::memory::memory_watch`]), the run's late frames ([`crate::present::late`]) and, on a removed device, the GPU trail and the DRED report.
fn stop_detail(out: &mut String) {
    drain_debug_messages(out);
    #[cfg(feature = "diagnostics")]
    crate::measure::debug_messages::report(out);
    out.push_str(&crate::machine::memory::memory_watch::report());
    out.push('\n');
    crate::present::late::report(out);
    crate::removal::stop_lines(out);
    #[cfg(any(feature = "telemetry", feature = "diagnostics"))]
    out.push_str(&crate::measure::dred::report_once());
}

/// Called by [`crate::error`] at the moment a host call fails: with the debug
/// layer on, the messages the call queued are written right away, beside the
/// step and the `HRESULT`, before the error travels up to its stop. Without
/// the layer this is one uncontended lock and returns.
#[cold]
#[inline(never)]
pub(crate) fn note_host_failure(step: Step, code: windows::core::HRESULT) {
    let mut messages = String::new();
    drain_debug_messages(&mut messages);
    for message in messages.lines() {
        tracing::error!(
            step = step.name(),
            hr = %enginehook_contract::refusal::hresult(code.0),
            "host call failed: {message}"
        );
    }
}

/// Selects exactly one adapter, or names the request that had none.
///
/// The default and LUID requests select hardware only. Landing on a software
/// adapter is [`Error::NoAdapter`] with `default-software` or `luid-software`,
/// never a silent fallback to it.
fn select_adapter(
    factory: &IDXGIFactory6,
    request: AdapterRequest,
) -> Result<(IDXGIAdapter1, AdapterInfo)> {
    match request {
        AdapterRequest::Luid(wanted) => {
            // The enumeration ends with a failed index; that end is the named
            // answer, and every adapter before it is described from its own
            // LUID rather than from a position in the list.
            let mut index = 0u32;
            loop {
                let adapter: IDXGIAdapter1 = match hr(
                    Step::AdapterEnumeration,
                    unsafe { factory.EnumAdapters1(index) },
                ) {
                    std::result::Result::Ok(adapter) => adapter,
                    std::result::Result::Err(_) => return Err(Error::NoAdapter { kind: "luid" }),
                };
                let desc = describe(&adapter)?;
                if desc.luid == wanted {
                    if desc.software {
                        return Err(Error::NoAdapter {
                            kind: "luid-software",
                        });
                    }
                    return Ok((adapter, desc));
                }
                index += 1;
            }
        }
        AdapterRequest::Default => {
            let adapter: IDXGIAdapter1 = hr(Step::AdapterSelection, unsafe {
                factory.EnumAdapterByGpuPreference(0, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE)
            })
            .map_err(|_| Error::NoAdapter { kind: "default" })?;
            let desc = describe(&adapter)?;
            if desc.software {
                return Err(Error::NoAdapter {
                    kind: "default-software",
                });
            }
            Ok((adapter, desc))
        }
        AdapterRequest::Software => {
            let adapter: IDXGIAdapter1 =
                hr(Step::AdapterSelection, unsafe { factory.EnumWarpAdapter() })
                    .map_err(|_| Error::NoAdapter { kind: "software" })?;
            let desc = describe(&adapter)?;
            if !desc.software {
                return Err(Error::NoAdapter { kind: "software" });
            }
            Ok((adapter, desc))
        }
    }
}

/// The adapter [`open`] makes its device on for `request`, from DXGI alone: no
/// device is made.
pub(crate) fn chosen_adapter(request: AdapterRequest) -> Result<IDXGIAdapter1> {
    select_adapter(&open_factory()?, request).map(|(adapter, _)| adapter)
}

fn describe(adapter: &IDXGIAdapter1) -> Result<AdapterInfo> {
    // `GetDesc3` reports the LUID and the software flag; the 1-series adapter
    // answers it through the 4-series query.
    let adapter4: IDXGIAdapter4 = adapter.cast().map_err(|e| Error::Hr {
        step: Step::AdapterDescription,
        code: e.code(),
    })?;
    let desc = hr(Step::AdapterDescription, unsafe { adapter4.GetDesc3() })?;
    drop(adapter4);
    Ok(AdapterInfo {
        luid: luid_bits(desc.AdapterLuid),
        name: wide_to_string(&desc.Description),
        dedicated_video_memory: desc.DedicatedVideoMemory as u64,
        software: desc.Flags & DXGI_ADAPTER_FLAG3_SOFTWARE == DXGI_ADAPTER_FLAG3_SOFTWARE,
        vendor: desc.VendorId,
    })
}

fn wide_to_string(wide: &[u16]) -> String {
    let end = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
    String::from_utf16_lossy(&wide[..end])
}

/// The device's descriptor increment for a heap type with a slot.
///
/// The type is checked with [`slot_of`] before the host is asked, so a type
/// D3D12 does not define is refused by name instead of being handed to the
/// host as a raw number.
fn descriptor_increment(device: &ID3D12Device, heap_type: D3D12_DESCRIPTOR_HEAP_TYPE) -> Result<u32> {
    slot_of(heap_type)?;
    Ok(unsafe { device.GetDescriptorHandleIncrementSize(heap_type) })
}

/// Asks the device about one feature, filling `value` from its own answer.
///
/// `T` is bounded to `Copy` so no caller can hand the host a type whose bytes
/// behind its back (a `Vec`, a string) and let the host write into them. The
/// size is the host struct's own size.
fn feature_support<T: Copy>(
    step: Step,
    device: &ID3D12Device,
    feature: D3D12_FEATURE,
    value: &mut T,
) -> Result<()> {
    hr(step, unsafe {
        device.CheckFeatureSupport(feature, (value as *mut T).cast(), std::mem::size_of::<T>() as u32)
    })
}

/// The typed-casting requirement against the device's answer: a device that
/// cannot view a fully typed resource in another member of its cast set is
/// refused at open as `casting-fully-typed-format`, never left to remove
/// itself at the title's first UNORM view of an sRGB texture.
pub(crate) fn typed_casting(requirements: DeviceRequirements, supported: bool) -> Result<()> {
    if requirements.typed_format_casting && !supported {
        return Err(Error::Unsupported { step: Step::DeviceOptions, shape: "casting-fully-typed-format" });
    }
    Ok(())
}

/// The shader model the translated programs need: some pixel programs are 6.7.
/// A device below it is refused at open as
/// `shader-model-6.7`, never left to fail at the first such pipeline.
pub(crate) fn shader_model(highest: D3D_SHADER_MODEL) -> Result<()> {
    if highest.0 < D3D_SHADER_MODEL_6_7.0 {
        return Err(Error::Unsupported { step: Step::DeviceOptions, shape: "shader-model-6.7" });
    }
    Ok(())
}

fn read_device_info(device: &ID3D12Device, requirements: DeviceRequirements) -> Result<DeviceInfo> {
    let requested_levels = FEATURE_LEVELS;
    let mut levels = D3D12_FEATURE_DATA_FEATURE_LEVELS {
        NumFeatureLevels: requested_levels.len() as u32,
        pFeatureLevelsRequested: requested_levels.as_ptr(),
        MaxSupportedFeatureLevel: D3D_FEATURE_LEVEL(0),
    };
    feature_support(Step::FeatureLevel, device, D3D12_FEATURE_FEATURE_LEVELS, &mut levels)?;
    let feature_level = levels.MaxSupportedFeatureLevel;
    if feature_level.0 < requirements.feature_level.0 {
        return Err(Error::FeatureLevelBelow {
            required: feature_level_name(requirements.feature_level),
            reported: feature_level_name(feature_level),
        });
    }

    let mut options = D3D12_FEATURE_DATA_D3D12_OPTIONS::default();
    feature_support(Step::DeviceOptions, device, D3D12_FEATURE_D3D12_OPTIONS, &mut options)?;
    if requirements.resource_heap_tier2 && options.ResourceHeapTier.0 < D3D12_RESOURCE_HEAP_TIER_2.0 {
        return Err(Error::Unsupported {
            step: Step::DeviceOptions,
            shape: "resource-heap-tier-2",
        });
    }

    let mut options3 = D3D12_FEATURE_DATA_D3D12_OPTIONS3::default();
    feature_support(Step::DeviceOptions, device, D3D12_FEATURE_D3D12_OPTIONS3, &mut options3)?;
    typed_casting(requirements, options3.CastingFullyTypedFormatSupported.as_bool())?;

    // The host answers the lower of the asked model and its own highest.
    let mut model = D3D12_FEATURE_DATA_SHADER_MODEL { HighestShaderModel: D3D_SHADER_MODEL_6_7 };
    feature_support(Step::DeviceOptions, device, D3D12_FEATURE_SHADER_MODEL, &mut model)?;
    shader_model(model.HighestShaderModel)?;

    // The ray-tracing tier is a device fact like the heap tier: read once here
    // and carried by `DeviceInfo`. An acceleration-structure create answers
    // `raytracing-tier` from this value, never by asking the device again.
    let mut options5 = D3D12_FEATURE_DATA_D3D12_OPTIONS5::default();
    feature_support(
        Step::DeviceOptions,
        device,
        D3D12_FEATURE_D3D12_OPTIONS5,
        &mut options5,
    )?;

    // A runtime older than OPTIONS16 has no answer for it. Microsoft documents
    // only that E_INVALIDARG covers an unsupported data type/size; the
    // unsupported-feature answer is undocumented, so exactly two codes are
    // tolerated as "the runtime has no OPTIONS16": E_INVALIDARG and
    // DXGI_ERROR_UNSUPPORTED. Both mean the GPU-upload heap is not granted and
    // the fact is not invented.
    //
    // Every other HRESULT fails the open. E_FAIL is not folded in because it is
    // ambiguous, and the device-removal family (DXGI_ERROR_DEVICE_REMOVED /
    // HUNG / RESET) must never read as "absent": a removed device is a named
    // error, not a device without an upload heap.
    let mut options16 = D3D12_FEATURE_DATA_D3D12_OPTIONS16::default();
    let mut depth_bias_in_list = false;
    let heap_facts = match feature_support(
        Step::DeviceOptions,
        device,
        D3D12_FEATURE_D3D12_OPTIONS16,
        &mut options16,
    ) {
        Ok(()) => {
            depth_bias_in_list = options16.DynamicDepthBiasSupported.as_bool();
            HeapFacts { gpu_upload: options16.GPUUploadHeapSupported.as_bool(), tight_buffers: false }
        }
        Err(Error::Hr { code, .. })
            if code == windows::Win32::Foundation::E_INVALIDARG
                || code == DXGI_ERROR_UNSUPPORTED =>
        {
            HeapFacts { gpu_upload: false, tight_buffers: false }
        }
        Err(other) => return Err(other),
    };
    // Tight buffer placement: the same two codes mean a runtime older than
    // 1.618.1 (no such feature), i.e. not granted; anything else fails the open.
    let mut tight = crate::heap::FeatureDataTightAlignment::default();
    let heap_facts = match feature_support(Step::DeviceOptions, device, crate::heap::FEATURE_TIGHT_ALIGNMENT, &mut tight) {
        Ok(()) => HeapFacts { tight_buffers: tight.support_tier >= crate::heap::TIGHT_ALIGNMENT_TIER_1, ..heap_facts },
        Err(Error::Hr { code, .. })
            if code == E_INVALIDARG || code == DXGI_ERROR_UNSUPPORTED =>
        {
            heap_facts
        }
        Err(other) => return Err(other),
    };

    // The longest view heap this device makes. The same two codes mean a
    // runtime without OPTIONS19: no limit is known, and a heap past the real
    // one is refused by name at its create.
    let mut options19 = D3D12_FEATURE_DATA_D3D12_OPTIONS19::default();
    let max_views = match feature_support(Step::DeviceOptions, device, D3D12_FEATURE_D3D12_OPTIONS19, &mut options19) {
        Ok(()) => options19.MaxViewDescriptorHeapSize,
        Err(Error::Hr { code, .. }) if code == E_INVALIDARG || code == DXGI_ERROR_UNSUPPORTED => u32::MAX,
        Err(other) => return Err(other),
    };
    crate::gpu_build::set_device_views(max_views);

    // Every entry comes through `descriptor_increment`, the same checked
    // mapping a plan uses, so the table and the lookup cannot disagree.
    let descriptor_increments = [
        descriptor_increment(device, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)?,
        descriptor_increment(device, D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER)?,
        descriptor_increment(device, D3D12_DESCRIPTOR_HEAP_TYPE_RTV)?,
        descriptor_increment(device, D3D12_DESCRIPTOR_HEAP_TYPE_DSV)?,
    ];

    // One line per device open: the facts every later placement and
    // capability decision reads, so a run log names them without a debugger.
    tracing::info!(
        feature_level = feature_level.0,
        resource_heap_tier = options.ResourceHeapTier.0,
        typed_format_casting = options3.CastingFullyTypedFormatSupported.as_bool(),
        tiled_resources_tier = options.TiledResourcesTier.0,
        raytracing_tier = options5.RaytracingTier.0,
        max_gpu_va_bits = options.MaxGPUVirtualAddressBitsPerResource,
        gpu_upload_heap = heap_facts.gpu_upload,
        tight_buffers = heap_facts.tight_buffers,
        depth_bias_in_list,
        max_views,
        points_cut = options19.PointSamplingAddressesNeverRoundUp.as_bool(),
        "device facts"
    );

    Ok(DeviceInfo {
        feature_level,
        resource_heap_tier: options.ResourceHeapTier,
        tiled_resources_tier: options.TiledResourcesTier,
        raytracing_tier: options5.RaytracingTier,
        max_gpu_va_bits: options.MaxGPUVirtualAddressBitsPerResource,
        heap_facts,
        points_cut: options19.PointSamplingAddressesNeverRoundUp.as_bool(),
        depth_bias_in_list,
        descriptor_increments,
    })
}
