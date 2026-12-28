//! Optional private motion-compensated FSR hints, recorded on the title list.
use super::{Arc, DispatchUpscale, OnceLock, ffx};
use crate::host::{HostList, transition};
use crate::ray_regeneration::{acquire_bindings, gpu};
use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};

const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
const WRITE: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
const SOURCE: &str = include_str!("masks.hlsl");

fn select(mode: &str, named: [bool; 2]) -> [bool; 2] {
    [
        !named[0] && matches!(mode, "reactive" | "both" | "1"),
        !named[1] && matches!(mode, "composition" | "both" | "1"),
    ]
}

fn continuous(last: u64, current: u64, reset: u8, ratio: f32) -> bool {
    reset == 0 && last.checked_add(1) == Some(current) && (0.5..=2.).contains(&ratio)
}

#[test]
fn history_needs_adjacent_frames_and_compatible_exposure() {
    assert!(continuous(10, 11, 0, 1.));
    assert!(!continuous(10, 11, 1, 1.));
    assert!(!continuous(10, 10, 0, 1.));
    assert!(!continuous(10, 12, 0, 1.));
    assert!(!continuous(10, 11, 0, 3.));
    assert!(!continuous(10, 11, 0, f32::NAN));
}

struct Images {
    size: [u32; 2],
    masks: [ID3D12Resource; 2],
    history: [ID3D12Resource; 2],
}

struct Pass {
    root: ID3D12RootSignature,
    pipeline: ID3D12PipelineState,
    heaps: Vec<Arc<ID3D12DescriptorHeap>>,
    images: Arc<Images>,
    index: usize,
    last: Option<(u64, [f32; 2], f32)>,
}

impl Pass {
    fn new(device: &ID3D12Device, size: [u32; 2]) -> Result<Self, String> {
        let root = gpu::signature(device).map_err(|e| e.to_string())?;
        let bytes = gpu::compile_source(SOURCE)?;
        // SAFETY: the borrowed root and shader bytes outlive PSO creation.
        let pipeline = unsafe {
            device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE {
                    pShaderBytecode: bytes.GetBufferPointer(),
                    BytecodeLength: bytes.GetBufferSize(),
                },
                ..Default::default()
            })
        }
        .map_err(|e| e.to_string())?;
        let make = |fmt| gpu::image(device, size, fmt, READ).map_err(|e| e.to_string());
        let mask = || make(DXGI_FORMAT_R8_UNORM);
        let snapshot = || make(DXGI_FORMAT_R16G16B16A16_FLOAT);
        Ok(Self {
            root,
            pipeline,
            heaps: Vec::new(),
            index: 0,
            last: None,
            images: Arc::new(Images {
                size,
                masks: [mask()?, mask()?],
                history: [snapshot()?, snapshot()?],
            }),
        })
    }

    fn record(
        &mut self,
        list: &HostList,
        device: &ID3D12Device,
        d: &DispatchUpscale,
        inputs: [&ID3D12Resource; 3],
    ) -> Result<(), String> {
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        // SAFETY: acquire_bindings never recycles a heap held by an in-flight list.
        let heap = acquire_bindings(&mut self.heaps, || unsafe {
            device.CreateDescriptorHeap::<ID3D12DescriptorHeap>(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: 17,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })
        })
        .map_err(|e| e.to_string())?;
        let frame = crate::frame::current();
        let [w, h] = d.render;
        let mut args = [
            w,
            h,
            0,
            1f32.to_bits(),
            0,
            0,
            d.vectors_scale[0].to_bits(),
            d.vectors_scale[1].to_bits(),
        ];
        if let Some((last, jitter, exposure)) = self.last {
            let ratio = d.pre_exposure / exposure;
            if continuous(last, frame, d.reset, ratio) {
                args[2] = 1;
                args[3] = ratio.to_bits();
                args[4] = (jitter[0] - d.jitter[0]).to_bits();
                args[5] = (jitter[1] - d.jitter[1]).to_bits();
            }
        }
        let images = &self.images;
        let outputs = [
            &images.masks[0],
            &images.masks[1],
            &images.history[1 - self.index],
        ];
        // SAFETY: all private textures begin and end in compute read. Inputs
        // were transitioned by dispatch. History alternates on the direct queue.
        unsafe {
            let stride = device.GetDescriptorHandleIncrementSize(kind) as usize;
            let cpu = heap.GetCPUDescriptorHandleForHeapStart().ptr;
            let at = |i| D3D12_CPU_DESCRIPTOR_HANDLE {
                ptr: cpu + i * stride,
            };
            for (i, r) in inputs
                .into_iter()
                .chain([&images.history[self.index]])
                .enumerate()
            {
                let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: if i == 1 {
                        // Depth plane of a typeless depth/stencil allocation.
                        if r.GetDesc().Format == DXGI_FORMAT_R32G8X24_TYPELESS {
                            DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS
                        } else {
                            DXGI_FORMAT_R32_FLOAT
                        }
                    } else {
                        r.GetDesc().Format
                    },
                    ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Texture2D: D3D12_TEX2D_SRV {
                            MipLevels: 1,
                            ..Default::default()
                        },
                    },
                };
                device.CreateShaderResourceView(r, Some(&desc), at(i));
            }
            for (i, r) in outputs.into_iter().enumerate() {
                device.CreateUnorderedAccessView(r, None, None, at(9 + i));
            }
            let l = &list.list;
            l.ResourceBarrier(&outputs.map(|r| transition(r, READ, WRITE)));
            let gpu = heap.GetGPUDescriptorHandleForHeapStart();
            l.SetDescriptorHeaps(&[Some((*heap).clone())]);
            l.SetComputeRootSignature(&self.root);
            l.SetPipelineState(&self.pipeline);
            l.SetComputeRootDescriptorTable(0, gpu);
            l.SetComputeRootDescriptorTable(
                1,
                D3D12_GPU_DESCRIPTOR_HANDLE {
                    ptr: gpu.ptr + 9 * stride as u64,
                },
            );
            l.SetComputeRoot32BitConstants(2, 8, args.as_ptr().cast(), 0);
            l.Dispatch(w.div_ceil(8), h.div_ceil(8), 1);
            l.ResourceBarrier(&outputs.map(|r| transition(r, WRITE, READ)));
        }
        list.hold(Box::new((
            heap,
            images.clone(),
            self.root.clone(),
            self.pipeline.clone(),
        )));
        self.index = 1 - self.index;
        self.last = Some((frame, d.jitter, d.pre_exposure));
        Ok(())
    }
}

