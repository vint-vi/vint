// VINT, 2026-12-30. Adapted from the VINT renderer for EngineHook.
//! Vint-owned DX12 resources. Only the adapter views read title textures.
//! The FidelityFX provider receives private textures in legacy D3D12 states.
use super::*;
use windows::core::Result as WinResult;

pub(super) fn variants(channel: Surface, raw: bool, full: bool, rough: bool) -> [&'static [u8]; 2] {
    macro_rules! passes {
        ($name:literal) => {
            [
                include_bytes!(concat!(env!("OUT_DIR"), "/ray_", $name, "_guide.dxil")),
                include_bytes!(concat!(env!("OUT_DIR"), "/ray_", $name, "_resolve.dxil")),
            ]
        };
    }
    match channel {
        Surface::Glass => passes!("glass"),
        Surface::Water => passes!("water"),
        Surface::Opaque if !raw => passes!("opaque"),
        Surface::Opaque if full && rough => passes!("beer_full_rough"),
        Surface::Opaque if full => passes!("beer_full"),
        Surface::Opaque if rough => passes!("beer_rough"),
        Surface::Opaque => passes!("beer"),
    }
}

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
        let [guide, resolve] =
            variants(channel, channel.raw(), channel.full_rate(), rough_enabled());
        let stage = |code: &[u8]| {
            // SAFETY: the borrowed signature and compiled bytecode outlive the call.
            unsafe {
                device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    CS: D3D12_SHADER_BYTECODE {
                        pShaderBytecode: code.as_ptr().cast(),
                        BytecodeLength: code.len(),
                    },
                    ..Default::default()
                })
            }
            .map_err(|e| e.to_string())
        };
        let stages = [stage(guide)?, stage(resolve)?];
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
    pub(super) colour: ID3D12Resource,
}

