//! The display planes of a present, drawn into the window's back buffer.
//!
//! The title hands the display one or two planes with each present
//! (`frame_end`): its back buffer, and, where its video settings ask for a
//! user interface of its own size (its Series S preset does), a second
//! back buffer that its HUD phase draws the whole interface into: start
//! screen, menus, map, HUD (`pass_rphase_hud_postfx_q`; with one plane it
//! draws the interface into a target of its own and lays that over its
//! back buffer itself). Each plane covers the whole screen (the placement
//! it passes is the constant 0, 0, 1, 1) whatever its size, and the
//! console's display lays them over each other.
//!
//! Here the window's back buffer is the screen: every plane is drawn over
//! all of it, stretched if it is of another size, in the order the title
//! gives them, the first as it is and each later one blended over what is
//! there by its alpha. The blend takes the plane's colours as already
//! weighted by its alpha (one, one minus alpha): that is what blending
//! interface elements into a cleared target leaves in it.
//!
//! Not read in the title: the blend its own one-plane path uses for the
//! same picture, and the order under an HDR output mode, where `frame_end`
//! gives the interface first (the layer reports no such mode).

use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

/// Live exposure offset in EV (`VINT_EXPOSURE`, -2.0 to +2.0, 0.0 = off), stored as f32 bits.
static EXPOSURE_EV: AtomicU32 = AtomicU32::new(0);

/// Sets the live exposure offset in EV (clamped to `-2.0..=2.0`, 0.0 = off).
pub fn ask_exposure(ev: f64) {
    let clamped = if ev.is_finite() {
        (ev as f32).clamp(-2.0, 2.0)
    } else {
        0.0
    };
    EXPOSURE_EV.store(clamped.to_bits(), Ordering::Relaxed);
}

/// Current exposure offset in EV.
pub fn exposure_ev() -> f32 {
    f32::from_bits(EXPOSURE_EV.load(Ordering::Relaxed))
}

/// Whether a non-zero exposure offset is currently active.
pub(crate) fn exposure_active() -> bool {
    exposure_ev().abs() > 1e-4
}

/// Status string for the F10 settings menu.
pub fn exposure_status() -> String {
    let ev = exposure_ev();
    if ev.abs() <= 1e-4 {
        String::new()
    } else {
        let sign_ev = format!("{ev:+.2}");
        let mul = format!("{:.2}", ev.exp2());
        vint_core::i18n::format("status.exposure_active", &[&sign_ev, &mul])
    }
}

/// Views of planes, in a heap of ours used as a ring: a view lasts until
/// its list has run, and a present records one for each plane it draws.
const VIEWS: u32 = 64;

/// What the planes are drawn with: the heap of their views, the root
/// signature, and a pipeline for each back buffer format, blending or not
/// (`None`: the host refused).
struct Pass {
    views: ID3D12DescriptorHeap,
    cpu: usize,
    gpu: u64,
    step: u32,
    next: AtomicU32,
    root: ID3D12RootSignature,
    made: Mutex<Vec<(i32, bool, bool, Option<ID3D12PipelineState>)>>,
}

// SAFETY: D3D12 objects are free-threaded.
unsafe impl Send for Pass {}
// SAFETY: as above.
unsafe impl Sync for Pass {}

fn pass(device: &ID3D12Device) -> Option<&'static Pass> {
    static PASS: OnceLock<Option<Pass>> = OnceLock::new();
    PASS.get_or_init(|| match Pass::new(device) {
        Ok(pass) => Some(pass),
        Err(e) => {
            tracing::warn!(error = %e, "present planes: nothing to draw them with, only the first is shown, if it has the window's size");
            None
        }
    })
    .as_ref()
}

