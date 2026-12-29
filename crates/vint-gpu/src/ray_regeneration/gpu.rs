//! Vint-owned DX12 resources. Only the adapter views read title textures.
//! The FidelityFX provider receives private textures in legacy D3D12 states.
use super::*;
use crate::host::{root_param_constants, root_signature_from_params, transition};
use windows::Win32::Graphics::Direct3D::{Fxc::D3DCompile, ID3DBlob};
use windows::core::{Result as WinResult, s};

#[derive(Clone, Copy, Default)]
pub(super) struct Beer {
    pub raw: bool,
    pub full: bool,
    pub rough: bool,
    pub detail: bool,
}

pub(super) fn variant_shader(
    resolve: bool,
    channel: Surface,
    beer: Beer,
) -> Result<ID3DBlob, String> {
    let variant = match channel {
        Surface::Opaque if beer.raw && beer.full => "#define BEER_RAW 1\n#define BEER_FULL 1",
        Surface::Opaque if beer.raw => "#define BEER_RAW 1",
        Surface::Opaque => "",
        Surface::Water => "#define WATER 1",
        Surface::Glass => "#define GLASS 1",
    };
    let source = format!(
        "{}\n{}\n{}\n{}\n{}\n{}",
        variant,
        if resolve && beer.detail { "#define BEER_DETAIL 1" } else { "" },
        if beer.rough { "#define BEER_ROUGH 1" } else { "" },
        if resolve { "#define RESOLVE 1" } else { "" },
        if cfg!(feature = "bench") {
            "#define AUDIT 1"
        } else {
            ""
        },
        include_str!("opaque.hlsl")
    );
    compile_source(&source)
}

pub(crate) fn compile_source(source: &str) -> Result<ID3DBlob, String> {
    let mut bytes = None;
    let mut errors: Option<ID3DBlob> = None;
    // SAFETY: all byte ranges and output slots are live through compilation.
    let result = unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            s!("vint-opaque"),
            None,
            None,
            s!("main"),
            s!("cs_5_1"),
            0,
            0,
            &mut bytes,
            Some(&mut errors),
        )
    };
    if let Err(e) = result {
        let text = errors
            .map(|b| {
                // SAFETY: borrowing the blob until its bytes are copied.
                String::from_utf8_lossy(unsafe {
                    std::slice::from_raw_parts(b.GetBufferPointer().cast(), b.GetBufferSize())
                })
                .into_owned()
            })
            .unwrap_or_else(|| e.to_string());
        return Err(text);
    }
    bytes.ok_or_else(|| "empty compiled adapter".into())
}

#[cfg(test)]
#[path = "beer_tests.rs"]
mod beer_tests;

pub(crate) fn signature(d: &ID3D12Device) -> WinResult<ID3D12RootSignature> {
    let range = |kind, count| D3D12_DESCRIPTOR_RANGE {
        RangeType: kind,
        NumDescriptors: count,
        ..Default::default()
    };
    let ranges = [
        range(D3D12_DESCRIPTOR_RANGE_TYPE_SRV, 9),
        range(D3D12_DESCRIPTOR_RANGE_TYPE_UAV, 8),
    ];
    let param = |r: &D3D12_DESCRIPTOR_RANGE| D3D12_ROOT_PARAMETER {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        Anonymous: D3D12_ROOT_PARAMETER_0 {
            DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                NumDescriptorRanges: 1,
                pDescriptorRanges: r,
            },
        },
    };
    root_signature_from_params(
        d,
        &[
            param(&ranges[0]),
            param(&ranges[1]),
            root_param_constants(0, 36),
        ],
    )
}

pub(super) struct Kernels {
    root: ID3D12RootSignature,
    stages: [ID3D12PipelineState; 2],
}

