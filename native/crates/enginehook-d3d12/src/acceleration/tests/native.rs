use super::*;
use enginehook_contract::accel::{
    ACCEL_FLAG_ALLOW_COMPACTION, ACCEL_FLAG_ALLOW_UPDATE, ACCEL_FLAG_PERFORM_UPDATE,
    ACCEL_FLAG_PREFER_FAST_BUILD, ACCEL_FLAG_PREFER_FAST_TRACE, AccelAabbs, AccelBuild,
    AccelDecode, AccelGeometry, AccelGeometryFlags, AccelIndex, AccelInputs, AccelTriangles,
};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_COMPACTED_SIZE,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL,
    D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL,
    D3D12_RAYTRACING_GEOMETRY_TYPE_PROCEDURAL_PRIMITIVE_AABBS,
    D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES,
};

fn shape<T>(result: Result<T>) -> &'static str {
    unsupported(result)
}

fn triangles(vertex_format: u32, stride: u64) -> AccelGeometry {
    AccelGeometry::Triangles(AccelTriangles {
        vertex_buffer: 0x1_0000,
        vertex_stride: stride,
        vertex_count: 3,
        vertex_format,
        index: Some(AccelIndex {
            buffer: 0x2_0000,
            format: 57, // R16_UINT
            count: 3,
        }),
        transform: None,
        flags: AccelGeometryFlags {
            opaque: true,
            no_duplicate_any_hit: false,
        },
        decode: AccelDecode::default(),
    })
}

