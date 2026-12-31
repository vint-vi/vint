// VINT, 2026-12-30. Preserve HDR10 through generation and compose to the active display.
//! The two-plane present: the console display planes as one draw into the
//! back buffer.
//!
//! The title presents two planes on its default SDR path: plane 0 is the
//! game's display target (e.g. 2560x1440 behind the RAGE upscaler), plane 1
//! the UI plane (created at the output size). Both are placed on the whole
//! output (`pDestPlacementBase` = `{0, 0, 1, 1}`) with the default scale
//! filter. The console display hardware scaled plane 0 to the output and
//! blended plane 1 over it with premultiplied alpha.
//!
//! The PC equivalent is one triangle over the picture's rectangle of the back
//! buffer, whose extent is the window's client size (the title's native
//! 2560x1440); a window of another shape leaves black bars beside the picture
//! ([`enginehook_contract::picture`]): the
//! pixel shader samples both planes at the pixel's normalised position with a
//! bilinear clamp sampler, so each plane is scaled to the back buffer (a plane
//! of the back buffer's size lands texel for texel, the 4K UI plane is
//! downsampled to 2/3), and writes `ui.rgb + base.rgb * (1 - ui.a)`, alpha 1.
//! Filtering premultiplied texels is exact for the blend. One pass, each plane
//! read once, the back buffer written once; no intermediate target and no
//! output-merger blend. A present with plane 0 alone of another size uses the
//! same draw with the base-only pixel stage.
//!
//! Text sharpness: at exactly 2/3 the bilinear footprint (2x2 texels) is
//! narrower than the 1.5-texel pixel footprint, so thin UI strokes alias
//! slightly. A 3x3-tap area filter in the same pixel stage is the upgrade if
//! the UI looks rough; it costs a few more samples, no pass or allocation.
//!
//! [`Composer`] owns the root signature, the PSO, one RTV per chain image and
//! two SRVs per chain image, all created once per lane; a present writes its
//! image's two SRVs (the planes rotate over the engine's N display targets)
//! after the lane proved that image's last list completed, and records the
//! draw on the lane's own list. Nothing is allocated per present.
//!
//! The HDR10 path reads a PQ BT.2020 scene through R10G10B10A2_UNORM.
//! Both generated and original pictures use the same output transform.
//! An optional exposure offset scales the linear scene before display mapping
//! and blending. Only two-plane game frames have an isolated scene.
//! SDR planes are viewed as `R8G8B8A8_UNORM` (a `TYPELESS` plane is
//! cast to it); an sRGB plane would need the encode in the shader and is
//! `present-compose-srgb-unported` (display mode 3, not the default).