impl Kernels {
    pub(super) fn create(device: &ID3D12Device, channel: Surface) -> Result<Self, String> {
        let root = signature(device).map_err(|e| e.to_string())?;
        let beer = Beer {
            raw: channel.raw(),
            full: channel.full_rate(),
            rough: channel.raw() && rough_enabled(),
            detail: beer_detail(),
        };
        let stage = |resolve| {
            let code = variant_shader(resolve, channel, beer)?;
            // SAFETY: the borrowed signature and compiled bytecode outlive the call.
            unsafe {
                device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: D3D12_SHADER_BYTECODE {
                        pShaderBytecode: code.GetBufferPointer(),
                        BytecodeLength: code.GetBufferSize(),
                    },
                    ..Default::default()
                })
            }
            .map_err(|e| e.to_string())
        };
        let stages = [stage(false)?, stage(true)?];
        Ok(Self { root, stages })
    }
}

pub(crate) fn image(
    d: &ID3D12Device,
    size: [u32; 2],
    format: DXGI_FORMAT,
    state: D3D12_RESOURCE_STATES,
) -> WinResult<ID3D12Resource> {
    let mut out = None;
    // SAFETY: valid one-mip private 2D texture description and output slot.
    unsafe {
        d.CreateCommittedResource(
            &D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_DEFAULT,
                CreationNodeMask: 1,
                VisibleNodeMask: 1,
                ..Default::default()
            },
            D3D12_HEAP_FLAG_NONE,
            &D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: size[0].into(),
                Height: size[1],
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: format,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
                ..Default::default()
            },
            state,
            None,
            &mut out,
        )?
    };
    out.ok_or_else(windows::core::Error::empty)
}

const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
const WRITE: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
const LIGHT: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE;
const HALF: DXGI_FORMAT = DXGI_FORMAT_R16G16B16A16_FLOAT;

pub(super) struct Images {
    pub(super) inputs: [ID3D12Resource; 6],
    owners: Option<ID3D12Resource>,
    previous: Option<ID3D12Resource>,
    rough: Option<[ID3D12Resource; 2]>,
    pub(super) filtered: ID3D12Resource,
    /// The SDK's debug view, for a bench inspection.
    pub(super) debug: Option<ID3D12Resource>,
    pub(super) colour: ID3D12Resource,
    #[cfg(feature = "bench")]
    pub(super) samples: ID3D12Resource,
}

impl Images {
    pub(super) fn create(
        device: &ID3D12Device,
        full: [u32; 2],
        channel: Surface,
        debug: bool,
    ) -> WinResult<Self> {
        let ray = channel.extent(full);
        let input = || image(device, ray, HALF, READ);
        Ok(Self {
            rough: if channel.raw() && rough_enabled() {
                Some([image(device, full, DXGI_FORMAT_R16G16_FLOAT, READ)?,
                      image(device, full, HALF, READ)?])
            } else { None },
            previous: channel.raw()
                .then(|| image(device, full, HALF, READ))
                .transpose()?,
            inputs: [
                image(device, ray, DXGI_FORMAT_R32_FLOAT, READ)?,
                input()?,
                input()?,
                input()?,
                input()?,
                image(device, full, HALF, READ)?,
            ],
            owners: channel
                .raw()
                // Preserve the octahedral world direction as well as the owner.
                .then(|| image(device, ray, DXGI_FORMAT_R32_UINT, READ))
                .transpose()?,
            filtered: input()?,
            debug: debug.then(|| image(device, full, HALF, READ)).transpose()?,
            colour: image(device, full, HALF, LIGHT)?,
            #[cfg(feature = "bench")]
            samples: image(
                device,
                full.map(|s| s.div_ceil(8)),
                DXGI_FORMAT_R32G32B32A32_FLOAT,
                READ,
            )?,
        })
    }
}

pub(super) struct Bindings {
    heap: ID3D12DescriptorHeap,
    stride: usize,
    device: ID3D12Device,
}

