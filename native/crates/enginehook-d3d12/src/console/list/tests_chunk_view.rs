//! What the title does with a buffer view whose resource starts before the
//! buffer (`resource/buffer_view.rs`, "Lead"), on WARP only: WARP answers
//! 64 KiB for every buffer, so a view at `0x2_3450` starts at `0x2_0000`.
//! The engine's descs, addresses and copy offsets stay its own, and a shader
//! and a copy read the buffer's bytes.

use windows::core::Interface;
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use super::tests::{as_this, drop_proven, live_list};
use super::tests_quad_mask::native_of;
use super::This;
use crate::descriptor::{heaps, view, view_word::WordTable};
use crate::resource::buffer::committed_buffer;
use crate::resource::buffer_view::view_of;
use crate::resource::tests_buffer_view::{gpu, loaded_chunk, pattern, read_back};

const OFFSET: u64 = 0x2_3450;
const BYTES: u64 = 0x1230;
/// First byte the descs name in the buffer.
const FIRST: u64 = 0x40;

/// Sixteen words through each view: raw, structured (placed raw), typed, and
/// the root view at the published address.
const SHADER: &str = r"
ByteAddressBuffer raw_view : register(t0);
ByteAddressBuffer structured_view : register(t1);
Buffer<uint> typed_view : register(t2);
ByteAddressBuffer root_view : register(t3);
RWByteAddressBuffer o : register(u0);
[numthreads(1, 1, 1)]
void main() {
    for (uint i = 0; i < 16; i++) {
        o.Store(i * 4, raw_view.Load(i * 4));
        o.Store(64 + i * 4, structured_view.Load(i * 4));
        o.Store(128 + i * 4, typed_view[i]);
        o.Store(192 + i * 4, root_view.Load(i * 4));
    }
}";

fn buffer(format: i32, first: u64, count: u32, stride: u32, raw: bool) -> D3D12_SHADER_RESOURCE_VIEW_DESC {
    D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT(format),
        ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_SRV {
                FirstElement: first,
                NumElements: count,
                StructureByteStride: stride,
                Flags: D3D12_BUFFER_SRV_FLAGS(i32::from(raw)),
            },
        },
    }
}

/// Root 0: the table of three SRVs; 1: the root SRV `t3`; 2: the output.
fn pipeline(device: &ID3D12Device) -> (ID3D12RootSignature, ID3D12PipelineState) {
    let code = crate::test_process::compiler::compile_hlsl(SHADER, "chunk-view", "main", "cs_5_0", "compiler", "compile").expect("compiled");
    let range = D3D12_DESCRIPTOR_RANGE { RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV, NumDescriptors: 3, ..Default::default() };
    let root = |kind, register| D3D12_ROOT_PARAMETER {
        ParameterType: kind,
        Anonymous: D3D12_ROOT_PARAMETER_0 { Descriptor: D3D12_ROOT_DESCRIPTOR { ShaderRegister: register, RegisterSpace: 0 } },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    };
    let parameters = [
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            Anonymous: D3D12_ROOT_PARAMETER_0 { DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE { NumDescriptorRanges: 1, pDescriptorRanges: &range } },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
        root(D3D12_ROOT_PARAMETER_TYPE_SRV, 3),
        root(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
    ];
    let desc = D3D12_ROOT_SIGNATURE_DESC { NumParameters: 3, pParameters: parameters.as_ptr(), ..Default::default() };
    let mut blob: Option<ID3DBlob> = None;
    // SAFETY: descs that outlive the calls; the blob's bytes are read while it lives.
    unsafe {
        D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None).unwrap();
        let blob = blob.unwrap();
        let bytes = std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
        let root: ID3D12RootSignature = device.CreateRootSignature(0, bytes).unwrap();
        let mut desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::ManuallyDrop::new(Some(root.clone())),
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
            ..Default::default()
        };
        let pso = device.CreateComputePipelineState(&desc).unwrap();
        std::mem::ManuallyDrop::drop(&mut desc.pRootSignature);
        (root, pso)
    }
}

fn heap(device: &ID3D12Device, flags: D3D12_DESCRIPTOR_HEAP_FLAGS) -> ID3D12DescriptorHeap {
    let desc = D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, NumDescriptors: 3, Flags: flags, NodeMask: 0 };
    // SAFETY: a live device and a complete description.
    unsafe { device.CreateDescriptorHeap(&desc) }.unwrap()
}

fn run(device: &ID3D12Device, list: &ID3D12GraphicsCommandList) {
    // SAFETY: a closed list of a live device; no event: the wait blocks here.
    unsafe {
        let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).unwrap();
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
        queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
        queue.Signal(&fence, 1).unwrap();
        fence.SetEventOnCompletion(1, windows::Win32::Foundation::HANDLE::default()).unwrap();
    }
    crate::texture::gpu_detile::tests::print_debug_messages(device);
}

fn title(resource: &ID3D12Resource) -> This {
    resource.as_raw().cast_const().cast()
}