use crate::measure::gpu_events::own;
use enginehook_contract::picture::{Bar, Picture};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::{ID3DBlob, D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST};
use windows::Win32::Graphics::Direct3D12::{
    D3D12SerializeRootSignature, ID3D12DescriptorHeap, ID3D12Device, ID3D12GraphicsCommandList,
    ID3D12PipelineState, ID3D12Resource, ID3D12RootSignature, D3D12_BLEND_DESC,
    D3D12_COLOR_WRITE_ENABLE_ALL, D3D12_COMPARISON_FUNC_NEVER, D3D12_CPU_DESCRIPTOR_HANDLE,
    D3D12_CULL_MODE_NONE, D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING, D3D12_DEPTH_STENCIL_DESC,
    D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
    D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
    D3D12_DESCRIPTOR_HEAP_TYPE_RTV, D3D12_DESCRIPTOR_RANGE, D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
    D3D12_FILL_MODE_SOLID, D3D12_FILTER_MIN_MAG_MIP_LINEAR, D3D12_GPU_DESCRIPTOR_HANDLE,
    D3D12_GRAPHICS_PIPELINE_STATE_DESC, D3D12_RASTERIZER_DESC, D3D12_RENDER_TARGET_BLEND_DESC,
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_STATE_PRESENT,
    D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_ROOT_CONSTANTS, D3D12_ROOT_DESCRIPTOR_TABLE,
    D3D12_ROOT_PARAMETER, D3D12_ROOT_PARAMETER_0, D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
    D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE, D3D12_ROOT_SIGNATURE_DESC, D3D12_ROOT_SIGNATURE_FLAG_NONE, D3D12_SHADER_BYTECODE,
    D3D12_SHADER_RESOURCE_VIEW_DESC, D3D12_SHADER_RESOURCE_VIEW_DESC_0,
    D3D12_SHADER_VISIBILITY_PIXEL, D3D12_SRV_DIMENSION_TEXTURE2D,
    D3D12_STATIC_BORDER_COLOR_TRANSPARENT_BLACK, D3D12_STATIC_SAMPLER_DESC, D3D12_TEX2D_SRV,
    D3D12_TEXTURE_ADDRESS_MODE_CLAMP, D3D12_VIEWPORT, D3D_ROOT_SIGNATURE_VERSION_1_0,
    D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_R10G10B10A2_TYPELESS, DXGI_FORMAT_R10G10B10A2_UNORM, DXGI_FORMAT_R8G8B8A8_TYPELESS,
    DXGI_FORMAT_R8G8B8A8_UNORM,
    DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, DXGI_SAMPLE_DESC,
};

use super::transition;
use crate::error::{hr, Error, Result, Step};

mod colour;
pub use colour::*;

/// The stages of `shaders/compose.hlsl`, compiled by the build: the triangle, both
/// planes, plane 0 alone, both planes of an HDR10 output.
static VERTEX: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/compose_vertex.dxil"));
static PLANES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/compose_planes.dxil"));
static BASE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/compose_base.dxil"));
static BASE_HDR10: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/compose_hdr10_base.dxil"));
static PLANES_HDR10: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/compose_hdr10.dxil"));
static EXPOSED: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/compose_exposed.dxil"));
static EXPOSED_HDR10: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/compose_hdr10_exposed.dxil"));

/// Read the launcher's EV once at lane creation. Invalid, out-of-range and
/// neutral values all keep the original root signature and pixel stages.
fn exposure_gain(value: Option<&str>) -> Option<f32> {
    let ev = value?.trim().parse::<f32>().ok()?;
    // The slider covers one stop. Advanced overrides match Standard's wider range.
    if !(-2.0..=2.0).contains(&ev) {
        return None;
    }
    let gain = ev.exp2();
    (gain != 1.0).then_some(gain)
}

struct Exposure {
    pso: ID3D12PipelineState,
    gain: f32,
}

fn refuse(shape: &'static str) -> Error {
    Error::Unsupported { step: Step::Present, shape }
}

/// The view format a plane is sampled through: `R8G8B8A8_UNORM` for the UNORM
/// and TYPELESS display targets; sRGB is `present-compose-srgb-unported`, any
/// other format `present-plane-shape` (the lane's source check names HDR
/// formats first).
pub fn plane_view_format(format: DXGI_FORMAT) -> Result<DXGI_FORMAT> {
    match format {
        DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_R8G8B8A8_TYPELESS => Ok(DXGI_FORMAT_R8G8B8A8_UNORM),
        // The HDR10 display target: its PQ codes are sampled as they are.
        DXGI_FORMAT_R10G10B10A2_UNORM | DXGI_FORMAT_R10G10B10A2_TYPELESS => Ok(DXGI_FORMAT_R10G10B10A2_UNORM),
        DXGI_FORMAT_R8G8B8A8_UNORM_SRGB => Err(refuse("present-compose-srgb-unported")),
        _ => Err(refuse("present-plane-shape")),
    }
}