#[derive(Default)]
pub(super) struct State {
    pass: Option<Pass>,
    disabled: bool,
}

impl State {
    pub(super) fn apply(
        &mut self,
        list: &HostList,
        d: &mut DispatchUpscale,
        inputs: [&ID3D12Resource; 3],
        slots: [bool; 2],
    ) -> [bool; 2] {
        if self.disabled {
            return [false; 2];
        }
        if let Err(reason) = self.generate(list, d, inputs, slots) {
            tracing::warn!(%reason,"FSR mask generation unavailable, retaining title inputs");
            self.disabled = true;
            self.pass = None;
            return [false; 2];
        }
        slots
    }

    fn generate(
        &mut self,
        list: &HostList,
        d: &mut DispatchUpscale,
        inputs: [&ID3D12Resource; 3],
        slots: [bool; 2],
    ) -> Result<(), String> {
        let device = &crate::host::host().ok_or("no device")?.device;
        for (i, r) in inputs.into_iter().enumerate() {
            // SAFETY: caller retains all three title resources through dispatch.
            let desc = unsafe { r.GetDesc() };
            let format_ok = match i {
                0 => matches!(
                    desc.Format,
                    DXGI_FORMAT_R16G16B16A16_FLOAT | DXGI_FORMAT_R11G11B10_FLOAT
                ),
                1 => matches!(
                    desc.Format,
                    DXGI_FORMAT_R32_FLOAT
                        | DXGI_FORMAT_R32_TYPELESS
                        | DXGI_FORMAT_R32G8X24_TYPELESS
                ),
                _ => desc.Format == DXGI_FORMAT_R16G16_FLOAT,
            };
            if !format_ok
                || desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
                || desc.SampleDesc.Count != 1
                || desc.DepthOrArraySize != 1
                || desc.Width != u64::from(d.render[0])
                || desc.Height != d.render[1]
                || desc
                    .Flags
                    .contains(D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE)
            {
                return Err(format!(
                    "unsupported input {i} {:?} {}x{}",
                    desc.Format, desc.Width, desc.Height
                ));
            }
        }
        if self.pass.as_ref().is_none_or(|p| p.images.size != d.render) {
            self.pass = Some(Pass::new(device, d.render)?);
            tracing::info!(?slots,render=?d.render,"FSR generated masks ready");
        }
        let p = self.pass.as_mut().unwrap();
        p.record(list, device, d, inputs)?;
        for (i, enabled) in slots.into_iter().enumerate() {
            if enabled {
                d.resources[4 + i] = ffx::resource(&p.images.masks[i], ffx::STATE_COMPUTE_READ)
            }
        }
        Ok(())
    }
}

pub(super) fn requested(named: [bool; 2]) -> [bool; 2] {
    static MODE: OnceLock<String> = OnceLock::new();
    select(
        MODE.get_or_init(|| std::env::var("VINT_FSR_MASKS").unwrap_or_default()),
        named,
    )
}

#[test]
fn mask_selection_preserves_title_resources() {
    assert_eq!(select("", [false; 2]), [false; 2]);
    assert_eq!(select("both", [false; 2]), [true; 2]);
    assert_eq!(select("reactive", [false; 2]), [true, false]);
    assert_eq!(select("composition", [false; 2]), [false, true]);
    assert_eq!(select("1", [true, false]), [false, true]);
    assert_eq!(select("both", [false, true]), [true, false]);
    assert_eq!(select("both", [true; 2]), [false; 2]);
    gpu::compile_source(SOURCE).expect("compile FSR masks");
}
