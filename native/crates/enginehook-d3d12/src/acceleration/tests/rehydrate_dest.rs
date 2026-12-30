//! The native destination of a streamed BLAS on a real device: the book's
//! acceleration storage (what `D3d12Backend::create_acceleration` makes for
//! `Plan::Acceleration`), sized `align256(native prebuild result)` of the
//! rehydrate inputs, takes the rehydrate build to the fence and is destroyed
//! after it (the book's retirement behind the queue's value).

use super::*;
use enginehook_contract::accel::{
    ACCEL_FLAG_PREFER_FAST_TRACE, AccelBuild, AccelDecode, AccelGeometry, AccelGeometryFlags,
    AccelInputs, AccelTriangles,
};

#[test]
fn a_booked_rehydrate_destination_takes_the_build_to_the_fence_and_retires_after_it() {
    use crate::command::{Allocator, List};
    use crate::console::allocator_data::AllocatorData;
    use crate::queue::{Direct, DirectQueue};
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_BARRIER_0, D3D12_RESOURCE_BARRIER_TYPE_UAV,
        ID3D12CommandList, ID3D12Device5, ID3D12GraphicsCommandList4,
    };
    use windows::core::Interface;

    // The engine's inputs: BOTTOM_LEVEL, PREFER_FAST_TRACE | MINIMIZE_MEMORY.
    const MINIMIZE_MEMORY: u32 = 0x10;
    let (device, info) = ray_device();
    let device5: ID3D12Device5 = device.cast().expect("a DXR device");
    let vertices = create_buffer(
        &device,
        D3D12_HEAP_TYPE_UPLOAD,
        D3D12_RESOURCE_STATE_GENERIC_READ,
        D3D12_RESOURCE_FLAG_NONE,
        36,
    )
    .expect("the vertex upload");
    let mut bytes = Vec::new();
    for value in [0.0f32, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0] {
        bytes.extend_from_slice(&value.to_le_bytes());
    }
    upload_bytes(&vertices, &bytes).expect("the vertices land");
    let geometries = [AccelGeometry::Triangles(AccelTriangles {
        vertex_buffer: unsafe { vertices.GetGPUVirtualAddress() },
        vertex_stride: 12,
        vertex_count: 3,
        vertex_format: 6,
        index: None,
        transform: None,
        flags: AccelGeometryFlags { opaque: true, no_duplicate_any_hit: false },
        decode: AccelDecode::default(),
    })];
    let flags = ACCEL_FLAG_PREFER_FAST_TRACE | MINIMIZE_MEMORY;
    let inputs = AccelInputs::BottomLevel(&geometries);
    let mut descs = NativeDescs::new();
    // The destination store: the prebuild of the slot's record sizes it.
    let answer = descs.prebuild(&device5, &inputs, flags).expect("the prebuild");
    let booked = answer.result.next_multiple_of(AS_ALIGNMENT);
    let memory = std::sync::Arc::new(
        crate::resource::alloc::Allocator::new(device.clone(), &info, Default::default()).expect("the allocator"),
    );
    let dest = Acceleration::create_destination(
        &memory,
        &info,
        booked,
        D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_NONE,
    )
    .expect("the booked destination");
    assert_eq!(dest.size(), booked);
    assert_eq!(dest.gpu_va() % AS_ALIGNMENT, 0);

    // The rehydrate: the same inputs, prebuilt again, fit the booked bytes.
    let again = descs.prebuild(&device5, &inputs, flags).expect("the prebuild again");
    assert!(again.result <= dest.size());
    let mut data = AllocatorData::new(std::sync::Arc::clone(&memory));
    let scratch = data
        .reserve_scratch(again.scratch.max(1).next_multiple_of(AS_ALIGNMENT), AS_ALIGNMENT)
        .expect("the scratch");
    let queue = DirectQueue::create(&device).expect("the direct queue");
    let allocator = Allocator::<Direct>::create(&device).expect("the direct allocator");
    let mut list = List::<Direct>::create(&device, &allocator).expect("the direct list");
    list.reset(&allocator).expect("the list reopens");
    let list4: ID3D12GraphicsCommandList4 = list.raw().cast().expect("a DXR list");
    let build = AccelBuild {
        dest: dest.gpu_va(),
        inputs,
        flags,
        source: 0,
        scratch: scratch.gpu_va,
        compacted_size: None,
    };
    descs.record_build(&list4, &build).expect("the rehydrate build records");
    let uav = D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
        Anonymous: D3D12_RESOURCE_BARRIER_0::default(),
        ..Default::default()
    };
    unsafe { list4.ResourceBarrier(&[uav]) };
    list.close().expect("the list closes");
    let submitted: ID3D12CommandList = list.raw().cast().expect("the list cast");
    queue.execute(&[Some(submitted)]).expect("the build submits");
    let mut fence = queue.create_fence(&device).expect("the fence");
    fence.signal(1).expect("the signal");
    fence.wait_for(1, 30_000).expect("the fence is reached");
    // Retirement: destroyed only once the queue passed its last use.
    drop(dest);
    let removed = unsafe { device.GetDeviceRemovedReason() };
    assert!(removed.is_ok(), "the device survived build and retirement: {removed:?}");
    drop((vertices, data));
}