/// One plane of a composed present: its resource and the description the
/// lane already read. A plane is a title texture in the enhanced layout
/// `COMMON` at `PresentX` (the title's last barrier names its layout 31,
/// `barrier_groups`), which a direct list samples with no barrier: the
/// title's writes are complete and visible at the boundary of the
/// `ExecuteCommandLists` that ran them. No legacy barrier touches it.
#[derive(Clone, Copy)]
pub struct ComposePlane<'a> {
    pub resource: &'a ID3D12Resource,
    pub desc: &'a D3D12_RESOURCE_DESC,
}

/// The compose's host objects, created once per lane (module doc).
pub struct Composer {
    device: ID3D12Device,
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
    /// The plane-0-only stage (one plane of another size).
    pso_base: ID3D12PipelineState,
    exposure: Option<Exposure>,
    expose_frame: bool,
    /// SDR white of an HDR10 output, in nits, for the HDR10 stage.
    hdr10_white: Option<f32>,
    /// Frozen for a title frame, including both flips of a generated pair.
    transform: Option<[u32; crate::hdr::WORDS]>,
    /// Owned for the handles below; bound through `heaps`.
    _srv: ID3D12DescriptorHeap,
    /// The bound heap array, built once (no per-present reference churn).
    heaps: [Option<ID3D12DescriptorHeap>; 1],
    _rtv: ID3D12DescriptorHeap,
    /// The heaps' start handles, read once (no host call per present).
    rtv_start: usize,
    srv_cpu_start: usize,
    srv_gpu_start: u64,
    srv_step: u32,
    rtv_step: u32,
    images: u32,
}

// SAFETY: D3D12 objects are free-threaded; the lane uses the composer only
// under its state lock.
unsafe impl Send for Composer {}
// SAFETY: as above.
unsafe impl Sync for Composer {}

impl Composer {
    /// Creates the root
    /// signature, the PSO for `format` render targets and the descriptor heaps
    /// for `images` targets.
    pub fn create(device: &ID3D12Device, format: DXGI_FORMAT, images: u32) -> Result<Self> {
        Self::create_for(device, format, images, None)
    }

    /// [`Composer::create`] for the run's output: with `hdr10_white` (the
    /// screen's SDR white in nits) both stages map the scene before
    /// blending any UI. Zero exposure keeps the original stage pair.
    pub fn create_for(device: &ID3D12Device, format: DXGI_FORMAT, images: u32, hdr10_white: Option<f32>) -> Result<Self> {
        let gain = exposure_gain(std::env::var("VINT_EXPOSURE").ok().as_deref());
        Self::with_exposure(device, format, images, hdr10_white, gain)
    }

