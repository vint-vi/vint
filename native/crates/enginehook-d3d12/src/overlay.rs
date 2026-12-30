// VINT, 2026-12-30. Preserve HDR10 through generation and compose to the active display.
// VINT, 2026-12-30. Map the native renderer to VINT's on-screen display.
//! The port's own overlay (status notices, the F9
//! performance panel, the F10 settings menu) drawn over the presented image:
//! finished pictures, each one quad that reads its pixels from a buffer.
//!
//! What shows comes from a source the adapter registers ([`set_source`]):
//! this crate knows no setting. With nothing showing, [`record`] is one
//! indirect call, one atomic load and one store per present and records
//! nothing. Every picture is drawn apart from the present, on a worker of
//! lower priority ([`hud`], [`panel`], [`menu`]); a present draws the last
//! finished ones in the same pass: the panel, the notices, then
//! the menu over them.
//!
//! Resources (made the first time something shows, on the present thread,
//! from the back buffer's own device): an RTV heap with one slot per back
//! buffer. The pictures' buffers and their one pipeline are the workers'
//! ([`panel::show`]).

use crate::measure::gpu_events::own;
use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Instant;

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP, ID3DBlob};
use windows::Win32::Graphics::Direct3D12::D3D_ROOT_SIGNATURE_VERSION_1_0;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BLEND, D3D12_BLEND_DESC, D3D12_BLEND_INV_SRC_ALPHA, D3D12_BLEND_ONE, D3D12_BLEND_OP_ADD,
    D3D12_COLOR_WRITE_ENABLE_ALL, D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_CULL_MODE_NONE, D3D12_DEPTH_STENCIL_DESC,
    D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAG_NONE, D3D12_DESCRIPTOR_HEAP_TYPE_RTV, D3D12_FILL_MODE_SOLID,
    D3D12_GRAPHICS_PIPELINE_STATE_DESC, D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE, D3D12_HEAP_TYPE_UPLOAD,
    D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE, D3D12_RASTERIZER_DESC, D3D12_RENDER_TARGET_BLEND_DESC,
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_STATE_GENERIC_READ,
    D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_ROOT_CONSTANTS, D3D12_ROOT_DESCRIPTOR,
    D3D12_ROOT_PARAMETER, D3D12_ROOT_PARAMETER_0, D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
    D3D12_ROOT_PARAMETER_TYPE_SRV, D3D12_ROOT_SIGNATURE_DESC, D3D12_ROOT_SIGNATURE_FLAG_NONE, D3D12_SHADER_BYTECODE,
    D3D12_SHADER_VISIBILITY_ALL, D3D12_SHADER_VISIBILITY_PIXEL,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR, D3D12_VIEWPORT, D3D12SerializeRootSignature, ID3D12DescriptorHeap,
    ID3D12Device, ID3D12GraphicsCommandList, ID3D12PipelineState, ID3D12Resource, ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};

use crate::error::{Error, Result, Step, hr};
use crate::present::transition;

mod blur;
pub mod hud;
pub mod menu;
mod motion;
pub mod panel;
#[cfg(test)]
mod tests;

/// Back buffers the overlay can draw into.
pub const MAX_IMAGES: u32 = 8;

/// What draws the overlay: whether anything shows (per present), and the
/// source of each picture.
#[derive(Clone, Copy)]
pub struct Source {
    pub visible: fn() -> bool,
    pub hud: hud::Source,
    pub panel: panel::Source,
    pub menu: menu::Source,
}

static SOURCE: OnceLock<Source> = OnceLock::new();

/// Registers the overlay's source (once, at boot). A second source is
/// refused by name.
pub fn set_source(source: Source) -> std::result::Result<(), &'static str> {
    SOURCE.set(source).map_err(|_| "overlay-source-twice")
}

fn refuse(shape: &'static str) -> Error {
    Error::Unsupported { step: Step::Present, shape }
}

// Set at settled frame boundaries. The ten-bit chain can carry either
// HDR10 or a tone-mapped SDR fallback without recreating the title.
static OUTPUT_PQ: AtomicBool = AtomicBool::new(false);

pub(crate) fn set_output_pq(pq: bool) {
    OUTPUT_PQ.store(pq, Ordering::Release);
}

fn output_pq() -> bool {
    OUTPUT_PQ.load(Ordering::Acquire)
}

pub(crate) fn hdr10_white(format: DXGI_FORMAT) -> Option<f32> {
    (format == windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R10G10B10A2_UNORM)
        .then(enginehook_contract::hdr::output)
        .flatten()
        .map(|screen| match crate::hdr::get().ui_white {
            0 => screen.white_nits,
            nits => nits as f32,
        })
}