impl Pass {
    fn new(device: &ID3D12Device) -> windows::core::Result<Pass> {
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let range = D3D12_DESCRIPTOR_RANGE {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
            NumDescriptors: 2,
            BaseShaderRegister: 0,
            RegisterSpace: 0,
            OffsetInDescriptorsFromTableStart: D3D12_DESCRIPTOR_RANGE_OFFSET_APPEND,
        };
        let params = [
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                        NumDescriptorRanges: 1,
                        pDescriptorRanges: &range,
                    },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            },
            D3D12_ROOT_PARAMETER {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                Anonymous: D3D12_ROOT_PARAMETER_0 {
                    Constants: D3D12_ROOT_CONSTANTS {
                        ShaderRegister: 0,
                        RegisterSpace: 0,
                        Num32BitValues: 10,
                    },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            },
        ];
        let sampler = D3D12_STATIC_SAMPLER_DESC {
            Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
            AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
            ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
            MaxLOD: f32::MAX,
            ShaderRegister: 0,
            RegisterSpace: 0,
            ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
            ..Default::default()
        };
        let desc = D3D12_ROOT_SIGNATURE_DESC {
            NumParameters: params.len() as u32,
            pParameters: params.as_ptr(),
            NumStaticSamplers: 1,
            pStaticSamplers: &sampler,
            Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
        };
        // SAFETY: the description points at the live parameter, range and
        // sampler; the blob's bytes are used before it is dropped; plain
        // heap creation and queries.
        unsafe {
            let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
            D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
            let blob = blob.ok_or_else(windows::core::Error::empty)?;
            let bytes = std::slice::from_raw_parts(
                blob.GetBufferPointer().cast::<u8>(),
                blob.GetBufferSize(),
            );
            let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes)?;
            let views: ID3D12DescriptorHeap =
                device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: kind,
                    NumDescriptors: VIEWS,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })?;
            Ok(Pass {
                cpu: views.GetCPUDescriptorHandleForHeapStart().ptr,
                gpu: views.GetGPUDescriptorHandleForHeapStart().ptr,
                step: device.GetDescriptorHandleIncrementSize(kind),
                views,
                next: AtomicU32::new(0),
                root,
                made: Mutex::default(),
            })
        }
    }

    /// The pipeline that draws into a target of `format`, blending over it
    /// (`blend`) or not.
    fn pipeline(
        &self,
        device: &ID3D12Device,
        format: DXGI_FORMAT,
        blend: bool,
        mapped: bool,
    ) -> Option<ID3D12PipelineState> {
        let mut made = self.made.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, _, _, pipeline)) = made
            .iter()
            .find(|m| (m.0, m.1, m.2) == (format.0, blend, mapped))
        {
            return pipeline.clone();
        }
        let pipeline = match self.make(device, format, blend, mapped) {
            Ok(pipeline) => Some(pipeline),
            Err(e) => {
                tracing::warn!(error = %e, format = format.0, blend, "present planes: no pipeline to draw one, it is not shown");
                None
            }
        };
        made.push((format.0, blend, mapped, pipeline.clone()));
        pipeline
    }

    fn make(
        &self,
        device: &ID3D12Device,
        format: DXGI_FORMAT,
        blend: bool,
        mapped: bool,
    ) -> windows::core::Result<ID3D12PipelineState> {
        let vs = include_bytes!(concat!(env!("OUT_DIR"), "/corner.dxil"));
        let ps: &[u8] = if mapped {
            include_bytes!(concat!(env!("OUT_DIR"), "/mapped.dxil"))
        } else {
            include_bytes!(concat!(env!("OUT_DIR"), "/texel.dxil"))
        };
        let code = |bytes: &[u8]| D3D12_SHADER_BYTECODE {
            pShaderBytecode: bytes.as_ptr().cast(),
            BytecodeLength: bytes.len(),
        };
        let mut blending = D3D12_BLEND_DESC::default();
        blending.RenderTarget[0] = D3D12_RENDER_TARGET_BLEND_DESC {
            BlendEnable: blend.into(),
            SrcBlend: D3D12_BLEND_ONE,
            DestBlend: D3D12_BLEND_INV_SRC_ALPHA,
            BlendOp: D3D12_BLEND_OP_ADD,
            SrcBlendAlpha: D3D12_BLEND_ONE,
            DestBlendAlpha: D3D12_BLEND_INV_SRC_ALPHA,
            BlendOpAlpha: D3D12_BLEND_OP_ADD,
            LogicOp: D3D12_LOGIC_OP_NOOP,
            RenderTargetWriteMask: D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8,
            ..Default::default()
        };
        let mut targets = [DXGI_FORMAT_UNKNOWN; 8];
        targets[0] = format;
        // SAFETY: the description points at live data through the call.
        unsafe {
            let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&self.root),
                VS: code(&vs[..]),
                PS: code(ps),
                BlendState: blending,
                SampleMask: u32::MAX,
                RasterizerState: D3D12_RASTERIZER_DESC {
                    FillMode: D3D12_FILL_MODE_SOLID,
                    CullMode: D3D12_CULL_MODE_NONE,
                    DepthClipEnable: true.into(),
                    ..Default::default()
                },
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 1,
                RTVFormats: targets,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                ..Default::default()
            };
            device.CreateGraphicsPipelineState(&desc)
        }
    }
}