    fn with_exposure(
        device: &ID3D12Device,
        format: DXGI_FORMAT,
        images: u32,
        hdr10_white: Option<f32>,
        gain: Option<f32>,
    ) -> Result<Self> {
        if images == 0 {
            return Err(refuse("present-compose-images"));
        }
        let root = root_signature(device, gain.is_some())?;
        let two_planes = if hdr10_white.is_some() { PLANES_HDR10 } else { PLANES };
        let pso = pipeline(device, &root, VERTEX, two_planes, format)?;
        let exposure = if let Some(gain) = gain {
            let shader = if hdr10_white.is_some() { EXPOSED_HDR10 } else { EXPOSED };
            Some(Exposure { pso: pipeline(device, &root, VERTEX, shader, format)?, gain })
        } else {
            None
        };
        let one_plane = if hdr10_white.is_some() { BASE_HDR10 } else { BASE };
        let pso_base = pipeline(device, &root, VERTEX, one_plane, format)?;
        let srv = heap(device, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, images * 2, true)?;
        let rtv = heap(device, D3D12_DESCRIPTOR_HEAP_TYPE_RTV, images, false)?;
        // SAFETY: a live device.
        let (srv_step, rtv_step) = unsafe {
            (
                device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV),
                device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_RTV),
            )
        };
        // SAFETY: live heaps; the SRV heap is shader-visible. A heap's start
        // handles are fixed for its life.
        let (rtv_start, srv_cpu_start, srv_gpu_start) = unsafe {
            (
                rtv.GetCPUDescriptorHandleForHeapStart().ptr,
                srv.GetCPUDescriptorHandleForHeapStart().ptr,
                srv.GetGPUDescriptorHandleForHeapStart().ptr,
            )
        };
        Ok(Composer {
            device: device.clone(),
            root,
            pso,
            pso_base,
            exposure,
            expose_frame: false,
            hdr10_white,
            transform: hdr10_white.map(|white| crate::hdr::constants(white, true, true)),
            heaps: [Some(srv.clone())],
            _srv: srv,
            _rtv: rtv,
            rtv_start,
            srv_cpu_start,
            srv_gpu_start,
            srv_step,
            rtv_step,
            images,
        })
    }

    /// The title can submit an SDR loading plane on an HDR run. The
    /// destination can also change while the title keeps rendering PQ.
    pub(super) fn colours(&mut self, input_pq: bool, output_pq: bool) {
        self.transform = self.hdr10_white.map(|white| crate::hdr::constants(white, input_pq, output_pq));
    }

    /// Freeze once per title frame, before any generated flip. A temporary
    /// SDR picture on an HDR run is a loading or menu image. A single plane
    /// can contain a baked-in HUD, so it always keeps the base-only stage.
    pub(super) fn begin_frame(&mut self, input: HostColour, gameplay: bool) {
        self.expose_frame = gameplay && (self.hdr10_white.is_none() || input == HostColour::Hdr10);
    }

    pub(super) fn rtv_at(&self, image: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        D3D12_CPU_DESCRIPTOR_HANDLE { ptr: self.rtv_start + (image * self.rtv_step) as usize }
    }

    fn srv_at(&self, slot: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
        D3D12_CPU_DESCRIPTOR_HANDLE { ptr: self.srv_cpu_start + (slot * self.srv_step) as usize }
    }

    fn srv_table(&self, image: u32) -> D3D12_GPU_DESCRIPTOR_HANDLE {
        D3D12_GPU_DESCRIPTOR_HANDLE { ptr: self.srv_gpu_start + u64::from(image * 2 * self.srv_step) }
    }

    /// Writes target `image`'s RTV (at chain creation and every resize; the
    /// caller proved no queued list uses the old view).
    pub fn write_target(&self, image: u32, target: &ID3D12Resource) -> Result<()> {
        if image >= self.images {
            return Err(refuse("present-back-buffer"));
        }
        // SAFETY: a live resource and a slot inside the RTV heap; a null
        // description is the resource's own format.
        unsafe { self.device.CreateRenderTargetView(target, None, self.rtv_at(image)) };
        Ok(())
    }

    /// Records the compose of `base` and `overlay` (or `base` alone, scaled)
    /// into `target` (chain image `image`, in `PRESENT`, of `extent`) on
    /// `list`: the target into `RENDER_TARGET`, black on what `picture` leaves
    /// free of it (an image's old content is not kept: `FLIP_DISCARD`), the
    /// one-triangle draw over `picture` that samples the planes in their
    /// `COMMON` layout ([`ComposePlane`]), the target back. The caller proved the
    /// image's last list completed (its SRV slots are free) and resets/closes
    /// the list.
    pub fn record(
        &self,
        list: &ID3D12GraphicsCommandList,
        image: u32,
        target: &ID3D12Resource,
        extent: (u32, u32),
        picture: Picture,
        base: ComposePlane<'_>,
        overlay: Option<ComposePlane<'_>>,
    ) -> Result<()> {
        if image >= self.images {
            return Err(refuse("present-back-buffer"));
        }
        let base_view = plane_view_format(base.desc.Format)?;
        let overlay_view = match overlay {
            Some(plane) => Some(plane_view_format(plane.desc.Format)?),
            None => None,
        };
        write_srv(&self.device, base.resource, base_view, self.srv_at(image * 2));
        if let (Some(plane), Some(view)) = (overlay, overlay_view) {
            write_srv(&self.device, plane.resource, view, self.srv_at(image * 2 + 1));
        }
        let open = [transition(target, D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_RENDER_TARGET)];
        let close = [transition(target, D3D12_RESOURCE_STATE_RENDER_TARGET, D3D12_RESOURCE_STATE_PRESENT)];
        let exposed = self.exposure.as_ref().filter(|_| self.expose_frame && overlay.is_some());
        let pso = match (overlay, exposed) {
            (None, _) => &self.pso_base,
            (_, Some(scene)) => &scene.pso,
            _ => &self.pso,
        };
        let rtv = self.rtv_at(image);
        let rect = |(left, top, right, bottom): Bar| RECT {
            left: left as i32,
            top: top as i32,
            right: right as i32,
            bottom: bottom as i32,
        };
        let _event = own::scope(list, &own::COMPOSE);
        // SAFETY: a recording list; every resource is live for the call and
        // the barriers borrow them without references (`transition`).
        unsafe {
            list.ResourceBarrier(&open);
            if !picture.fills(extent) {
                enginehook_telemetry::count!(enginehook_telemetry::zeroed::OUR_BARS);
                list.ClearRenderTargetView(rtv, &[0.0, 0.0, 0.0, 1.0], Some(&picture.bars(extent).map(rect)));
            }
            list.SetDescriptorHeaps(&self.heaps);
            list.SetGraphicsRootSignature(&self.root);
            list.SetPipelineState(pso);
            list.SetGraphicsRootDescriptorTable(0, self.srv_table(image));
            if let Some(words) = &self.transform {
                list.SetGraphicsRoot32BitConstants(1, crate::hdr::WORDS as u32, words.as_ptr().cast(), 0);
            }
            if let Some(scene) = exposed {
                list.SetGraphicsRoot32BitConstant(2, scene.gain.to_bits(), 0);
            }
            list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            list.RSSetViewports(&[D3D12_VIEWPORT {
                TopLeftX: picture.left as f32,
                TopLeftY: picture.top as f32,
                Width: picture.width as f32,
                Height: picture.height as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            }]);
            list.RSSetScissorRects(&[rect((
                picture.left,
                picture.top,
                picture.left + picture.width,
                picture.top + picture.height,
            ))]);
            list.OMSetRenderTargets(1, Some(&rtv), false, None);
            list.DrawInstanced(3, 1, 0, 0);
            list.ResourceBarrier(&close);
        }
        Ok(())
    }
}

