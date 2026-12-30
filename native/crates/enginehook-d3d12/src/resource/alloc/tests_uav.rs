//! A UAV buffer in
//! GPU-upload memory (the bind 0x88 holders). The test enables the
//! process-wide debug layer with GPU-based validation, so it runs alone:
//! `cargo test -p enginehook-d3d12 --lib resource::alloc::tests_uav -- --ignored --nocapture`.

use std::sync::Arc;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_UINT;
use windows::core::Interface;

use super::{Allocator, AllocatorConfig, HeapKind};
use crate::device::DeviceInfo;
use crate::resource::buffer::buffer_desc;

const BYTES: u64 = 64 * 1024;
const WORDS: u32 = (BYTES / 4) as u32;

fn debug_device() -> (ID3D12Device, ID3D12InfoQueue) {
    enginehook_contract::test_card::warp().gpu_validation().device_and_messages()
}

/// Errors and warnings stored by the debug layer, then cleared.
fn messages(queue: &ID3D12InfoQueue) -> Vec<String> {
    let mut out = Vec::new();
    for index in 0..unsafe { queue.GetNumStoredMessages() } {
        let mut len = 0usize;
        let _ = unsafe { queue.GetMessage(index, None, &mut len) };
        let mut storage = vec![0u64; len.div_ceil(8)];
        let message = storage.as_mut_ptr().cast::<D3D12_MESSAGE>();
        if unsafe { queue.GetMessage(index, Some(message), &mut len) }.is_ok() {
            let message = unsafe { &*message };
            if message.Severity.0 > D3D12_MESSAGE_SEVERITY_WARNING.0 {
                continue;
            }
            let text = unsafe {
                std::slice::from_raw_parts(message.pDescription, message.DescriptionByteLength.saturating_sub(1))
            };
            out.push(format!("id={} {}", message.ID.0, String::from_utf8_lossy(text)));
        }
    }
    unsafe { queue.ClearStoredMessages() };
    out
}

fn committed_gpu_upload(device: &ID3D12Device, state: D3D12_RESOURCE_STATES) -> windows::core::Result<ID3D12Resource> {
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_GPU_UPLOAD, ..Default::default() };
    let desc = buffer_desc(BYTES, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
    let mut out: Option<ID3D12Resource> = None;
    unsafe { device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut out) }?;
    Ok(out.expect("a created resource"))
}

fn barrier(resource: &ID3D12Resource, before: D3D12_RESOURCE_STATES, after: D3D12_RESOURCE_STATES) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: unsafe { std::mem::transmute_copy(resource) },
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    }
}

/// CPU writes through the persistent mapping, the GPU clears the buffer
/// through a UAV (`start -> UNORDERED_ACCESS -> start`), the CPU reads the
/// cleared words back through the same mapping.
fn cpu_write_gpu_uav_clear(device: &ID3D12Device, resource: &ID3D12Resource, start: D3D12_RESOURCE_STATES) -> Vec<u32> {
    let mut at: *mut core::ffi::c_void = std::ptr::null_mut();
    unsafe { resource.Map(0, None, Some(&mut at)) }.expect("GPU-upload memory maps");
    let words = unsafe { std::slice::from_raw_parts_mut(at.cast::<u32>(), WORDS as usize) };
    words.fill(0xAAAA_AAAA);

    let cpu_heap: ID3D12DescriptorHeap = unsafe {
        device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: 1,
            ..Default::default()
        })
    }
    .unwrap();
    let gpu_heap: ID3D12DescriptorHeap = unsafe {
        device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: 1,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
            ..Default::default()
        })
    }
    .unwrap();
    let uav = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT_R32_UINT,
        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_UAV { FirstElement: 0, NumElements: WORDS, ..Default::default() },
        },
    };
    let cpu = unsafe { cpu_heap.GetCPUDescriptorHandleForHeapStart() };
    let gpu_cpu = unsafe { gpu_heap.GetCPUDescriptorHandleForHeapStart() };
    let gpu = unsafe { gpu_heap.GetGPUDescriptorHandleForHeapStart() };
    unsafe { device.CreateUnorderedAccessView(resource, None, Some(&uav), cpu) };
    unsafe { device.CreateUnorderedAccessView(resource, None, Some(&uav), gpu_cpu) };

    let queue: ID3D12CommandQueue = unsafe {
        device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })
    }
    .unwrap();
    let alloc: ID3D12CommandAllocator = unsafe { device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT) }.unwrap();
    let list: ID3D12GraphicsCommandList =
        unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &alloc, None) }.unwrap();
    let fence: ID3D12Fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    unsafe {
        list.SetDescriptorHeaps(&[Some(gpu_heap.clone())]);
        if start != D3D12_RESOURCE_STATE_UNORDERED_ACCESS {
            list.ResourceBarrier(&[barrier(resource, start, D3D12_RESOURCE_STATE_UNORDERED_ACCESS)]);
        }
        list.ClearUnorderedAccessViewUint(gpu, cpu, resource, &[0x1234_5678; 4], &[]);
        if start != D3D12_RESOURCE_STATE_UNORDERED_ACCESS {
            list.ResourceBarrier(&[barrier(resource, D3D12_RESOURCE_STATE_UNORDERED_ACCESS, start)]);
        }
        list.Close().unwrap();
        queue.ExecuteCommandLists(&[Some(list.cast().unwrap())]);
        queue.Signal(&fence, 1).unwrap();
        let event = windows::Win32::System::Threading::CreateEventW(None, false, false, None).unwrap();
        fence.SetEventOnCompletion(1, event).unwrap();
        windows::Win32::System::Threading::WaitForSingleObject(event, 20_000);
        let _ = windows::Win32::Foundation::CloseHandle(event);
    }
    let out = vec![words[0], words[WORDS as usize / 2], words[WORDS as usize - 1]];
    unsafe { resource.Unmap(0, None) };
    out
}