/// Records into `list`, a list of the layer's own, the draw of `plane`
/// over all of `back`: `back` a render target of `size` and `format`,
/// `plane` readable by pixel shaders and viewed as `viewed`; blended over
/// what `back` holds (`blend`) or in place of it. The draw sets the list's
/// descriptor heap, root signature, pipeline, target, viewport, scissor
/// and topology and puts none of them back. False if nothing was drawn.
/// Computes an aspect-preserving viewport inside `buf` (`[buf_w, buf_h]`) for a window
/// client size `win` (`[win_w, win_h]`) so DWM's stretch onto 16:10 (`1920x1200`),
/// 21:9 (`3440x1440`), or 32:9 (`5120x1440`) monitors produces unstretched square pixels
/// with black letterbox/pillarbox bars (Issue #22). Returns `None` when the aspect ratio
/// already matches within 1% (all 16:9 monitors) or when `VINT_STRETCH=1` is set.
fn aspect_viewport_for(buf: [u32; 2], win: [u32; 2]) -> Option<D3D12_VIEWPORT> {
    if buf[0] == 0 || buf[1] == 0 || win[0] == 0 || win[1] == 0 {
        return None;
    }
    let buf_ar = buf[0] as f32 / buf[1] as f32;
    let win_ar = win[0] as f32 / win[1] as f32;
    if (win_ar - buf_ar).abs() / buf_ar < 0.01 {
        return None;
    }
    let (bw, bh) = (buf[0] as f32, buf[1] as f32);
    let (x, y, w, h) = if win_ar < buf_ar {
        // Taller monitor (e.g. 1920x1200 16:10): letterbox top & bottom.
        let h = bh * (win_ar / buf_ar);
        (0.0, (bh - h) * 0.5, bw, h)
    } else {
        // Wider monitor (e.g. 3440x1440 21:9, 5120x1440 32:9): pillarbox left & right.
        let w = bw * (buf_ar / win_ar);
        ((bw - w) * 0.5, 0.0, w, bh)
    };
    Some(D3D12_VIEWPORT {
        TopLeftX: x,
        TopLeftY: y,
        Width: w,
        Height: h,
        MinDepth: 0.0,
        MaxDepth: 1.0,
    })
}

pub(crate) fn aspect_viewport(buf: [u32; 2]) -> Option<D3D12_VIEWPORT> {
    static STRETCH: OnceLock<bool> = OnceLock::new();
    if *STRETCH.get_or_init(|| std::env::var("VINT_STRETCH").is_ok_and(|v| v.trim() == "1")) {
        return None;
    }
    let win = crate::host::shown_client_size()?;
    aspect_viewport_for(buf, win)
}

