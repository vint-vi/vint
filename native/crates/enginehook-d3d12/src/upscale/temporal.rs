//! VINT, 2026-12-30. Private compute passes on the FSR 4 direct list.
//! Read only validated title SRVs. Only private images change state.

use std::ffi::c_void;

use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};
use windows::core::Interface;

use super::ffx::{DISPATCH_RESOURCES_AT, DISPATCH_UPSCALE_SIZE, RESOURCE_SIZE};
use crate::present::transition;

pub(super) type Dispatch = [u8; DISPATCH_UPSCALE_SIZE];
pub(super) const COMPUTE_READ: u32 = 1 << 2;
pub(super) const READ: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE;
const WRITE: D3D12_RESOURCE_STATES = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
const HEAP: D3D12_DESCRIPTOR_HEAP_TYPE = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;

pub(super) fn pointer(desc: &Dispatch, slot: usize) -> *mut c_void {
    let at = DISPATCH_RESOURCES_AT + slot * RESOURCE_SIZE;
    usize::from_le_bytes(desc[at..at + 8].try_into().unwrap()) as *mut c_void
}

pub(super) fn input_format(index: usize, d: D3D12_RESOURCE_DESC, render: [u32; 2], state: u32) -> Option<DXGI_FORMAT> {
    // Restrict the pass to inputs already readable as compute SRVs. The
    // title's enhanced barriers and the SDK's state contract stay untouched.
    if state & COMPUTE_READ == 0 || d.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
        || d.Width != u64::from(render[0]) || d.Height != render[1] || render.contains(&0)
        || d.SampleDesc.Count != 1 || d.DepthOrArraySize != 1 || d.Flags.contains(D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE)
    {
        return None;
    }
    match (index, d.Format) {
        (0, DXGI_FORMAT_R16G16B16A16_FLOAT | DXGI_FORMAT_R11G11B10_FLOAT) => Some(d.Format),
        (1, DXGI_FORMAT_R32_FLOAT | DXGI_FORMAT_R32_TYPELESS) => Some(DXGI_FORMAT_R32_FLOAT),
        (1, DXGI_FORMAT_R32G8X24_TYPELESS) => Some(DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS),
        (2, DXGI_FORMAT_R16G16_FLOAT) => Some(d.Format),
        _ => None,
    }
}

pub(super) fn image(device: &ID3D12Device, [w, h]: [u32; 2], format: DXGI_FORMAT) -> windows::core::Result<ID3D12Resource> {
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_DEFAULT, CreationNodeMask: 1, VisibleNodeMask: 1, ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D, Width: u64::from(w), Height: h,
        DepthOrArraySize: 1, MipLevels: 1, Format: format, SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, ..Default::default()
    };
    let mut result = None;
    // SAFETY: a single-mip private texture, compute-readable before and after each dispatch.
    unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, READ, None, &mut result)? };
    result.ok_or_else(windows::core::Error::empty)
}

/// As for the SDK context, the recorded list is submitted within two
/// frame boundaries. Only then sample the queue's promised value, which
/// includes held submissions. Never recycle solely on a frame count.
#[derive(Clone, Copy)]
pub(super) enum Use {
    Recording(u64),
    Submitted(u64),
}

impl Use {
    pub(super) fn complete(&mut self, now: u64, promised: u64, completed: u64) -> bool {
        if let Self::Recording(frame) = *self {
            if now.saturating_sub(frame) < 2 || promised == 0 {
                return false;
            }
            *self = Self::Submitted(promised);
        }
        matches!(*self, Self::Submitted(fence) if completed >= fence)
    }
}