pub(super) fn heap(
    device: &ID3D12Device,
    kind: windows::Win32::Graphics::Direct3D12::D3D12_DESCRIPTOR_HEAP_TYPE,
    count: u32,
    visible: bool,
) -> Result<ID3D12DescriptorHeap> {
    let desc = D3D12_DESCRIPTOR_HEAP_DESC {
        Type: kind,
        NumDescriptors: count,
        Flags: if visible { D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE } else { D3D12_DESCRIPTOR_HEAP_FLAG_NONE },
        NodeMask: 0,
    };
    // SAFETY: a live device and a complete description.
    let heap: ID3D12DescriptorHeap = hr(Step::DescriptorHeap, unsafe { device.CreateDescriptorHeap(&desc) })?;
    crate::machine::memory::shared_ledger::descriptors(device, &heap, kind, count, visible);
    Ok(heap)
}

pub(super) fn write_srv(
    device: &ID3D12Device,
    resource: &ID3D12Resource,
    format: DXGI_FORMAT,
    at: D3D12_CPU_DESCRIPTOR_HANDLE,
) {
    let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: format,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV { MostDetailedMip: 0, MipLevels: 1, PlaneSlice: 0, ResourceMinLODClamp: 0.0 },
        },
    };
    // SAFETY: a live texture, a slot inside the SRV heap, a complete stack
    // description.
    unsafe { device.CreateShaderResourceView(resource, Some(&desc), at) };
}