struct Renderer {
    device: ID3D12Device,
    format: DXGI_FORMAT,
    rtv: ID3D12DescriptorHeap,
    rtv_step: u32,
    last: Option<Instant>,
    performance: motion::Motion,
    settings: motion::Motion,
    backgrounds: [[Option<blur::Scratch>; 3]; MAX_IMAGES as usize],
}

static BLUR: AtomicBool = AtomicBool::new(false);

/// VINT, 2026-12-30. Opt in at launch, for both real and generated frames.
pub fn set_blur(enabled: bool) {
    BLUR.store(enabled, Ordering::Relaxed);
}

// Keep submitting the last visible pictures until their exit finishes.
static ANIMATING: AtomicBool = AtomicBool::new(false);

/// A present showed nothing since the last frame time was taken: the next
/// shown frame has no time of its own (the gap is not one frame).
static HIDDEN: AtomicBool = AtomicBool::new(false);

static RENDERER: Mutex<Option<std::result::Result<Renderer, &'static str>>> = Mutex::new(None);

/// Draws the overlay into back buffer `image` (`target`, in `PRESENT`, of
/// `extent`) on `list`, after the compose or copy recorded its own work.
/// Nothing is recorded when nothing shows. The caller proved `image`'s last
/// list completed.
pub fn record(list: &ID3D12GraphicsCommandList, image: u32, target: &ID3D12Resource, extent: (u32, u32)) -> Result<()> {
    record_frame(list, image, target, extent, false)
}

/// Compose into another idle swap-chain image without counting it as a
/// rendered frame or advancing the title frame-time history.
pub fn record_generated(list: &ID3D12GraphicsCommandList, image: u32, target: &ID3D12Resource, extent: (u32, u32)) -> Result<()> {
    record_frame(list, image, target, extent, true)
}

thread_local! {
    /// Milliseconds without a title frame while this thread draws a loading
    /// frame ([`record_stalled`]); 0 otherwise. The source reads it inside
    /// `visible` / `paint`, on the same thread, under the lane's lock.
    static STALLED_MS: Cell<u32> = const { Cell::new(0) };
}

/// While a loading frame is drawn: how long the title has shown no frame
/// (`None` on a title frame). The source shows the stall from this.
pub fn stalled_ms() -> Option<u32> {
    match STALLED_MS.get() {
        0 => None,
        ms => Some(ms),
    }
}

/// [`record`] for a loading frame the lane presents while the title shows
/// none (`present::lane::stall`): the source sees [`stalled_ms`], and the
/// frame time (the FPS history) is left to the title's next frame, which
/// then reports the whole gap.
pub fn record_stalled(
    list: &ID3D12GraphicsCommandList,
    image: u32,
    target: &ID3D12Resource,
    extent: (u32, u32),
    quiet_ms: u32,
) -> Result<()> {
    STALLED_MS.set(quiet_ms.max(1));
    let answer = record_frame(list, image, target, extent, true);
    STALLED_MS.set(0);
    answer
}

fn record_frame(
    list: &ID3D12GraphicsCommandList,
    image: u32,
    target: &ID3D12Resource,
    extent: (u32, u32),
    stalled: bool,
) -> Result<()> {
    let Some(source) = SOURCE.get() else { return Ok(()) };
    if !(source.visible)() && !ANIMATING.load(Ordering::Relaxed) {
        HIDDEN.store(true, Ordering::Relaxed);
        return Ok(());
    }
    if image >= MAX_IMAGES {
        return Err(refuse("overlay-back-buffer"));
    }
    let mut slot = RENDERER.lock().unwrap_or_else(PoisonError::into_inner);
    // SAFETY: a live resource.
    let format = unsafe { target.GetDesc() }.Format;
    if slot.is_none() {
        *slot = Some(Renderer::create(target, format).map_err(shape_of));
    }
    let renderer = match slot.as_mut() {
        Some(Ok(renderer)) => renderer,
        Some(Err(shape)) => return Err(refuse(shape)),
        None => return Err(refuse("overlay-create")),
    };
    if renderer.format != format {
        return Err(refuse("overlay-format-changed"));
    }
    renderer.draw(list, image, target, extent, source, stalled)
}

fn shape_of(error: Error) -> &'static str {
    match error {
        Error::Unsupported { shape, .. } => shape,
        _ => "overlay-create",
    }
}