fn build(inputs: AccelInputs<'_>) -> AccelBuild<'_> {
    AccelBuild {
        dest: 0x10_0000,
        inputs,
        flags: ACCEL_FLAG_PREFER_FAST_TRACE | ACCEL_FLAG_ALLOW_COMPACTION,
        source: 0,
        scratch: 0x20_0000,
        compacted_size: None,
    }
}

#[test]
fn bottom_level_build_maps_every_field() {
    let geometries = [triangles(16, 8)];
    let mut descs = NativeDescs::new();
    let desc = descs
        .build_desc(&build(AccelInputs::BottomLevel(&geometries)))
        .unwrap();
    assert_eq!(desc.DestAccelerationStructureData, 0x10_0000);
    assert_eq!(desc.ScratchAccelerationStructureData, 0x20_0000);
    assert_eq!(desc.SourceAccelerationStructureData, 0);
    assert_eq!(
        desc.Inputs.Type,
        D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_BOTTOM_LEVEL
    );
    assert_eq!(desc.Inputs.Flags.0, 6);
    assert_eq!(desc.Inputs.NumDescs, 1);
    // SAFETY: the bottom-level arm wrote the pointer into the live buffer.
    let geometry = unsafe { &*desc.Inputs.Anonymous.pGeometryDescs };
    assert_eq!(geometry.Type, D3D12_RAYTRACING_GEOMETRY_TYPE_TRIANGLES);
    assert_eq!(geometry.Flags.0, 1);
    // SAFETY: triangles arm.
    let tri = unsafe { geometry.Anonymous.Triangles };
    assert_eq!(tri.VertexFormat.0, 16);
    assert_eq!(tri.IndexFormat.0, 57);
    assert_eq!(tri.VertexBuffer.StartAddress, 0x1_0000);
    assert_eq!(tri.VertexBuffer.StrideInBytes, 8);
    assert_eq!(tri.Transform3x4, 0);
}

#[test]
fn top_level_build_names_the_instance_buffer() {
    let mut descs = NativeDescs::new();
    let inputs = AccelInputs::TopLevel {
        instance_descs: 0x30_0040,
        count: 5,
    };
    let desc = descs.build_desc(&build(inputs)).unwrap();
    assert_eq!(
        desc.Inputs.Type,
        D3D12_RAYTRACING_ACCELERATION_STRUCTURE_TYPE_TOP_LEVEL
    );
    assert_eq!(desc.Inputs.NumDescs, 5);
    // SAFETY: top-level arm.
    assert_eq!(unsafe { desc.Inputs.Anonymous.InstanceDescs }, 0x30_0040);
    let empty = AccelInputs::TopLevel { instance_descs: 0x30_0040, count: 0 };
    assert_eq!(descs.build_desc(&build(empty)).unwrap().Inputs.NumDescs, 0);
    let misaligned = AccelInputs::TopLevel {
        instance_descs: 0x30_0048,
        count: 1,
    };
    assert_eq!(
        shape(descs.build_desc(&build(misaligned))),
        "acceleration-instances-address"
    );
}

#[test]
fn in_place_update_needs_allow_update_and_the_source() {
    let geometries = [triangles(6, 12)];
    let mut descs = NativeDescs::new();
    let mut update = build(AccelInputs::BottomLevel(&geometries));
    update.flags = ACCEL_FLAG_ALLOW_UPDATE | ACCEL_FLAG_PERFORM_UPDATE;
    assert_eq!(
        shape(descs.build_desc(&update)),
        "acceleration-update-source"
    );
    update.source = update.dest;
    let desc = descs.build_desc(&update).unwrap();
    assert_eq!(
        desc.SourceAccelerationStructureData,
        desc.DestAccelerationStructureData
    );
    update.flags = ACCEL_FLAG_PERFORM_UPDATE;
    assert_eq!(
        shape(descs.build_desc(&update)),
        "acceleration-update-source"
    );
}

#[test]
fn build_rules_refuse_by_name() {
    let geometries = [triangles(6, 12)];
    let mut descs = NativeDescs::new();
    let mut bad = build(AccelInputs::BottomLevel(&geometries));
    bad.dest = 0x10_0010;
    assert_eq!(shape(descs.build_desc(&bad)), "acceleration-dest-address");
    let mut bad = build(AccelInputs::BottomLevel(&geometries));
    bad.scratch = 0;
    assert_eq!(
        shape(descs.build_desc(&bad)),
        "acceleration-scratch-address"
    );
    let mut bad = build(AccelInputs::BottomLevel(&geometries));
    bad.flags = ACCEL_FLAG_PREFER_FAST_TRACE | ACCEL_FLAG_PREFER_FAST_BUILD;
    assert_eq!(shape(descs.build_desc(&bad)), "acceleration-build-flags");
    let mut bad = build(AccelInputs::BottomLevel(&geometries));
    bad.flags = 0x40;
    assert_eq!(shape(descs.build_desc(&bad)), "acceleration-build-flags");
    let odd_stride = [triangles(6, 10)];
    assert_eq!(
        shape(descs.build_desc(&build(AccelInputs::BottomLevel(&odd_stride)))),
        "geometry-stride"
    );
    let unknown_format = [triangles(2, 16)];
    assert_eq!(
        shape(descs.build_desc(&build(AccelInputs::BottomLevel(&unknown_format)))),
        "geometry-format"
    );
    let mut with_transform = triangles(6, 12);
    if let AccelGeometry::Triangles(t) = &mut with_transform {
        t.transform = Some([0.0; 12]);
    }
    assert_eq!(
        shape(descs.build_desc(&build(AccelInputs::BottomLevel(&[with_transform])))),
        "acceleration-transform-unplaced"
    );
}

#[test]
fn every_dxr_vertex_format_is_accepted() {
    let mut descs = NativeDescs::new();
    for (format, stride) in [
        (16, 8),
        (6, 12),
        (34, 4),
        (37, 4),
        (35, 4),
        (10, 8),
        (13, 8),
        (11, 8),
        (24, 4),
        (28, 4),
        (31, 4),
        (49, 2),
        (51, 2),
    ] {
        let geometries = [triangles(format, stride)];
        descs
            .build_desc(&build(AccelInputs::BottomLevel(&geometries)))
            .unwrap_or_else(|e| panic!("format {format}: {e:?}"));
    }
}

#[test]
fn aabbs_map_and_check() {
    let aabbs = [AccelGeometry::Aabbs(AccelAabbs {
        buffer: 0x4_0000,
        stride: 32,
        count: 2,
        flags: AccelGeometryFlags::default(),
    })];
    let mut descs = NativeDescs::new();
    let desc = descs
        .build_desc(&build(AccelInputs::BottomLevel(&aabbs)))
        .unwrap();
    // SAFETY: bottom-level arm.
    let geometry = unsafe { &*desc.Inputs.Anonymous.pGeometryDescs };
    assert_eq!(
        geometry.Type,
        D3D12_RAYTRACING_GEOMETRY_TYPE_PROCEDURAL_PRIMITIVE_AABBS
    );
    // SAFETY: AABB arm.
    assert_eq!(unsafe { geometry.Anonymous.AABBs.AABBCount }, 2);
}

#[test]
fn copy_addresses_refuse_by_name() {
    assert_eq!(
        shape(check_copy_addresses(0, 0x100)),
        "acceleration-copy-buffer-null"
    );
    assert_eq!(
        shape(check_copy_addresses(0x180, 0x200)),
        "acceleration-copy-align"
    );
    assert_eq!(
        shape(check_copy_addresses(0x200, 0x200)),
        "acceleration-copy-same-resource"
    );
    check_copy_addresses(0x200, 0x300).unwrap();
}

#[test]
fn postbuild_is_one_compacted_size_desc_or_a_named_refusal() {
    let geometries = [triangles(16, 8)];
    let plain = build(AccelInputs::BottomLevel(&geometries));
    assert_eq!(postbuild_desc(&plain).unwrap(), None);
    let asked = AccelBuild {
        compacted_size: Some(0x30_0008),
        ..plain
    };
    let desc = postbuild_desc(&asked).unwrap().expect("one desc");
    assert_eq!(desc.DestBuffer, 0x30_0008);
    assert_eq!(
        desc.InfoType,
        D3D12_RAYTRACING_ACCELERATION_STRUCTURE_POSTBUILD_INFO_COMPACTED_SIZE
    );
    for dest in [0, 0x30_0004] {
        let bad = AccelBuild {
            compacted_size: Some(dest),
            ..plain
        };
        assert_eq!(shape(postbuild_desc(&bad)), "acceleration-postbuild-address");
    }
    let no_compaction = AccelBuild {
        flags: ACCEL_FLAG_PREFER_FAST_TRACE,
        ..asked
    };
    assert_eq!(
        shape(postbuild_desc(&no_compaction)),
        "acceleration-postbuild-compaction"
    );
}

enginehook_contract::test_card::card_test! {
because "WARP answers no scratch size for a refit";
/// The title's model on a real device: one arena buffer (default heap, UAV,
/// RTAS state, as `create/bvh-memory` books it), structures at title-chosen
/// 256-aligned offsets sized from the prebuild answer, the title's scratch,
/// a BLAS build, an in-place refit, a TLAS over CPU-written PC instance
/// descriptors, and a compaction copy, all on one list, to the fence.
fn arena_builds_refit_tlas_and_compaction_reach_the_fence() {
    use crate::command::{Allocator, List};
    use crate::queue::{Direct, DirectQueue};
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_HEAP_TYPE_DEFAULT, D3D12_HEAP_TYPE_READBACK, D3D12_RANGE, D3D12_RESOURCE_BARRIER,
        D3D12_RESOURCE_BARRIER_0, D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
        D3D12_RESOURCE_BARRIER_TYPE_TRANSITION, D3D12_RESOURCE_BARRIER_TYPE_UAV,
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_COPY_DEST,
        D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
        D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_TRANSITION_BARRIER,
        ID3D12CommandList, ID3D12Device5, ID3D12GraphicsCommandList4, ID3D12Resource,
    };
    use windows::core::Interface;

    let (device, _info) = with_facts(enginehook_contract::test_card::card().device());
    let device5: ID3D12Device5 = device.cast().expect("a DXR device");
    let align = |v: u64| (v + 255) & !255;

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
        flags: AccelGeometryFlags {
            opaque: true,
            no_duplicate_any_hit: false,
        },
        decode: AccelDecode::default(),
    })];
    let blas_flags =
        ACCEL_FLAG_PREFER_FAST_TRACE | ACCEL_FLAG_ALLOW_UPDATE | ACCEL_FLAG_ALLOW_COMPACTION;
    let mut descs = NativeDescs::new();
    let blas_size = descs
        .prebuild(&device5, &AccelInputs::BottomLevel(&geometries), blas_flags)
        .expect("the BLAS prebuild");
    assert!(
        blas_size.update_scratch > 0,
        "ALLOW_UPDATE answers an update scratch"
    );
    let tlas_inputs_size = descs
        .prebuild(
            &device5,
            &AccelInputs::TopLevel {
                instance_descs: 0x1000,
                count: 1,
            },
            ACCEL_FLAG_PREFER_FAST_TRACE,
        )
        .expect("the TLAS prebuild");

    // The arena: BLAS, its compacted copy (sized at the proven upper bound,
    // the prebuild max) and the TLAS at 256-aligned offsets.
    let blas_at = 256u64;
    let compact_at = blas_at + align(blas_size.result);
    let tlas_at = compact_at + align(blas_size.result);
    let arena_bytes = tlas_at + align(tlas_inputs_size.result);
    let arena = create_buffer(
        &device,
        D3D12_HEAP_TYPE_DEFAULT,
        D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        arena_bytes,
    )
    .expect("the arena");
    let base = unsafe { arena.GetGPUVirtualAddress() };
    let scratch_bytes = align(
        blas_size
            .scratch
            .max(blas_size.update_scratch)
            .max(tlas_inputs_size.scratch),
    );
    let scratch = create_buffer(
        &device,
        D3D12_HEAP_TYPE_DEFAULT,
        D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        scratch_bytes,
    )
    .expect("the scratch");
    let scratch_va = unsafe { scratch.GetGPUVirtualAddress() };

    let instances = create_buffer(
        &device,
        D3D12_HEAP_TYPE_UPLOAD,
        D3D12_RESOURCE_STATE_GENERIC_READ,
        D3D12_RESOURCE_FLAG_NONE,
        64,
    )
    .expect("the instance upload");
    let mut instance = [0u8; 64];
    for (i, value) in [
        1.0f32, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0,
    ]
    .iter()
    .enumerate()
    {
        instance[i * 4..i * 4 + 4].copy_from_slice(&value.to_le_bytes());
    }
    instance[48..52].copy_from_slice(&(7u32 | 0xFF << 24).to_le_bytes());
    instance[52..56].copy_from_slice(&(5u32 << 24).to_le_bytes());
    instance[56..64].copy_from_slice(&(base + blas_at).to_le_bytes());
    upload_bytes(&instances, &instance).expect("the instance lands");

    let queue = DirectQueue::create(&device).expect("the direct queue");
    let allocator = Allocator::<Direct>::create(&device).expect("the direct allocator");
    let mut list = List::<Direct>::create(&device, &allocator).expect("the direct list");
    list.reset(&allocator).expect("the list reopens");
    let list4: ID3D12GraphicsCommandList4 = list.raw().cast().expect("a DXR list");
    let uav_all = || D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
        Anonymous: D3D12_RESOURCE_BARRIER_0::default(),
        ..Default::default()
    };
    let transition = |resource: &ID3D12Resource, before, after| D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: std::mem::ManuallyDrop::new(Some(resource.clone())),
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
        ..Default::default()
    };
    // The title's compacted-size chain: the postbuild record is a default-heap
    // UAV buffer of 8-byte slots kept in UNORDERED_ACCESS (engine state 5); after
    // the batch a global UAV barrier, UA -> COPY_SOURCE (state 24),
    // CopyBufferRegion of each slot into the structure's own READBACK buffer, and
    // back.
    let postbuild = create_buffer(
        &device,
        D3D12_HEAP_TYPE_DEFAULT,
        D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        16 * 8,
    )
    .expect("the postbuild slots");
    let readback = create_buffer(
        &device,
        D3D12_HEAP_TYPE_READBACK,
        D3D12_RESOURCE_STATE_COPY_DEST,
        D3D12_RESOURCE_FLAG_NONE,
        8,
    )
    .expect("the compacted-size readback");
    let slot = 3u64;
    let blas = AccelBuild {
        dest: base + blas_at,
        inputs: AccelInputs::BottomLevel(&geometries),
        flags: blas_flags,
        source: 0,
        scratch: scratch_va,
        compacted_size: Some(unsafe { postbuild.GetGPUVirtualAddress() } + slot * 8),
    };
    descs.record_build(&list4, &blas).expect("the BLAS records");
    unsafe {
        list4.ResourceBarrier(&[uav_all()]);
        list4.ResourceBarrier(&[transition(
            &postbuild,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )]);
        list4.CopyBufferRegion(&readback, 0, &postbuild, slot * 8, 8);
        list4.ResourceBarrier(&[transition(
            &postbuild,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
            D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        )]);
    }
    // The title asks for postbuild info only on a full build.
    let refit = AccelBuild {
        flags: blas_flags | ACCEL_FLAG_PERFORM_UPDATE,
        source: base + blas_at,
        compacted_size: None,
        ..blas
    };
    descs
        .record_build(&list4, &refit)
        .expect("the refit records");
    unsafe { list4.ResourceBarrier(&[uav_all()]) };
    record_copy(&list4, base + compact_at, base + blas_at, CopyMode::Compact)
        .expect("the compaction records");
    unsafe { list4.ResourceBarrier(&[uav_all()]) };
    let tlas = AccelBuild {
        dest: base + tlas_at,
        inputs: AccelInputs::TopLevel {
            instance_descs: unsafe { instances.GetGPUVirtualAddress() },
            count: 1,
        },
        flags: ACCEL_FLAG_PREFER_FAST_TRACE,
        source: 0,
        scratch: scratch_va,
        compacted_size: None,
    };
    descs.record_build(&list4, &tlas).expect("the TLAS records");
    unsafe { list4.ResourceBarrier(&[uav_all()]) };
    // An emptied scene: the same node, scratch and instance buffer, no instances.
    let AccelInputs::TopLevel { instance_descs, .. } = tlas.inputs else { unreachable!() };
    let empty = AccelBuild { inputs: AccelInputs::TopLevel { instance_descs, count: 0 }, ..tlas };
    descs.record_build(&list4, &empty).expect("the empty TLAS records");
    unsafe { list4.ResourceBarrier(&[uav_all()]) };
    list.close().expect("the list closes");
    let submitted: ID3D12CommandList = list.raw().cast().expect("the list cast");
    queue
        .execute(&[Some(submitted)])
        .expect("the builds submit");
    let mut fence = queue.create_fence(&device).expect("the fence");
    fence.signal(1).expect("the signal");
    fence.wait_for(1, 30_000).expect("the fence is reached");
    let removed = unsafe { device.GetDeviceRemovedReason() };
    assert!(
        removed.is_ok(),
        "the device survived the builds: {removed:?}"
    );
    let mut mapped = std::ptr::null_mut();
    let read = D3D12_RANGE { Begin: 0, End: 8 };
    unsafe { readback.Map(0, Some(&read), Some(&mut mapped)) }.expect("the readback maps");
    let compacted = unsafe { (mapped as *const u64).read_unaligned() };
    unsafe { readback.Unmap(0, Some(&D3D12_RANGE::default())) };
    assert!(
        compacted > 0 && compacted <= blas_size.result,
        "the device's compacted size {compacted} fits the prebuild bound {}",
        blas_size.result
    );
    drop((vertices, instances, arena, scratch, postbuild, readback));
}
}