/// One SRV table `t0..t1` and a static linear clamp sampler `s0`, pixel stage.
fn root_signature(device: &ID3D12Device, exposure: bool) -> Result<ID3D12RootSignature> {
    let ranges = [D3D12_DESCRIPTOR_RANGE {
        RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
        NumDescriptors: 2,
        BaseShaderRegister: 0,
        RegisterSpace: 0,
        OffsetInDescriptorsFromTableStart: 0,
    }];
    let parameters = [
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                    NumDescriptorRanges: ranges.len() as u32,
                    pDescriptorRanges: ranges.as_ptr(),
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
        },
        // VINT HDR settings and input/output encodings, for the HDR10 stages.
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 0, RegisterSpace: 0, Num32BitValues: crate::hdr::WORDS as u32 },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
        },
        // Optional scene gain, b1 in the exposed two-plane stage only.
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 1, RegisterSpace: 0, Num32BitValues: 1 },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
        },
    ];
    let sampler = D3D12_STATIC_SAMPLER_DESC {
        Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
        AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        MipLODBias: 0.0,
        MaxAnisotropy: 1,
        ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
        BorderColor: D3D12_STATIC_BORDER_COLOR_TRANSPARENT_BLACK,
        MinLOD: 0.0,
        MaxLOD: f32::MAX,
        ShaderRegister: 0,
        RegisterSpace: 0,
        ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
    };
    let desc = D3D12_ROOT_SIGNATURE_DESC {
        NumParameters: if exposure { 3 } else { 2 },
        pParameters: parameters.as_ptr(),
        NumStaticSamplers: 1,
        pStaticSamplers: &sampler,
        Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
    };
    let mut blob: Option<ID3DBlob> = None;
    // SAFETY: `desc` and the arrays it names live for the call.
    unsafe { D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1_0, &mut blob, None) }
        .map_err(|_| refuse("compose-root-signature"))?;
    let blob = blob.ok_or_else(|| refuse("compose-root-signature"))?;
    // SAFETY: the blob is alive for the borrow.
    let bytes = unsafe {
        std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize())
    };
    // SAFETY: a live device and a serialized root signature.
    hr(Step::RootSignature, unsafe { device.CreateRootSignature(0, bytes) })
}

pub(super) fn pipeline(
    device: &ID3D12Device,
    root: &ID3D12RootSignature,
    vertex: &[u8],
    pixel: &[u8],
    format: DXGI_FORMAT,
) -> Result<ID3D12PipelineState> {
    let mut blend = D3D12_BLEND_DESC::default();
    blend.RenderTarget[0] = D3D12_RENDER_TARGET_BLEND_DESC {
        RenderTargetWriteMask: D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8,
        ..Default::default()
    };
    let mut desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
        // SAFETY: a borrowed interface pointer in a `ManuallyDrop` slot; the
        // description does not own it and `root` outlives the call.
        pRootSignature: unsafe { std::mem::transmute_copy(root) },
        VS: D3D12_SHADER_BYTECODE {
            pShaderBytecode: vertex.as_ptr().cast(),
            BytecodeLength: vertex.len(),
        },
        PS: D3D12_SHADER_BYTECODE {
            pShaderBytecode: pixel.as_ptr().cast(),
            BytecodeLength: pixel.len(),
        },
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

/// Whether `desc` is a plane the compose can sample: a whole 2D single-mip
/// single-sample texture.
pub fn plane_shape(desc: &D3D12_RESOURCE_DESC) -> bool {
    desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
        && desc.DepthOrArraySize == 1
        && desc.MipLevels == 1
        && desc.SampleDesc.Count == 1
        && desc.Width != 0
        && desc.Height != 0
}

#[cfg(test)]
mod tests;