/// Records the one draw both entry points use. `constants` is the whole
/// ten-dword root constant block the shader declares.
fn draw(
    host: &crate::host::Host,
    list: &ID3D12GraphicsCommandList,
    back: &ID3D12Resource,
    size: [u32; 2],
    format: DXGI_FORMAT,
    base: (&ID3D12Resource, DXGI_FORMAT),
    overlay: Option<(&ID3D12Resource, DXGI_FORMAT)>,
    blend: bool,
    fit_window: bool,
    constants: [u32; 10],
) -> bool {
    let Some(pass) = pass(&host.device) else {
        return false;
    };
    let mapped = constants[6] == crate::hdr::Out::Pq as u32 && constants[8] != 0;
    let Some(pipeline) = pass.pipeline(&host.device, format, blend, mapped) else {
        return false;
    };
    // Two adjacent slots. One is left unused at the end so a descriptor
    // table of two never runs past the heap.
    let slot = pass.next.fetch_add(2, Ordering::Relaxed) % (VIEWS - 1);
    let view = |format: DXGI_FORMAT| D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: format,
        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Texture2D: D3D12_TEX2D_SRV {
                MostDetailedMip: 0,
                MipLevels: 1,
                ..Default::default()
            },
        },
    };
    let (second, second_view) =
        overlay.map_or((base.0, base.1), |(resource, viewed)| (resource, viewed));
    let cpu = D3D12_CPU_DESCRIPTOR_HANDLE {
        ptr: pass.cpu + (slot * pass.step) as usize,
    };
    let cpu_over = D3D12_CPU_DESCRIPTOR_HANDLE {
        ptr: cpu.ptr + pass.step as usize,
    };
    let gpu = D3D12_GPU_DESCRIPTOR_HANDLE {
        ptr: pass.gpu + u64::from(slot * pass.step),
    };
    let target = host.rtv(0, Some(back), None);
    // SAFETY: an open list; two slots of our heap; live resources and objects
    // (the pass's own live as long as the process).
    unsafe {
        host.device
            .CreateShaderResourceView(base.0, Some(&view(base.1)), cpu);
        crate::shows::wrote(cpu, Some(base.0), "as a pass's view of a plane");
        host.device
            .CreateShaderResourceView(second, Some(&view(second_view)), cpu_over);
        crate::shows::wrote(cpu_over, Some(second), "as a pass's view of a plane");
        list.SetDescriptorHeaps(&[Some(pass.views.clone())]);
        list.SetGraphicsRootSignature(&pass.root);
        list.SetPipelineState(&pipeline);
        list.SetGraphicsRootDescriptorTable(0, gpu);
        list.SetGraphicsRoot32BitConstants(1, constants.len() as u32, constants.as_ptr().cast(), 0);
        let full = D3D12_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: size[0] as f32,
            Height: size[1] as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        let fitted = fit_window.then(|| aspect_viewport(size)).flatten();
        let vp = fitted.unwrap_or(full);
        if !blend && fitted.is_some() {
            list.ClearRenderTargetView(target, &[0.0, 0.0, 0.0, 1.0], None);
        }
        list.OMSetRenderTargets(1, Some(&target), false, None);
        list.RSSetViewports(&[vp]);
        list.RSSetScissorRects(&[RECT {
            left: 0,
            top: 0,
            right: size[0] as i32,
            bottom: size[1] as i32,
        }]);
        list.IASetPrimitiveTopology(windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY(
            4,
        ));
        list.DrawInstanced(3, 1, 0, 0);
    }
    true
}

/// Records the plain SDR draw of one plane into `back`, blended over what is
/// there (`blend`) or in place of it. Exposure acts on a base plane only.
pub(crate) fn record(
    host: &crate::host::Host,
    list: &ID3D12GraphicsCommandList,
    back: &ID3D12Resource,
    size: [u32; 2],
    format: DXGI_FORMAT,
    plane: &ID3D12Resource,
    viewed: DXGI_FORMAT,
    blend: bool,
) -> bool {
    let exposure_mul = if blend { 1.0f32 } else { exposure_ev().exp2() };
    let constants = [
        exposure_mul.to_bits(),
        crate::hdr::paper_white().to_bits(),
        0,
        0,
        0,
        0,
        0,
        0,
        0,
        0,
    ];
    draw(
        host,
        list,
        back,
        size,
        format,
        (plane, viewed),
        None,
        blend,
        true,
        constants,
    )
}

