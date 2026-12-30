//! A compute pass of ours on the title's list (the decode before an
//! acceleration build) leaves the title's compute state bound: a dispatch
//! after it that binds nothing again runs the title's program with the
//! title's arguments. WARP.

use windows::core::Interface;
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};

use super::tests::{as_this, drop_proven, live_list};
use crate::pipeline::{RootSignature, RootSignatureObject, RootSignaturePlan, TableCbvParams, NO_MASK_PARAM, NO_WORDS_PARAM};
use crate::resource::buffer::committed_buffer;

#[path = "../../../build_replacements.rs"]
#[allow(dead_code)]
mod table;

/// The title's program: word `slot` becomes `value`.
const TITLE: &str = "
cbuffer c : register(b0) { uint slot, value; };
RWByteAddressBuffer seen : register(u0);
[numthreads(1, 1, 1)] void main() { seen.Store(slot * 4, value); }";
/// Ours, with another root signature: word 0 becomes 77.
const OWN: &str = "
RWByteAddressBuffer seen : register(u0);
[numthreads(1, 1, 1)] void main() { seen.Store(0, 77); }";

fn blob(params: &[D3D12_ROOT_PARAMETER]) -> Vec<u8> {
    let desc = D3D12_ROOT_SIGNATURE_DESC { NumParameters: params.len() as u32, pParameters: params.as_ptr(), ..Default::default() };
    let mut blob: Option<ID3DBlob> = None;
    // SAFETY: a complete description; the blob is copied before it drops.
    unsafe {
        D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None).unwrap();
        let blob = blob.unwrap();
        std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize()).to_vec()
    }
}

fn pipeline(device: &ID3D12Device, root: &ID3D12RootSignature, source: &str) -> ID3D12PipelineState {
    let dxc = table::find_dxc().expect("the pinned dxc (docs/building.md)");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("own.hlsl");
    std::fs::write(&path, source).unwrap();
    let code = table::compile(&dxc, &path, 8, &dir.path().join("own.dxil")).unwrap();
    // SAFETY: a live device; the code and the signature outlive the call.
    unsafe {
        device.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: std::mem::transmute_copy(root),
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
            ..Default::default()
        })
    }
    .unwrap()
}

/// Closes `native`, runs it and answers the first three words of `seen`.
fn run(device: &ID3D12Device, native: &ID3D12GraphicsCommandList, seen: &ID3D12Resource, back: &ID3D12Resource) -> [u32; 3] {
    // SAFETY: live objects of one device; the read lies in the mapped buffer.
    unsafe {
        let barrier = D3D12_RESOURCE_BARRIER {
            Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
            Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
            Anonymous: D3D12_RESOURCE_BARRIER_0 {
                Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                    pResource: std::mem::transmute_copy(seen),
                    Subresource: 0,
                    StateBefore: D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    StateAfter: D3D12_RESOURCE_STATE_COPY_SOURCE,
                }),
            },
        };
        native.ResourceBarrier(&[barrier]);
        native.CopyResource(back, seen);
        native.Close().unwrap();
        let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).unwrap();
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).unwrap();
        let done = CreateEventW(None, false, false, None).unwrap();
        fence.SetEventOnCompletion(1, done).unwrap();
        queue.ExecuteCommandLists(&[Some(native.cast::<ID3D12CommandList>().unwrap())]);
        queue.Signal(&fence, 1).unwrap();
        assert_eq!(WaitForSingleObject(done, 20_000).0, 0);
        let mut at = std::ptr::null_mut();
        back.Map(0, None, Some(&mut at)).unwrap();
        let words = at.cast::<[u32; 3]>().read();
        back.Unmap(0, None);
        words
    }
}