impl Renderer {
    fn create(target: &ID3D12Resource, format: DXGI_FORMAT) -> Result<Renderer> {
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: a live resource; the out slot is owned here.
        hr(Step::Present, unsafe { target.GetDevice(&mut device) })?;
        let device = device.ok_or_else(|| refuse("overlay-device"))?;
        let desc = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
            NumDescriptors: MAX_IMAGES,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
            NodeMask: 0,
        };
        // SAFETY: a live device and a complete description.
        let rtv: ID3D12DescriptorHeap = hr(Step::DescriptorHeap, unsafe { device.CreateDescriptorHeap(&desc) })?;
        crate::machine::memory::shared_ledger::descriptors(&device, &rtv, desc.Type, desc.NumDescriptors, false);
        // SAFETY: a live device.
        let rtv_step = unsafe { device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV) };
        Ok(Renderer { device, format, rtv, rtv_step, last: None, performance: Default::default(), settings: Default::default(), backgrounds: Default::default() })
    }

    fn draw(
        &mut self,
        list: &ID3D12GraphicsCommandList,
        image: u32,
        target: &ID3D12Resource,
        extent: (u32, u32),
        source: &Source,
        stalled: bool,
    ) -> Result<()> {
        let frame_ms = if stalled {
            None
        } else {
            let now = Instant::now();
            let hidden = HIDDEN.swap(false, Ordering::Relaxed);
            let ms = self.last.filter(|_| !hidden).map(|last| now.duration_since(last).as_secs_f32() * 1000.0);
            self.last = Some(now);
            ms
        };
        // The silence of a loading frame counts as something to show.
        let stalled_ms = STALLED_MS.get();
        let hud = if stalled_ms != 0 || (source.hud.shown)() {
            hud::present(&source.hud, (&self.device, self.format), image, extent, stalled_ms)
        } else {
            None
        };
        let opening = (source.menu.opening)();
        let watching = opening == 0 && (source.panel.shown)();
        let panel = if watching {
            panel::present(&source.panel, (&self.device, self.format), image, extent, frame_ms)
        } else {
            None
        };
        let menu = match opening {
            0 => None,
            opening => menu::present(&source.menu, opening, (&self.device, self.format), image, extent),
        };
        let now = Instant::now();
        // F10 exclusively owns the screen. Suppress any outgoing F9 picture.
        if opening != 0 {
            self.performance = Default::default();
        }
        let panel = self.performance.frame(now, &panel::FRONT, image, watching, panel);
        let menu = self.settings.frame(now, &menu::FRONT, image, opening != 0, menu);
        ANIMATING.store(self.performance.visible() || self.settings.visible(), Ordering::Relaxed);
        if (hud.is_none() && panel.is_none() && menu.is_none()) || extent.0 == 0 || extent.1 == 0 {
            return Ok(());
        }
        // SAFETY: a live heap.
        let start = unsafe { self.rtv.GetCPUDescriptorHandleForHeapStart() };
        let rtv = D3D12_CPU_DESCRIPTOR_HANDLE { ptr: start.ptr + (image * self.rtv_step) as usize };
        // SAFETY: a live back buffer and a slot inside the heap (the slot of
        // this image, whose last list completed).
        unsafe { self.device.CreateRenderTargetView(target, None, rtv) };
        let inv = [2.0f32 / extent.0 as f32, 2.0f32 / extent.1 as f32];
        let open = [transition(target, D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_RENDER_TARGET)];
        let close = [transition(target, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_PRESENT)];
        let _event = own::scope(list, &own::OVERLAY);
        // SAFETY: a recording list; every object is live for the call and the
        // barriers borrow the target without a reference (`transition`).
        unsafe {
            list.ResourceBarrier(&open);
            list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
            list.RSSetViewports(&[D3D12_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: extent.0 as f32,
                Height: extent.1 as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            }]);
            list.RSSetScissorRects(&[RECT { left: 0, top: 0, right: extent.0 as i32, bottom: extent.1 as i32 }]);
            let layers = [(&panel::FRONT, panel), (&hud::FRONT, hud.map(|slot| (slot, [1., 0.]))), (&menu::FRONT, menu)];
            for ((front, picture), scratch) in layers.into_iter().zip(&mut self.backgrounds[image as usize]) {
                let Some((slot, motion)) = picture else { continue };
                let bg = if BLUR.load(Ordering::Relaxed) {
                    blur::capture(scratch, &self.device, list, target, extent, front.bounds(slot))?
                } else {
                    blur::View::default()
                };
                list.OMSetRenderTargets(1, Some(&rtv), false, None);
                front.draw(list, slot, inv, bg, motion);
                if bg.pitch != 0 {
                    list.OMSetRenderTargets(0, None, false, None);
                }
            }
            list.ResourceBarrier(&close);
        }
        Ok(())
    }
}