/// A UAV buffer in GPU-upload memory: which initial states the runtime
/// accepts, and whether the allocator's own placement (`GENERIC_READ`)
/// takes a CPU write then a GPU UAV write with no debug-layer message and
/// no device removal.
#[test]
#[ignore = "enables the process-wide debug layer: run alone"]
fn a_uav_buffer_in_gpu_upload_memory_takes_cpu_and_gpu_writes() {
    let (device, info) = debug_device();
    let facts = DeviceInfo::from_device(&device).unwrap();
    if !facts.heap_facts.gpu_upload {
        panic!("this device has no GPU upload heap: this cannot be decided here");
    }
    for (name, state) in [
        ("GENERIC_READ", D3D12_RESOURCE_STATE_GENERIC_READ),
        ("COMMON", D3D12_RESOURCE_STATE_COMMON),
        ("UNORDERED_ACCESS", D3D12_RESOURCE_STATE_UNORDERED_ACCESS),
    ] {
        let made = committed_gpu_upload(&device, state);
        eprintln!("committed GPU_UPLOAD + UAV in {name}: {:?} {:?}", made.as_ref().map(|_| ()), messages(&info));
    }

    let a = Arc::new(Allocator::new(device.clone(), &facts, AllocatorConfig { block_bytes: 16 << 20 }).unwrap());
    let desc = buffer_desc(BYTES, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
    let placed = a
        .create_placed_resource(HeapKind::GpuUpload, &desc, D3D12_RESOURCE_STATE_COMMON, None)
        .expect("placed GPU-upload buffer with UAV");
    assert_eq!(messages(&info), Vec::<String>::new(), "placed create");
    let words = cpu_write_gpu_uav_clear(&device, &placed.resource, D3D12_RESOURCE_STATE_GENERIC_READ);
    let after = messages(&info);
    let removed = unsafe { device.GetDeviceRemovedReason() };
    eprintln!("placed GENERIC_READ -> UAV clear -> GENERIC_READ: words {words:x?} removed {removed:?} messages {after:?}");
    assert!(removed.is_ok(), "device removed: {removed:?}");
    assert_eq!(after, Vec::<String>::new(), "CPU write, UAV clear, CPU read");
    assert_eq!(words, vec![0x1234_5678; 3], "the GPU's UAV write is visible through the mapping");
    a.free_placed(placed).unwrap();

    // The committed variants that the runtime accepted, through the same path.
    for (name, state) in [("COMMON", D3D12_RESOURCE_STATE_COMMON), ("UNORDERED_ACCESS", D3D12_RESOURCE_STATE_UNORDERED_ACCESS)] {
        if let Ok(resource) = committed_gpu_upload(&device, state) {
            let words = cpu_write_gpu_uav_clear(&device, &resource, state);
            let removed = unsafe { device.GetDeviceRemovedReason() };
            eprintln!("committed {name}: words {words:x?} removed {removed:?} messages {:?}", messages(&info));
        }
    }
}