#[test]
fn the_titles_compute_state_is_bound_again_after_our_pass() {
    let device = crate::texture::gpu_detile::tests::warp_device();
    let uav = D3D12_ROOT_PARAMETER { ParameterType: D3D12_ROOT_PARAMETER_TYPE_UAV, ..Default::default() };
    let words = D3D12_ROOT_PARAMETER {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
        Anonymous: D3D12_ROOT_PARAMETER_0 { Constants: D3D12_ROOT_CONSTANTS { Num32BitValues: 2, ..Default::default() } },
        ..Default::default()
    };
    let title_blob = blob(&[words, uav]);
    let made = RootSignature::create(&device, &RootSignaturePlan { blob: &title_blob, node_mask: 0, console_pointer: None }).unwrap();
    let title = RootSignatureObject::new(made, NO_MASK_PARAM, NO_WORDS_PARAM, TableCbvParams::with(&[]));
    let own_blob = blob(&[uav]);
    // SAFETY: a live device and a serialized signature.
    let own: ID3D12RootSignature = unsafe { device.CreateRootSignature(0, &own_blob) }.unwrap();
    let (title_pipeline, own_pipeline) = (pipeline(&device, title.host(), TITLE), pipeline(&device, &own, OWN));
    let buffer = |heap, state, flags| committed_buffer(&device, heap, state, 256, flags).unwrap();
    let seen = buffer(D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
    let back = buffer(D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_FLAG_NONE);

    let (list, _allocator) = live_list(&device);
    // SAFETY: the box `live_list` answered, used on this thread only.
    let console = unsafe { &*list };
    let native = console.native().unwrap().raw();
    // SAFETY: live objects of one device; every write lies in its buffer.
    let va = unsafe { seen.GetGPUVirtualAddress() };
    unsafe {
        native.SetComputeRootSignature(title.host());
        native.SetPipelineState(&title_pipeline);
        native.SetComputeRoot32BitConstants(0, 2, [1u32, 11].as_ptr().cast(), 0);
        native.SetComputeRootUnorderedAccessView(1, va);
    }
    let bound = console.carry.get();
    bound.root_signature(true, &title);
    bound.pipeline(&title_pipeline);
    bound.root_constants(true, 0, 0, &[1, 11]);
    bound.root_view(true, 1, va, true);
    unsafe {
        native.Dispatch(1, 1, 1);
        native.SetComputeRootSignature(&own);
        native.SetPipelineState(&own_pipeline);
        native.SetComputeRootUnorderedAccessView(0, va);
        native.Dispatch(1, 1, 1);
    }
    super::own_compute_recorded(as_this(list)).unwrap();
    // The title changes one word only, as its own cache allows.
    unsafe {
        native.SetComputeRoot32BitConstants(0, 1, [2u32].as_ptr().cast(), 0);
        native.Dispatch(1, 1, 1);
    }
    let words = run(&device, native, &seen, &back);
    assert_eq!(words, [77, 11, 11], "ours at 0, the title's before and after it");
    drop_proven(list);
}

/// The title's root signature bound twice reaches the host once; after a
/// library bound its own on the native list, the title's next bind of the same
/// signature reaches it again.
#[test]
fn a_signature_bound_again_after_a_library_reaches_the_native_list() {
    let device = crate::texture::gpu_detile::tests::warp_device();
    let uav = D3D12_ROOT_PARAMETER { ParameterType: D3D12_ROOT_PARAMETER_TYPE_UAV, ..Default::default() };
    let words = D3D12_ROOT_PARAMETER {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
        Anonymous: D3D12_ROOT_PARAMETER_0 { Constants: D3D12_ROOT_CONSTANTS { Num32BitValues: 2, ..Default::default() } },
        ..Default::default()
    };
    let title_blob = blob(&[words, uav]);
    let made = RootSignature::create(&device, &RootSignaturePlan { blob: &title_blob, node_mask: 0, console_pointer: None }).unwrap();
    let title = Box::new(RootSignatureObject::new(made, NO_MASK_PARAM, NO_WORDS_PARAM, TableCbvParams::with(&[])));
    let own_blob = blob(&[uav]);
    // SAFETY: a live device and a serialized signature.
    let own: ID3D12RootSignature = unsafe { device.CreateRootSignature(0, &own_blob) }.unwrap();
    let (title_pipeline, own_pipeline) = (pipeline(&device, title.host(), TITLE), pipeline(&device, &own, OWN));
    let buffer = |heap, state, flags| committed_buffer(&device, heap, state, 256, flags).unwrap();
    let seen = buffer(D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
    let back = buffer(D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_FLAG_NONE);
    // SAFETY: a live buffer.
    let va = unsafe { seen.GetGPUVirtualAddress() };

    let (list, _allocator) = live_list(&device);
    // SAFETY: the box `live_list` answered, used on this thread only.
    let console = unsafe { &*list };
    let native = console.native().unwrap().raw();
    let object = std::ptr::from_ref(&*title).cast_mut().cast();
    let bind = || super::binds::set_compute_root_signature(as_this(list), object);
    let dispatch = |value: [u32; 2]| {
        // SAFETY: an open list with the title's signature bound.
        unsafe {
            native.SetPipelineState(&title_pipeline);
            native.SetComputeRoot32BitConstants(0, 2, value.as_ptr().cast(), 0);
            native.SetComputeRootUnorderedAccessView(1, va);
            native.Dispatch(1, 1, 1);
        }
    };
    bind();
    assert!(console.carry.get().holds_signature(true, &title));
    bind();
    dispatch([1, 11]);
    // SAFETY: a live console list, recorded on this thread.
    let library = unsafe { super::foreign::foreign_recording(list.cast()) }.unwrap();
    // SAFETY: as above, with the library's own objects.
    unsafe {
        library.SetComputeRootSignature(&own);
        library.SetPipelineState(&own_pipeline);
        library.SetComputeRootUnorderedAccessView(0, va);
        library.Dispatch(1, 1, 1);
        super::foreign::foreign_recorded(list.cast()).unwrap();
    }
    assert!(!console.carry.get().holds_signature(true, &title));
    bind();
    dispatch([2, 12]);
    assert_eq!(run(&device, native, &seen, &back), [77, 11, 12]);
    drop_proven(list);
}

#[cfg(feature = "telemetry")]
#[test]
fn unset_parameters_are_the_declared_ones_without_an_argument() {
    use super::unset_args::missing;
    assert_eq!(missing(0, 0), 0);
    assert_eq!(missing(3, 0b101), 0b010);
    assert_eq!(missing(3, 0b1111), 0, "this layer's own parameters are not the title's");
    assert_eq!(missing(64, 1), !1);
}