impl Images {
    pub(super) fn create(
        device: &ID3D12Device,
        full: [u32; 2],
        channel: Surface,
    ) -> WinResult<Self> {
        let ray = channel.extent(full);
        let input = || image(device, ray, HALF, READ);
        Ok(Self {
            rough: if channel.raw() && rough_enabled() {
                Some([
                    image(device, full, DXGI_FORMAT_R16G16_FLOAT, READ)?,
                    image(device, full, HALF, READ)?,
                ])
            } else {
                None
            },
            previous: channel
                .raw()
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
            colour: image(device, full, HALF, LIGHT)?,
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
            Ok(bindings)
        }
    }

    fn execute(
        &self,
        list: &ID3D12GraphicsCommandList,
        kernels: &Kernels,
        resolve: bool,
        constants: &[u32; 36],
        srvs: &[&ID3D12Resource],
    ) {
        let base = 17 * usize::from(resolve);
        debug_assert!(srvs.len() <= 8 && (!resolve || srvs.len() == 1));
        let l = list;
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
        list: &ID3D12GraphicsCommandList,
        k: &Kernels,
        i: &Images,
        c: &[u32; 36],
        source: &[&ID3D12Resource],
    ) {
        let uavs = i.inputs.each_ref();
        // SAFETY: Vint owns these states. AMD returns every resource to
        // the state declared on input. All commands run on one queue.
        unsafe { list.ResourceBarrier(&uavs.map(|r| transition(r, READ, WRITE))) };
        if let Some(owner) = &i.owners {
            unsafe { list.ResourceBarrier(&[transition(owner, READ, WRITE)]) };
        }
        if let Some([offset, _]) = &i.rough {
            unsafe { list.ResourceBarrier(&[transition(offset, READ, WRITE)]) };
        }
        self.execute(list, k, false, c, source);
        if let Some([offset, _]) = &i.rough {
            unsafe { list.ResourceBarrier(&[transition(offset, WRITE, READ)]) };
        }
        // Snapshot only after all previous-frame reads have completed. Both
        // resources are private to this Work, ordered on the same direct queue.
        if let Some(previous) = &i.previous {
            let current = &i.inputs[5];
            let src = D3D12_RESOURCE_STATE_COPY_SOURCE;
            let dst = D3D12_RESOURCE_STATE_COPY_DEST;
            // SAFETY: equal format/extent, restored before the common UAV barriers.
            unsafe {
                list.ResourceBarrier(&[
                    transition(current, WRITE, src),
                    transition(previous, READ, dst),
                ]);
                list.CopyResource(previous, current);
                list.ResourceBarrier(&[
                    transition(current, src, WRITE),
                    transition(previous, dst, READ),
                ]);
            }
        }
        if let Some(owner) = &i.owners {
            unsafe { list.ResourceBarrier(&[transition(owner, WRITE, READ)]) };
        }
        unsafe { list.ResourceBarrier(&uavs.map(|r| transition(r, WRITE, READ))) };
        unsafe { list.ResourceBarrier(&[transition(&i.filtered, READ, WRITE)]) };
    }

    pub(super) fn resolve(
        &self,
        list: &ID3D12GraphicsCommandList,
        k: &Kernels,
        i: &Images,
        c: &[u32; 36],
        native: &ID3D12Resource,
    ) {
        // SAFETY: Only the lighting target and optional diagnostic UAV change
        // state. The input set remains read-only for the rest of this pass.
        unsafe { list.ResourceBarrier(&[transition(&i.colour, LIGHT, WRITE)]) };
        self.execute(list, k, true, c, &[native]);
        if let Some([_, prior]) = &i.rough {
            let src = D3D12_RESOURCE_STATE_COPY_SOURCE;
            let dst = D3D12_RESOURCE_STATE_COPY_DEST;
            // Copy after all previous history reads, before lighting samples the result.
            unsafe {
                list.ResourceBarrier(&[
                    transition(&i.colour, WRITE, src),
                    transition(prior, READ, dst),
                ]);
                list.CopyResource(prior, &i.colour);
                list.ResourceBarrier(&[
                    transition(&i.colour, src, LIGHT),
                    transition(prior, dst, READ),
                ]);
            }
        } else {
            unsafe { list.ResourceBarrier(&[transition(&i.colour, WRITE, LIGHT)]) };
        }
    }
}

pub(crate) fn root_param_constants(
    shader_register: u32,
    num_32bit_values: u32,
) -> D3D12_ROOT_PARAMETER {
    D3D12_ROOT_PARAMETER {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
        Anonymous: D3D12_ROOT_PARAMETER_0 {
            Constants: D3D12_ROOT_CONSTANTS {
                ShaderRegister: shader_register,
                RegisterSpace: 0,
                Num32BitValues: num_32bit_values,
            },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    }
}

/// Serializes and creates a root signature from `params` without relying on
/// HLSL `[RootSignature(...)]`, which Wine's `vkd3d-shader` drops.
pub(crate) fn root_signature_from_params(
    device: &ID3D12Device,
    params: &[D3D12_ROOT_PARAMETER],
) -> windows::core::Result<ID3D12RootSignature> {
    let desc = D3D12_ROOT_SIGNATURE_DESC {
        NumParameters: params.len() as u32,
        pParameters: params.as_ptr(),
        NumStaticSamplers: 0,
        pStaticSamplers: std::ptr::null(),
        Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
    };
    // SAFETY: `desc` points at the live `params` slice and the serialized
    // blob bytes are consumed completely before `blob` is dropped.
    unsafe {
        let mut blob: Option<windows::Win32::Graphics::Direct3D::ID3DBlob> = None;
        D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
        let blob = blob.ok_or_else(windows::core::Error::empty)?;
        let bytes =
            std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
        device.CreateRootSignature(0, bytes)
    }
}

pub(crate) fn transition(
    resource: &ID3D12Resource,
    before: D3D12_RESOURCE_STATES,
    after: D3D12_RESOURCE_STATES,
) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                // SAFETY: a borrowed pointer; the barrier never releases it.
                pResource: unsafe { std::mem::transmute_copy(resource) },
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    }
}