/// One SDR draw, reading the same UNORM texel that CopyResource would have written.
pub(crate) fn record_pair(
    host: &crate::host::Host,
    list: &ID3D12GraphicsCommandList,
    back: &ID3D12Resource,
    size: [u32; 2],
    format: DXGI_FORMAT,
    base: (&ID3D12Resource, DXGI_FORMAT),
    overlay: (&ID3D12Resource, DXGI_FORMAT),
) -> bool {
    let mut constants = [0; 10];
    constants[0] = 1f32.to_bits();
    constants[2] = 2;
    draw(
        host,
        list,
        back,
        size,
        format,
        base,
        Some(overlay),
        false,
        true,
        constants,
    )
}

fn hdr_constants(
    base: crate::hdr::Space,
    overlay: Option<crate::hdr::Space>,
    out: crate::hdr::Out,
) -> [u32; 10] {
    let mapping = crate::hdr::mapping();
    [
        exposure_ev().exp2().to_bits(),
        crate::hdr::paper_white().to_bits(),
        1, // compose in linear light
        base as u32,
        overlay.map_or(0, |space| space as u32),
        u32::from(overlay.is_some()),
        out as u32,
        mapping.mapper,
        mapping.peak.to_bits(),
        mapping.white.to_bits(),
    ]
}

/// Records the HDR composer: `base` (the scene) and an optional `overlay`
/// (the title's interface), each read in its own `Space`, blended in linear
/// light and written as `out`. The base is always opaque, so this draws with
/// no hardware blending.
pub(crate) fn record_hdr(
    host: &crate::host::Host,
    list: &ID3D12GraphicsCommandList,
    back: &ID3D12Resource,
    size: [u32; 2],
    format: DXGI_FORMAT,
    base: (&ID3D12Resource, DXGI_FORMAT, crate::hdr::Space),
    overlay: Option<(&ID3D12Resource, DXGI_FORMAT, crate::hdr::Space)>,
    out: crate::hdr::Out,
    already_mapped: bool,
) -> bool {
    let mut constants = hdr_constants(base.2, overlay.map(|(_, _, space)| space), out);
    if already_mapped {
        // The generator's input already passed through record_hdr_whole.
        constants[0] = 1f32.to_bits();
        constants[8] = 0;
    }
    let overlay = overlay.map(|(resource, viewed, _)| (resource, viewed));
    draw(
        host,
        list,
        back,
        size,
        format,
        (base.0, base.1),
        overlay,
        false,
        true,
        constants,
    )
}