/// The rehydrate port on a real device.
#[test]
fn rehydrate_builds_with_allocator_scratch_reach_the_fence() {
    use crate::command::{Allocator, List};
    use crate::console::allocator_data::AllocatorData;
    use crate::queue::{Direct, DirectQueue};
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_BARRIER_0,
        D3D12_RESOURCE_BARRIER_TYPE_UAV, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE, ID3D12CommandList, ID3D12Device5,
        ID3D12GraphicsCommandList4,
    };
    use windows::core::Interface;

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
    let mut descs = NativeDescs::new();
    let inputs = AccelInputs::BottomLevel(&geometries);
    let answer = descs.prebuild(&device5, &inputs, flags).expect("the prebuild");
    let slot = (answer.result + 255) & !255;
    let structures = create_buffer(
        &device,
        D3D12_HEAP_TYPE_DEFAULT,
        D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        2 * slot,
    )
    .expect("the structures");
    let base = unsafe { structures.GetGPUVirtualAddress() };
    let mut data = AllocatorData::new(std::sync::Arc::new(
        crate::resource::alloc::Allocator::new(device.clone(), &info, Default::default()).expect("the memory"),
    ));

    let queue = DirectQueue::create(&device).expect("the direct queue");
    let allocator = Allocator::<Direct>::create(&device).expect("the direct allocator");
    let mut list = List::<Direct>::create(&device, &allocator).expect("the direct list");
    list.reset(&allocator).expect("the list reopens");
    let list4: ID3D12GraphicsCommandList4 = list.raw().cast().expect("a DXR list");
    let mut scratches = Vec::new();
    for k in 0..2 {
        let answer = descs.prebuild(&device5, &inputs, flags).expect("the prebuild");
        let scratch = data
            .reserve_scratch((answer.scratch.max(1) + 255) & !255, AS_ALIGNMENT)
            .expect("the scratch");
        assert_eq!(scratch.gpu_va % AS_ALIGNMENT, 0);
        let build = AccelBuild {
            dest: base + k * slot,
            inputs,
            flags,
            source: 0,
            scratch: scratch.gpu_va,
            compacted_size: None,
        };
        descs.record_build(&list4, &build).expect("the rehydrate build records");
        scratches.push(scratch.gpu_va);
    }
    assert_ne!(scratches[0], scratches[1], "each entry has its own scratch");
    let uav = D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_UAV,
        Anonymous: D3D12_RESOURCE_BARRIER_0::default(),
        ..Default::default()
    };
    unsafe { list4.ResourceBarrier(&[uav]) };
    list.close().expect("the list closes");
    let submitted: ID3D12CommandList = list.raw().cast().expect("the list cast");
    queue.execute(&[Some(submitted)]).expect("the builds submit");
    let mut fence = queue.create_fence(&device).expect("the fence");
    fence.signal(1).expect("the signal");
    fence.wait_for(1, 30_000).expect("the fence is reached");
    let removed = unsafe { device.GetDeviceRemovedReason() };
    assert!(removed.is_ok(), "the device survived the builds: {removed:?}");
    drop((vertices, structures, data));
}

