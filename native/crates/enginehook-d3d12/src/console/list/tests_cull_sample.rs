//! The culling samples on WARP only: the counter is copied after the title's
//! barrier, reaches the report and the list stays valid. One test: the
//! sampled buffers are process-wide.

use windows::core::Interface;
use windows::Win32::Graphics::Direct3D12::{
    ID3D12CommandAllocator, ID3D12CommandList, ID3D12CommandQueue, ID3D12Device, ID3D12Fence, ID3D12GraphicsCommandList7, ID3D12Resource,
    D3D12_BARRIER_ACCESS_COPY_DEST, D3D12_BARRIER_SYNC_COPY, D3D12_BARRIER_ACCESS_INDIRECT_ARGUMENT, D3D12_BARRIER_ACCESS_UNORDERED_ACCESS, D3D12_BARRIER_SYNC_ALL_SHADING, D3D12_BARRIER_SYNC_COMPUTE_SHADING,
    D3D12_BARRIER_SYNC_EXECUTE_INDIRECT, D3D12_BARRIER_SYNC_SPLIT, D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_QUEUE_DESC, D3D12_FENCE_FLAG_NONE,
    D3D12_HEAP_TYPE_DEFAULT, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COMMON,
    D3D12_RESOURCE_STATE_GENERIC_READ,
};

use super::barrier_groups::{emit, sample_culling, ConsoleBuffer, ConsoleGroup, GROUP_BUFFER};
use crate::measure::gpu_time::cull::{Flush, Period, Place, AGE, RECORD_BYTES, RESET_PHASE, RING_BYTES};
use crate::measure::gpu_time::cull_on;
use crate::resource::buffer::committed_buffer;

const COUNTS: [u32; 3] = [40, 2, 7];
const TOTAL: u32 = 300_000;

fn upload(device: &ID3D12Device) -> ID3D12Resource {
    let buffer = committed_buffer(device, D3D12_HEAP_TYPE_UPLOAD, D3D12_RESOURCE_STATE_GENERIC_READ, RING_BYTES + 4, D3D12_RESOURCE_FLAG_NONE).unwrap();
    let mut words = vec![0u32; RING_BYTES as usize / 4 + 1];
    for (i, count) in COUNTS.into_iter().enumerate() {
        words[i * RECORD_BYTES / 4] = count;
    }
    words[RING_BYTES as usize / 4] = TOTAL;
    let mut at = std::ptr::null_mut();
    // SAFETY: an upload buffer of `words` bytes, mapped for the write.
    unsafe {
        buffer.Map(0, None, Some(&mut at)).unwrap();
        std::ptr::copy_nonoverlapping(words.as_ptr(), at.cast::<u32>(), words.len());
        buffer.Unmap(0, None);
    }
    buffer
}

fn sample(list: &ID3D12GraphicsCommandList7, of: &ID3D12Resource, sync: u32, access: u32) -> bool {
    let barrier = ConsoleBuffer {
        sync: [D3D12_BARRIER_SYNC_COMPUTE_SHADING.0 as u32, sync],
        access: [D3D12_BARRIER_ACCESS_UNORDERED_ACCESS.0 as u32, access],
        resource: of.as_raw(),
        offset: 0,
        size: u64::MAX,
    };
    sample_culling(list, &[ConsoleGroup { kind: GROUP_BUFFER, count: 1, barriers: std::ptr::from_ref(&barrier).cast() }])
}

#[test]
fn the_title_counters_reach_the_report_on_warp() {
    const INDIRECT: (u32, u32) = (D3D12_BARRIER_SYNC_EXECUTE_INDIRECT.0 as u32, D3D12_BARRIER_ACCESS_INDIRECT_ARGUMENT.0 as u32);
    const UAV: (u32, u32) = (D3D12_BARRIER_SYNC_ALL_SHADING.0 as u32, D3D12_BARRIER_ACCESS_UNORDERED_ACCESS.0 as u32);
    let device = crate::texture::gpu_detile::tests::warp_device();
    let source = upload(&device);
    let buffer = |bytes| {
        committed_buffer(&device, D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_STATE_COMMON, bytes, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS).unwrap()
    };
    let (ring, total, other) = (buffer(RING_BYTES), buffer(4), buffer(RING_BYTES));
    // SAFETY: plain creation calls with valid descriptors.
    let (queue, allocator, fence) = unsafe {
        (
            device.CreateCommandQueue::<ID3D12CommandQueue>(&D3D12_COMMAND_QUEUE_DESC::default()).unwrap(),
            device.CreateCommandAllocator::<ID3D12CommandAllocator>(D3D12_COMMAND_LIST_TYPE_DIRECT).unwrap(),
            device.CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE).unwrap(),
        )
    };
    // SAFETY: as above.
    let list: ID3D12GraphicsCommandList7 = unsafe { device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None) }.unwrap();
    cull_on::init(&device);
    cull_on::watch(&cull_on::Watch { ring: [ring.as_raw() as usize, 0, 0], totals: [0, total.as_raw() as usize] });
    cull_on::set_place(|| Place { phase: RESET_PHASE, flush: 1 });
    // SAFETY: an open list; both ranges are inside their buffers.
    unsafe {
        list.CopyBufferRegion(&ring, 0, &source, 0, RING_BYTES);
        list.CopyBufferRegion(&total, 0, &source, RING_BYTES, 4);
    }
    // The setup copies end first: the title's barrier is what precedes a sample.
    for of in [&ring, &total] {
        let barrier = ConsoleBuffer {
            sync: [D3D12_BARRIER_SYNC_COPY.0 as u32, D3D12_BARRIER_SYNC_COMPUTE_SHADING.0 as u32],
            access: [D3D12_BARRIER_ACCESS_COPY_DEST.0 as u32, UAV.1],
            resource: of.as_raw(),
            offset: 0,
            size: u64::MAX,
        };
        emit(&list, &[ConsoleGroup { kind: GROUP_BUFFER, count: 1, barriers: std::ptr::from_ref(&barrier).cast() }]);
    }
    assert!(!sample(&list, &other, INDIRECT.0, INDIRECT.1), "a buffer nobody watches");
    assert!(!sample(&list, &ring, UAV.0, UAV.1), "the ring before its writes end");
    assert!(!sample(&list, &ring, D3D12_BARRIER_SYNC_SPLIT.0 as u32, INDIRECT.1), "the first half of a split barrier");
    assert!(sample(&list, &ring, INDIRECT.0, INDIRECT.1));
    cull_on::flushed(Flush { phase: RESET_PHASE, batches: 2, meshlets: 64 });
    assert!(sample(&list, &total, UAV.0, UAV.1));
    assert!(!sample(&list, &total, UAV.0, UAV.1), "one total per view and frame");
    // SAFETY: a recorded list on its own queue; the fence is waited on.
    unsafe {
        list.Close().unwrap();
        queue.ExecuteCommandLists(&[Some(list.cast::<ID3D12CommandList>().unwrap())]);
        queue.Signal(&fence, 1).unwrap();
        fence.SetEventOnCompletion(1, windows::Win32::Foundation::HANDLE::default()).unwrap();
    }
    let mut period = Period::default();
    cull_on::scan(&mut period, AGE - 1);
    assert_eq!(period.rows(1, 1), "", "read before its age");
    cull_on::scan(&mut period, 10 * AGE);
    let rows = period.rows(1, 1);
    assert!(rows.contains("1\tflush\t65\t1\t1\t2\t64\t42\t64\t\t\n"), "{rows}");
    assert!(rows.contains("1\talloc\t1\t1\t1\t\t300000\t\t300000\t1\t\n"), "{rows}");
}