impl Bindings {
    pub(super) fn new(device: &ID3D12Device, images: &Images) -> WinResult<Self> {
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        // SAFETY: the GPU-visible heap belongs to one list. No descriptor
        // is reused until its last reader has retired.
        unsafe {
            let bindings = Self {
                heap: device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: kind,
                    NumDescriptors: 34,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })?,
                stride: device.GetDescriptorHandleIncrementSize(kind) as usize,
                device: device.clone(),
            };
            // Populate private views once per heap. Only title SRVs
            // (prepare t0..7 and resolve t5) can change across frames.
            let cpu = bindings.heap.GetCPUDescriptorHandleForHeapStart().ptr;
            let at = |slot: usize| D3D12_CPU_DESCRIPTOR_HANDLE {
                ptr: cpu + slot * bindings.stride,
            };
            for (slot, r) in images.inputs.iter().chain(images.owners.iter()).enumerate() {
                device.CreateUnorderedAccessView(r, None, None, at(9 + slot));
            }
            if let Some(previous) = &images.previous {
                device.CreateShaderResourceView(previous, None, at(8));
            }
            if let Some([offset, prior]) = &images.rough {
                device.CreateUnorderedAccessView(offset, None, None, at(9 + 7));
                device.CreateShaderResourceView(offset, None, at(17 + 7));
                device.CreateShaderResourceView(prior, None, at(17 + 8));
            } else if let Some(debug) = &images.debug {
                device.CreateShaderResourceView(debug, None, at(17 + 7));
            }
            let i = &images.inputs;
            for (slot, r) in [&i[0], &i[2], &i[4], &images.filtered, &i[5]]
                .into_iter()
                .enumerate()
            {
                device.CreateShaderResourceView(r, None, at(17 + slot));
            }
            if let Some(owner) = &images.owners {
                device.CreateShaderResourceView(owner, None, at(17 + 6));
            }
            device.CreateUnorderedAccessView(&images.colour, None, None, at(17 + 9));
            #[cfg(feature = "bench")]
            device.CreateUnorderedAccessView(&images.samples, None, None, at(17 + 10));
            Ok(bindings)
        }
    }

    fn execute(
        &self,
        list: &HostList,
        kernels: &Kernels,
        resolve: bool,
        constants: &[u32; 36],
        srvs: &[&ID3D12Resource],
    ) {
        let base = 17 * usize::from(resolve);
        debug_assert!(srvs.len() <= 8 && (!resolve || srvs.len() == 1));
        let l = &list.list;
        // SAFETY: all descriptors are within this list's heap. Resource
        // formats were checked at the title boundary or fixed at creation.
        unsafe {
            let cpu = self.heap.GetCPUDescriptorHandleForHeapStart().ptr;
            let gpu = self.heap.GetGPUDescriptorHandleForHeapStart().ptr;
            let at = |i: usize| D3D12_CPU_DESCRIPTOR_HANDLE {
                ptr: cpu + (base + i) * self.stride,
            };
            let handle = |i: usize| D3D12_GPU_DESCRIPTOR_HANDLE {
                ptr: gpu + ((base + i) * self.stride) as u64,
            };
            for (i, &r) in srvs.iter().enumerate() {
                let i = if resolve { 5 } else { i };
                // Depth has a typeless allocation, with a stencil plane behind
                // glass. Never infer a view from a typeless resource.
                let depth = match r.GetDesc().Format {
                    DXGI_FORMAT_R32_TYPELESS => Some(DXGI_FORMAT_R32_FLOAT),
                    DXGI_FORMAT_R32G8X24_TYPELESS => Some(DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS),
                    _ => None,
                };
                if let Some(format) = depth.filter(|_| !resolve) {
                    let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                        Format: format,
                        ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                            Texture2D: D3D12_TEX2D_SRV {
                                MipLevels: 1,
                                ..Default::default()
                            },
                        },
                    };
                    self.device.CreateShaderResourceView(r, Some(&desc), at(i));
                } else {
                    self.device.CreateShaderResourceView(r, None, at(i));
                }
            }
            l.SetDescriptorHeaps(&[Some(self.heap.clone())]);
            l.SetComputeRootSignature(&kernels.root);
            l.SetPipelineState(&kernels.stages[usize::from(resolve)]);
            l.SetComputeRootDescriptorTable(0, handle(0));
            l.SetComputeRootDescriptorTable(1, handle(9));
            l.SetComputeRoot32BitConstants(2, 36, constants.as_ptr().cast(), 0);
            l.Dispatch(constants[0].div_ceil(8), constants[1].div_ceil(8), 1);
        }
    }

    pub(super) fn prepare(
        &self,
        list: &HostList,
        k: &Kernels,
        i: &Images,
        c: &[u32; 36],
        source: &[&ID3D12Resource],
    ) {
        let uavs = i.inputs.each_ref();
        // SAFETY: Vint owns these states. AMD returns every resource to
        // the state declared on input. All commands run on one queue.
        unsafe {
            list.list
                .ResourceBarrier(&uavs.map(|r| transition(r, READ, WRITE)))
        };
        if let Some(owner) = &i.owners {
            unsafe { list.list.ResourceBarrier(&[transition(owner, READ, WRITE)]) };
        }
        if let Some([offset, _]) = &i.rough {
            unsafe { list.list.ResourceBarrier(&[transition(offset, READ, WRITE)]) };
        }
        self.execute(list, k, false, c, source);
        if let Some([offset, _]) = &i.rough {
            unsafe { list.list.ResourceBarrier(&[transition(offset, WRITE, READ)]) };
        }
        // Snapshot only after all previous-frame reads have completed. Both
        // resources are private to this Work, ordered on the same direct queue.
        if let Some(previous) = &i.previous {
            let current = &i.inputs[5];
            let src = D3D12_RESOURCE_STATE_COPY_SOURCE;
            let dst = D3D12_RESOURCE_STATE_COPY_DEST;
            // SAFETY: equal format/extent, restored before the common UAV barriers.
            unsafe {
                list.list.ResourceBarrier(&[transition(current, WRITE, src), transition(previous, READ, dst)]);
                list.list.CopyResource(previous, current);
                list.list.ResourceBarrier(&[transition(current, src, WRITE), transition(previous, dst, READ)]);
            }
        }
        if let Some(owner) = &i.owners {
            unsafe { list.list.ResourceBarrier(&[transition(owner, WRITE, READ)]) };
        }
        unsafe {
            list.list
                .ResourceBarrier(&uavs.map(|r| transition(r, WRITE, READ)))
        };
        unsafe {
            list.list
                .ResourceBarrier(&[transition(&i.filtered, READ, WRITE)])
        };
    }

    pub(super) fn resolve(
        &self,
        list: &HostList,
        k: &Kernels,
        i: &Images,
        c: &[u32; 36],
        native: &ID3D12Resource,
    ) {
        // SAFETY: Only the lighting target and optional diagnostic UAV change
        // state. The input set remains read-only for the rest of this pass.
        unsafe {
            list.list
                .ResourceBarrier(&[transition(&i.colour, LIGHT, WRITE)])
        };
        #[cfg(feature = "bench")]
        unsafe {
            list.list
                .ResourceBarrier(&[transition(&i.samples, READ, WRITE)])
        };
        self.execute(list, k, true, c, &[native]);
        if let Some([_, prior]) = &i.rough {
            let src = D3D12_RESOURCE_STATE_COPY_SOURCE;
            let dst = D3D12_RESOURCE_STATE_COPY_DEST;
            // Copy after all previous history reads, before lighting samples the result.
            unsafe {
                list.list.ResourceBarrier(&[transition(&i.colour, WRITE, src), transition(prior, READ, dst)]);
                list.list.CopyResource(prior, &i.colour);
                list.list.ResourceBarrier(&[transition(&i.colour, src, LIGHT), transition(prior, dst, READ)]);
            }
        } else {
            unsafe { list.list.ResourceBarrier(&[transition(&i.colour, WRITE, LIGHT)]) };
        }
        #[cfg(feature = "bench")]
        unsafe {
            list.list
                .ResourceBarrier(&[transition(&i.samples, WRITE, READ)])
        };
    }
}