/// # Safety
/// The adapter has verified the native resource at this slot. Its original
/// owner keeps it live and readable through direct queue completion.
pub(super) unsafe fn input<'a>(
    desc: &Dispatch, index: usize, raw: &'a *mut c_void, render: [u32; 2],
) -> Result<(&'a ID3D12Resource, DXGI_FORMAT), String> {
    let at = DISPATCH_RESOURCES_AT + index * RESOURCE_SIZE + 40;
    let state = u32::from_le_bytes(desc[at..at + 4].try_into().unwrap());
    // SAFETY: this is a booked resource, borrowed for the duration of the call.
    let resource = unsafe { ID3D12Resource::from_raw_borrowed(raw) }.ok_or("missing temporal input")?;
    let d = unsafe { resource.GetDesc() };
    let format = input_format(index, d, render, state).ok_or_else(|| {
        format!("unsupported input {index} {:?} {}x{} state {state:#x}, render {render:?}", d.Format, d.Width, d.Height)
    })?;
    Ok((resource, format))
}

pub(super) struct Compute<const TABLE: usize, const TABLES: usize> {
    root: ID3D12RootSignature,
    pipeline: ID3D12PipelineState,
    heap: ID3D12DescriptorHeap,
}

// SAFETY: D3D12 device children are free-threaded. The SDK context's mutex
// serialises recording and retirement. We do not store command lists.
unsafe impl<const TABLE: usize, const TABLES: usize> Send for Compute<TABLE, TABLES> {}

impl<const TABLE: usize, const TABLES: usize> Compute<TABLE, TABLES> {
    pub(super) fn new(device: &ID3D12Device, dxil: &[u8]) -> windows::core::Result<Self> {
        // SAFETY: the DXC container includes the matching root signature.
        let root: ID3D12RootSignature = unsafe { device.CreateRootSignature(0, dxil) }?;
        let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            // SAFETY: a borrowed signature, retained through creation and recording.
            pRootSignature: unsafe { std::mem::transmute_copy(&root) },
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: dxil.as_ptr().cast(), BytecodeLength: dxil.len() },
            ..Default::default()
        };
        // SAFETY: live signature and bytecode, and one bounded shader-visible heap.
        let pipeline = unsafe { device.CreateComputePipelineState(&desc) }?;
        let heap = unsafe { device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
            Type: HEAP, NumDescriptors: (TABLES * TABLE) as u32, Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            NodeMask: 0,
        }) }?;
        Ok(Self { root, pipeline, heap })
    }

    pub(super) fn record<const OUTPUTS: usize>(
        &self, device: &ID3D12Device, list: &ID3D12GraphicsCommandList, table: usize,
        inputs: &[(&ID3D12Resource, DXGI_FORMAT)], outputs: [&ID3D12Resource; OUTPUTS], args: &[u32],
    ) {
        debug_assert!(table < TABLES);
        debug_assert_eq!(inputs.len() + OUTPUTS, TABLE);
        // SAFETY: the caller reserved an idle descriptor slice for the
        // compute shader's SRVs and UAVs. Every private image returns to READ.
        unsafe {
            let stride = device.GetDescriptorHandleIncrementSize(HEAP) as usize;
            let offset = table * TABLE * stride;
            let cpu = self.heap.GetCPUDescriptorHandleForHeapStart().ptr + offset;
            let at = |i: usize| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: cpu + i * stride };
            for (i, &(resource, format)) in inputs.iter().enumerate() {
                let srv = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: format, ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Texture2D: D3D12_TEX2D_SRV { MipLevels: 1, ..Default::default() },
                    },
                };
                device.CreateShaderResourceView(resource, Some(&srv), at(i));
            }
            for (i, resource) in outputs.into_iter().enumerate() {
                device.CreateUnorderedAccessView(resource, None, None, at(inputs.len() + i));
            }
            list.ResourceBarrier(&outputs.map(|r| transition(r, READ, WRITE)));
            let gpu = self.heap.GetGPUDescriptorHandleForHeapStart().ptr + offset as u64;
            list.SetDescriptorHeaps(&[Some(self.heap.clone())]);
            list.SetComputeRootSignature(&self.root);
            list.SetPipelineState(&self.pipeline);
            list.SetComputeRoot32BitConstants(0, args.len() as u32, args.as_ptr().cast(), 0);
            list.SetComputeRootDescriptorTable(1, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: gpu });
            list.Dispatch(args[0].div_ceil(8), args[1].div_ceil(8), 1);
            list.ResourceBarrier(&outputs.map(|r| transition(r, WRITE, READ)));
        }
    }
}