/// A placer that records what it was given and answers `address`.
struct Recorded {
    address: u64,
    seen: Vec<[u8; 48]>,
}

impl TransformPlace for Recorded {
    fn place(&mut self, matrix: &[u8; 48]) -> Result<u64> {
        self.seen.push(*matrix);
        Ok(self.address)
    }
}

const SHIFT: [f32; 12] = [1.0, 0.0, 0.0, 5.0, 0.0, 1.0, 0.0, 6.0, 0.0, 0.0, 1.0, 7.0];

fn transformed(vertex_buffer: u64) -> AccelGeometry {
    let AccelGeometry::Triangles(mut t) = triangles(6, 12) else {
        unreachable!()
    };
    t.vertex_buffer = vertex_buffer;
    t.index = None;
    t.transform = Some(SHIFT);
    AccelGeometry::Triangles(t)
}

#[test]
fn a_build_transform_is_placed_once_and_named_by_its_address() {
    let geometries = [triangles(6, 12), transformed(0x1_0000)];
    let mut descs = NativeDescs::new();
    let mut place = Recorded { address: 0x40_0010, seen: Vec::new() };
    let desc = descs
        .build_desc_placed(&build(AccelInputs::BottomLevel(&geometries)), &mut place)
        .unwrap();
    // SAFETY: two descriptors written into the live buffer.
    let written = unsafe { std::slice::from_raw_parts(desc.Inputs.Anonymous.pGeometryDescs, 2) };
    // SAFETY: triangles arms.
    let (plain, moved) = unsafe { (written[0].Anonymous.Triangles, written[1].Anonymous.Triangles) };
    assert_eq!(plain.Transform3x4, 0);
    assert_eq!(moved.Transform3x4, 0x40_0010);
    assert_eq!(place.seen.len(), 1, "only the transformed geometry is placed");
    let floats: Vec<f32> = place.seen[0]
        .chunks_exact(4)
        .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
        .collect();
    assert_eq!(floats, SHIFT);
}