/// [`record_hdr`] filling `back` whole, with no letterbox: a plane converted
/// into an intermediate picture of the same size, not shown in the window.
pub(crate) fn record_hdr_whole(
    host: &crate::host::Host,
    list: &ID3D12GraphicsCommandList,
    back: &ID3D12Resource,
    size: [u32; 2],
    format: DXGI_FORMAT,
    base: (&ID3D12Resource, DXGI_FORMAT, crate::hdr::Space),
    overlay: Option<(&ID3D12Resource, DXGI_FORMAT, crate::hdr::Space)>,
    out: crate::hdr::Out,
) -> bool {
    let constants = hdr_constants(base.2, overlay.map(|(_, _, space)| space), out);
    let overlay = overlay.map(|(resource, viewed, _)| (resource, viewed));
    draw(
        host,
        list,
        back,
        size,
        format,
        (base.0, base.1),
        overlay,
        false,
        false,
        constants,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aspect_viewport_matches_16_9_and_letterboxes_16_10_and_21_9() {
        assert!(aspect_viewport_for([3840, 2160], [1920, 1080]).is_none());
        assert!(aspect_viewport_for([3840, 2160], [2560, 1440]).is_none());
        // 1920x1200 (16:10): letterboxed vertically so displayed image is 1920x1080
        let vp = aspect_viewport_for([3840, 2160], [1920, 1200]).unwrap();
        assert_eq!(vp.TopLeftX, 0.0);
        assert!((vp.Height - 1944.0).abs() < 0.5);
        assert!((vp.TopLeftY - 108.0).abs() < 0.5);
        // 3440x1440 (21:9): pillarboxed horizontally so displayed image is 2560x1440
        let uw = aspect_viewport_for([3840, 2160], [3440, 1440]).unwrap();
        assert_eq!(uw.TopLeftY, 0.0);
        assert!((uw.Width - 2857.67).abs() < 1.0);
    }

    // Use actual shader bytecode, R10 quantization and the compositor's
    // root constants. Run alone because this creates the process GPU host.
    #[test]
    #[ignore = "offscreen D3D12 HDR plane readback"]
    fn hdr_plane_readback() {
        use crate::hdr::{Out, Space, pq_encode_nits};
        use crate::host::{host, transition};
        let h = host().expect("D3D12 adapter");
        let rt = D3D12_RESOURCE_STATE_RENDER_TARGET;
        let make = |format, width, height| {
            crate::framegen::texture(
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                    Width: width,
                    Height: height,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    Format: format,
                    SampleDesc: DXGI_SAMPLE_DESC {
                        Count: 1,
                        Quality: 0,
                    },
                    Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                    ..Default::default()
                },
                rt,
            )
            .unwrap()
        };
        // Runtime V1 replaces a same-size SDR copy and premultiplied blend.
        // Compare real UNORM output, including opacity endpoints and channel order.
        for format in [DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_B8G8R8A8_UNORM] {
            let scene = make(format, 3, 1);
            let ui = make(format, 3, 1);
            let target = make(format, 3, 1);
            let render = |pair| {
                let cmd = h.new_list().unwrap();
                let list = &cmd.list;
                let srv = D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE;
                let copy = D3D12_RESOURCE_STATE_COPY_SOURCE;
                let dest = D3D12_RESOURCE_STATE_COPY_DEST;
                // SAFETY: private resources held until synchronous execution finishes.
                unsafe {
                    let base = h.rtv(0, Some(&scene), None);
                    list.ClearRenderTargetView(base, &[0.8, 0.4, 0.2, 1.0], None);
                    let hud = h.rtv(1, Some(&ui), None);
                    for i in 0..3 {
                        let a = i as f32 * 0.5;
                        let rect = RECT {
                            left: i,
                            right: i + 1,
                            top: 0,
                            bottom: 1,
                        };
                        list.ClearRenderTargetView(hud, &[0.0, a, a * 0.5, a], Some(&[rect]));
                    }
                    list.ResourceBarrier(&[transition(&ui, rt, srv)]);
                    if pair {
                        list.ResourceBarrier(&[transition(&scene, rt, srv)]);
                        assert!(record_pair(
                            h,
                            list,
                            &target,
                            [3, 1],
                            format,
                            (&scene, format),
                            (&ui, format)
                        ));
                        list.ResourceBarrier(&[transition(&scene, srv, rt)]);
                    } else {
                        list.ResourceBarrier(&[
                            transition(&scene, rt, copy),
                            transition(&target, rt, dest),
                        ]);
                        list.CopyResource(&target, &scene);
                        list.ResourceBarrier(&[
                            transition(&scene, copy, rt),
                            transition(&target, dest, rt),
                        ]);
                        assert!(record(h, list, &target, [3, 1], format, &ui, format, true));
                    }
                    list.ResourceBarrier(&[
                        transition(&target, rt, copy),
                        transition(&ui, srv, rt),
                    ]);
                    let (read, footprint) =
                        crate::capture::read_back(&h.device, list, &target).unwrap();
                    list.ResourceBarrier(&[transition(&target, copy, rt)]);
                    cmd.close();
                    h.execute(&[&cmd]);
                    h.device.GetDeviceRemovedReason().unwrap();
                    let mut p = std::ptr::null_mut();
                    read.Map(0, None, Some(&mut p)).unwrap();
                    let pixels = p
                        .byte_add(footprint.Offset as usize)
                        .cast::<[u8; 12]>()
                        .read();
                    read.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
                    pixels
                }
            };
            let reference = render(false);
            let paired = render(true);
            assert_ne!(reference[..4], reference[8..]);
            assert!(
                paired
                    .iter()
                    .zip(reference)
                    .all(|(a, b)| a.abs_diff(b) <= 1),
                "SDR {format:?} {reference:?} vs {paired:?}"
            );
        }
        let f = DXGI_FORMAT_R32G32B32A32_FLOAT;
        let r10 = DXGI_FORMAT_R10G10B10A2_UNORM;
        let base = make(f, 7, 1);
        let hud = make(f, 7, 1);
        let out = make(r10, 7, 1);
        let code = |n| (pq_encode_nits(n) * 1023.).round() as u32;
        for peak in [400f32, 600., 1000.] {
            let mut swatches = Vec::new();
            for space in [Space::Linear709, Space::Pq2020, Space::StudioPq2020] {
                for (look, mapper) in [0, 5].into_iter().enumerate() {
                    let cmd = h.new_list().unwrap();
                    let list = &cmd.list;
                    // SAFETY: these private textures and readback buffer are
                    // held through synchronous execution. Restore RT each time.
                    unsafe {
                        let rect = |i| RECT {
                            left: i,
                            top: 0,
                            right: i + 1,
                            bottom: 1,
                        };
                        let scene = h.rtv(0, Some(&base), None);
                        for (i, nits) in [0., 10., 36.54, 203., 400., 4000., 800.]
                            .into_iter()
                            .enumerate()
                        {
                            let v = if space == Space::Linear709 {
                                nits / 80.
                            } else if space == Space::StudioPq2020 {
                                (64. + 876. * pq_encode_nits(nits)) / 1023.
                            } else {
                                pq_encode_nits(nits)
                            };
                            let color = if i == 6 {
                                [v, v * 0.4, v * 0.2, 1.]
                            } else {
                                [v, v, v, 1.]
                            };
                            list.ClearRenderTargetView(scene, &color, Some(&[rect(i as i32)]));
                        }
                        let ui = h.rtv(1, Some(&hud), None);
                        list.ClearRenderTargetView(ui, &[0.; 4], None);
                        list.ClearRenderTargetView(ui, &[1.; 4], Some(&[rect(1)]));
                        let srv = D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE;
                        let copy = D3D12_RESOURCE_STATE_COPY_SOURCE;
                        list.ResourceBarrier(&[
                            transition(&base, rt, srv),
                            transition(&hud, rt, srv),
                        ]);
                        let constants = [
                            1f32.to_bits(),
                            150f32.to_bits(),
                            1,
                            space as u32,
                            Space::Gamma22 as u32,
                            1,
                            Out::Pq as u32,
                            mapper,
                            peak.to_bits(),
                            203f32.to_bits(),
                        ];
                        assert!(draw(
                            h,
                            list,
                            &out,
                            [7, 1],
                            r10,
                            (&base, f),
                            Some((&hud, f)),
                            false,
                            false,
                            constants
                        ));
                        list.ResourceBarrier(&[transition(&out, rt, copy)]);
                        let (read, footprint) =
                            crate::capture::read_back(&h.device, list, &out).unwrap();
                        list.ResourceBarrier(&[
                            transition(&out, copy, rt),
                            transition(&base, srv, rt),
                            transition(&hud, srv, rt),
                        ]);
                        cmd.close();
                        h.execute(&[&cmd]);
                        h.device.GetDeviceRemovedReason().unwrap();
                        let mut p = std::ptr::null_mut();
                        read.Map(0, None, Some(&mut p)).unwrap();
                        let pixels = p
                            .byte_add(footprint.Offset as usize)
                            .cast::<[u32; 7]>()
                            .read();
                        read.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
                        let red = pixels.map(|v| v & 1023);
                        println!("{peak} nits, {space:?} {mapper} {red:?}");
                        assert!(red[0] <= 1);
                        assert!(red[1].abs_diff(code(150.)) <= 1);
                        assert!(red[2] > 0 && red[2..6].windows(2).all(|w| w[0] <= w[1]));
                        if mapper == 0 || mapper == 5 {
                            assert!(red[3].abs_diff(code(203.)) <= 1);
                        }
                        for word in pixels {
                            for shift in [0, 10, 20] {
                                assert!((word >> shift) & 1023 <= code(peak) + 1);
                            }
                        }
                        if space == Space::Linear709 {
                            swatches.push(pixels);
                        } else {
                            for i in 0..6 {
                                assert!(red[i].abs_diff(swatches[look][i] & 1023) <= 2);
                            }
                        }
                    }
                }
            }
            swatches.sort();
            swatches.dedup();
            assert_eq!(
                swatches.len(),
                2,
                "both looks must be distinct on the test strip"
            );
        }

        // A 4K interface over a 1440p PQ picture. A 3x3 marker must cover
        // exactly 2x2 destination pixels, including at the last texel.
        let scene = make(r10, 2560, 1440);
        let ui = make(DXGI_FORMAT_R8G8B8A8_UNORM, 3840, 2160);
        let target = make(r10, 2560, 1440);
        let cmd = h.new_list().unwrap();
        let list = &cmd.list;
        let markers = [(0, 0), (960, 540), (3837, 2157)];
        let rects = markers.map(|(left, top)| RECT {
            left,
            top,
            right: left + 3,
            bottom: top + 3,
        });
        // SAFETY: all resources live through synchronous execution. The
        // readback uses the device row pitch and only the output extent.
        unsafe {
            let base = h.rtv(0, Some(&scene), None);
            let hud = h.rtv(1, Some(&ui), None);
            list.ClearRenderTargetView(base, &[pq_encode_nits(40.); 4], None);
            list.ClearRenderTargetView(hud, &[0.; 4], None);
            list.ClearRenderTargetView(hud, &[1.; 4], Some(&rects));
            let srv = D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE;
            list.ResourceBarrier(&[transition(&scene, rt, srv), transition(&ui, rt, srv)]);
            let mut constants = hdr_constants(Space::Pq2020, Some(Space::Gamma22), Out::Pq);
            constants[0] = 1f32.to_bits();
            constants[1] = 150f32.to_bits();
            constants[8] = 0;
            assert!(draw(
                h,
                list,
                &target,
                [2560, 1440],
                r10,
                (&scene, r10),
                Some((&ui, DXGI_FORMAT_R8G8B8A8_UNORM)),
                false,
                false,
                constants
            ));
            list.ResourceBarrier(&[transition(&target, rt, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
            let (read, footprint) = crate::capture::read_back(&h.device, list, &target).unwrap();
            cmd.close();
            h.execute(&[&cmd]);
            h.device.GetDeviceRemovedReason().unwrap();
            let mut p = std::ptr::null_mut();
            read.Map(0, None, Some(&mut p)).unwrap();
            let white = code(150.);
            let background = code(40.);
            for y in 0..1440 {
                let offset = footprint.Offset as usize + y * footprint.Footprint.RowPitch as usize;
                let row = std::slice::from_raw_parts(p.byte_add(offset).cast::<u32>(), 2560);
                for (x, &pixel) in row.iter().enumerate() {
                    let marked = [(0, 0), (640, 360), (2558, 1438)]
                        .iter()
                        .any(|&(u, v)| (u..u + 2).contains(&x) && (v..v + 2).contains(&y));
                    let expected = if marked { white } else { background };
                    for shift in [0, 10, 20] {
                        assert!(((pixel >> shift) & 1023).abs_diff(expected) <= 1, "{x},{y}");
                    }
                }
            }
            read.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        }
    }
}