#[test]
fn the_titles_views_addresses_and_copies_read_a_buffer_with_a_lead() {
    let device = crate::texture::gpu_detile::tests::warp_device();
    let (allocator, _up, chunk) = loaded_chunk(&device);
    let buffer_view = view_of(&allocator, &chunk, &gpu(BYTES), OFFSET).unwrap();
    assert_eq!(buffer_view.lead(), OFFSET % 0x1_0000);
    let expected = |at: u64, len: u64| pattern()[(OFFSET + at) as usize..(OFFSET + at + len) as usize].to_vec();

    // The engine's descs, through its own create slot's body.
    let staging = heap(&device, D3D12_DESCRIPTOR_HEAP_FLAG_NONE);
    let visible = heap(&device, D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE);
    // SAFETY: live heaps and device.
    let (at, increment) = unsafe {
        (staging.GetCPUDescriptorHandleForHeapStart(), device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize)
    };
    let range = heaps::HeapRange { cpu_start: at.ptr, count: 3, increment: increment as u32, heap_type: 0, gpu_start: None, words: WordTable::NONE };
    let registered = heaps::register(range).unwrap();
    let descs = [
        buffer(39, FIRST / 4, 32, 0, true),
        buffer(0, FIRST / 16, 8, 16, false),
        buffer(57, FIRST / 2, 64, 0, false),
    ];
    for (i, desc) in descs.iter().enumerate() {
        view::create_srv(&device, buffer_view.resource().as_raw(), desc, at.ptr + i * increment).unwrap();
    }
    // A view past the buffer's own end is still the named range refusal.
    let past = buffer(39, BYTES / 4 - 1, 2, 0, true);
    assert_eq!(view::create_srv(&device, buffer_view.resource().as_raw(), &past, at.ptr), Err(crate::descriptor::view_word::VIEW_BUFFER_RANGE));
    // SAFETY: three written descriptors, two live heaps of three.
    unsafe {
        device.CopyDescriptorsSimple(3, visible.GetCPUDescriptorHandleForHeapStart(), at, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
    };

    let (root, pso) = pipeline(&device);
    let out = committed_buffer(&device, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON, 256, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS).unwrap();
    let shader = committed_buffer(&device, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST, 256, D3D12_RESOURCE_FLAG_NONE).unwrap();
    let copied = committed_buffer(&device, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST, BYTES, D3D12_RESOURCE_FLAG_NONE).unwrap();
    let (list, _allocator) = live_list(&device);
    let native = native_of(list);
    // SAFETY: an open list; every object lives past the wait in `run`.
    unsafe {
        native.SetDescriptorHeaps(&[Some(visible.clone())]);
        native.SetComputeRootSignature(&root);
        native.SetPipelineState(&pso);
        native.SetComputeRootDescriptorTable(0, visible.GetGPUDescriptorHandleForHeapStart());
        native.SetComputeRootShaderResourceView(1, buffer_view.gpu_va() + FIRST);
        native.SetComputeRootUnorderedAccessView(2, out.GetGPUVirtualAddress());
        native.Dispatch(1, 1, 1);
        native.ResourceBarrier(&[super::tests_quad_mask::transition(&out, D3D12_RESOURCE_STATE_UNORDERED_ACCESS.0, D3D12_RESOURCE_STATE_COPY_SOURCE.0)]);
        native.ResourceBarrier(&[super::tests_quad_mask::transition(buffer_view.resource(), D3D12_RESOURCE_STATE_NON_PIXEL_SHADER_RESOURCE.0, D3D12_RESOURCE_STATE_COPY_SOURCE.0)]);
    }
    // The title's copy, with its own offsets.
    super::work::copy_buffer_region(as_this(list), title(&copied), 0, title(buffer_view.resource()), FIRST, BYTES - FIRST);
    super::work::copy_buffer_region(as_this(list), title(&shader), 0, title(&out), 0, 256);
    assert_eq!(super::dispatch::close(as_this(list)), super::S_OK);
    run(&device, &native);

    assert!(read_back(&copied, (BYTES - FIRST) as usize) == expected(FIRST, BYTES - FIRST), "CopyBufferRegion");
    let got = read_back(&shader, 256);
    assert_eq!(got[0..64], expected(FIRST, 64), "raw view");
    assert_eq!(got[64..128], expected(FIRST, 64), "structured view");
    let shorts: Vec<u32> = expected(FIRST, 32).chunks(2).map(|b| u32::from(u16::from_le_bytes([b[0], b[1]]))).collect();
    let typed: Vec<u32> = got[128..192].chunks(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect();
    assert_eq!(typed, shorts, "typed view");
    assert_eq!(got[192..256], expected(FIRST, 64), "root view at the published address");

    // A whole-resource copy would take the neighbours' bytes.
    assert_eq!(super::work::whole_resources(&out, buffer_view.resource()), Err("copy-resource-chunk-view"));
    assert_eq!(super::work::whole_resources(&out, &shader), Ok(()));
    heaps::retire(registered);
    drop_proven(list);
    drop(buffer_view);
    drop(chunk);
}