#[test]
fn an_unplaced_or_misplaced_transform_is_refused_by_name() {
    let geometries = [transformed(0x1_0000)];
    let mut descs = NativeDescs::new();
    let blas = build(AccelInputs::BottomLevel(&geometries));
    assert_eq!(shape(descs.build_desc(&blas)), "acceleration-transform-unplaced");
    let mut misaligned = Recorded { address: 0x40_0008, seen: Vec::new() };
    assert_eq!(
        shape(descs.build_desc_placed(&blas, &mut misaligned)),
        "acceleration-transform-address"
    );
    let mut null = Recorded { address: 0, seen: Vec::new() };
    assert_eq!(
        shape(descs.build_desc_placed(&blas, &mut null)),
        "acceleration-transform-address"
    );
}

#[test]
fn a_prebuild_marks_the_transform_non_null_and_aligned() {
    let geometries = [triangles(6, 12), transformed(0x1_0000), transformed(0x2_0000)];
    let mut descs = NativeDescs::new();
    let desc = descs.inputs(&AccelInputs::BottomLevel(&geometries), 0, None).unwrap();
    // SAFETY: three descriptors written into the live buffer.
    let written = unsafe { std::slice::from_raw_parts(desc.Anonymous.pGeometryDescs, 3) };
    // SAFETY: triangles arms.
    let addresses: Vec<u64> =
        written.iter().map(|g| unsafe { g.Anonymous.Triangles.Transform3x4 }).collect();
    assert_eq!(addresses[0], 0);
    for address in &addresses[1..] {
        assert!(*address != 0 && address % TRANSFORM_ALIGNMENT == 0, "{address:#x}");
    }
    assert_ne!(addresses[1], addresses[2]);
}