/// A CPU-written buffer in `heap` memory, mapped for its life.
fn mapped_buffer(device: &ID3D12Device, heap: D3D12_HEAP_TYPE, bytes: u64) -> Result<(ID3D12Resource, *mut u8)> {
    let heap = D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_UNKNOWN,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut out: Option<ID3D12Resource> = None;
    // SAFETY: complete descriptions; the out slot is owned here.
    hr(Step::CommittedResource, unsafe {
        device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_GENERIC_READ, None, &mut out)
    })?;
    let buffer = out.ok_or_else(|| refuse("overlay-upload"))?;
    #[cfg(feature = "diagnostics")]
    crate::measure::debug_name::set(&buffer, format_args!("overlay buffer heap={} bytes={bytes}", heap.Type.0));
    if heap.Type == D3D12_HEAP_TYPE_UPLOAD {
        crate::machine::memory::shared_ledger::object(crate::machine::memory::shared_ledger::Item::OtherUpload, &buffer, bytes);
    }
    let mut mapped: *mut core::ffi::c_void = std::ptr::null_mut();
    // SAFETY: a live CPU-written buffer; it stays mapped for its life.
    hr(Step::Map, unsafe { buffer.Map(0, None, Some(&mut mapped)) })?;
    if mapped.is_null() {
        return Err(refuse("overlay-map"));
    }
    Ok((buffer, mapped.cast()))
}

/// Eight root constants and two pixel SRVs, background at t0 and picture at t1.
fn root_signature(device: &ID3D12Device) -> Result<ID3D12RootSignature> {
    let srv = |register, visibility| D3D12_ROOT_PARAMETER {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_SRV,
        Anonymous: D3D12_ROOT_PARAMETER_0 { Descriptor: D3D12_ROOT_DESCRIPTOR { ShaderRegister: register, RegisterSpace: 0 } },
        ShaderVisibility: visibility,
    };
    let parameters = [
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 0, RegisterSpace: 0, Num32BitValues: 10 },
            },
            // The vertex stage places the quad, the HDR10 pixel stage reads the white.
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
        srv(0, D3D12_SHADER_VISIBILITY_PIXEL),
        srv(1, D3D12_SHADER_VISIBILITY_PIXEL),
    ];
    let desc = D3D12_ROOT_SIGNATURE_DESC {
        NumParameters: parameters.len() as u32,
        pParameters: parameters.as_ptr(),
        NumStaticSamplers: 0,
        pStaticSamplers: std::ptr::null(),
        Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
    };
    let mut blob: Option<ID3DBlob> = None;
    // SAFETY: `desc` and the arrays it names live for the call.
    unsafe { D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1_0, &mut blob, None) }
        .map_err(|_| refuse("overlay-root-signature"))?;
    let blob = blob.ok_or_else(|| refuse("overlay-root-signature"))?;
    // SAFETY: the blob is alive for the borrow.
    let bytes = unsafe { std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize()) };
    // SAFETY: a live device and a serialized root signature.
    hr(Step::RootSignature, unsafe { device.CreateRootSignature(0, bytes) })
}

fn pipeline(
    device: &ID3D12Device,
    root: &ID3D12RootSignature,
    vertex: &[u8],
    pixel: &[u8],
    format: DXGI_FORMAT,
    source: D3D12_BLEND,
) -> Result<ID3D12PipelineState> {
    let mut blend = D3D12_BLEND_DESC::default();
    blend.RenderTarget[0] = D3D12_RENDER_TARGET_BLEND_DESC {
        BlendEnable: true.into(),
        SrcBlend: source,
        DestBlend: D3D12_BLEND_INV_SRC_ALPHA,
        BlendOp: D3D12_BLEND_OP_ADD,
        SrcBlendAlpha: D3D12_BLEND_ONE,
        DestBlendAlpha: D3D12_BLEND_INV_SRC_ALPHA,
        BlendOpAlpha: D3D12_BLEND_OP_ADD,
        RenderTargetWriteMask: D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8,
        ..Default::default()
    };
    let mut desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
        // SAFETY: a borrowed interface pointer in a `ManuallyDrop` slot; the
        // description does not own it and `root` outlives the call.
        pRootSignature: unsafe { std::mem::transmute_copy(root) },
        VS: D3D12_SHADER_BYTECODE { pShaderBytecode: vertex.as_ptr().cast(), BytecodeLength: vertex.len() },
        PS: D3D12_SHADER_BYTECODE { pShaderBytecode: pixel.as_ptr().cast(), BytecodeLength: pixel.len() },
        BlendState: blend,
        SampleMask: u32::MAX,
        RasterizerState: D3D12_RASTERIZER_DESC {
            FillMode: D3D12_FILL_MODE_SOLID,
            CullMode: D3D12_CULL_MODE_NONE,
            DepthClipEnable: true.into(),
            ..Default::default()
        },
        DepthStencilState: D3D12_DEPTH_STENCIL_DESC::default(),
        PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
        NumRenderTargets: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        ..Default::default()
    };
    desc.RTVFormats[0] = format;
    // SAFETY: a live device; every pointer in `desc` is borrowed for the call.
    let pso = hr(Step::Pipeline, unsafe { device.CreateGraphicsPipelineState(&desc) });
    // The description borrowed `root` without a reference: forget the slot.
    std::mem::forget(desc.pRootSignature);
    pso
}