/// A transformed BLAS on a real device: the prebuild answers, the transform
/// is placed in console allocator data, the build records and reaches the
/// fence with the device alive.
#[test]
fn a_transformed_blas_builds_to_the_fence() {
    use crate::command::{Allocator, List};
    use crate::console::allocator_data::AllocatorData;
    use crate::queue::{Direct, DirectQueue};
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
        D3D12_RESOURCE_STATE_UNORDERED_ACCESS, ID3D12CommandList, ID3D12Device5,
        ID3D12GraphicsCommandList4,
    };
    use windows::core::Interface;

    struct Data<'a>(&'a mut AllocatorData);
    impl TransformPlace for Data<'_> {
        fn place(&mut self, matrix: &[u8; 48]) -> Result<u64> {
            self.0.place(matrix, TRANSFORM_ALIGNMENT).map_err(|shape| Error::Unsupported {
                step: Step::AccelerationStructure,
                shape,
            })
        }
    }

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
    let geometries = [transformed(unsafe { vertices.GetGPUVirtualAddress() })];
    let flags = ACCEL_FLAG_PREFER_FAST_TRACE;
    let mut descs = NativeDescs::new();
    let size = descs
        .prebuild(&device5, &AccelInputs::BottomLevel(&geometries), flags)
        .expect("the transformed prebuild");
    let dest = create_buffer(
        &device,
        D3D12_HEAP_TYPE_DEFAULT,
        D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE,
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        size.result,
    )
    .expect("the structure");
    let scratch = create_buffer(
        &device,
        D3D12_HEAP_TYPE_DEFAULT,
        D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        size.scratch.max(256),
    )
    .expect("the scratch");
    let queue = DirectQueue::create(&device).expect("the direct queue");
    let allocator = Allocator::<Direct>::create(&device).expect("the direct allocator");
    let mut list = List::<Direct>::create(&device, &allocator).expect("the direct list");
    list.reset(&allocator).expect("the list reopens");
    let list4: ID3D12GraphicsCommandList4 = list.raw().cast().expect("a DXR list");
    let mut data = AllocatorData::new(std::sync::Arc::new(
        crate::resource::alloc::Allocator::new(device.clone(), &info, Default::default()).expect("the memory"),
    ));
    let blas = AccelBuild {
        dest: unsafe { dest.GetGPUVirtualAddress() },
        inputs: AccelInputs::BottomLevel(&geometries),
        flags,
        source: 0,
        scratch: unsafe { scratch.GetGPUVirtualAddress() },
        compacted_size: None,
    };
    descs
        .record_build_placed(&list4, &blas, &mut Data(&mut data))
        .expect("the transformed BLAS records");
    assert_eq!(data.committed(), crate::console::allocator_data::BLOCK_BYTES);
    list.close().expect("the list closes");
    let submitted: ID3D12CommandList = list.raw().cast().expect("the list cast");
    queue.execute(&[Some(submitted)]).expect("the build submits");
    let mut fence = queue.create_fence(&device).expect("the fence");
    fence.signal(1).expect("the signal");
    fence.wait_for(1, 30_000).expect("the fence is reached");
    let removed = unsafe { device.GetDeviceRemovedReason() };
    assert!(removed.is_ok(), "the device survived the build: {removed:?}");
    // The GPU finished: the allocator's reset point frees the data.
    data.rewind();
    drop((vertices, dest, scratch));
}
