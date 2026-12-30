use super::*;

/// A real device: a compactable BLAS is built, a `COMPACT` copy and a
/// `CLONE` copy are recorded into their own placed destinations, the
/// list is submitted and the queue's fence is reached. No device is
/// removed and no counter is cleared; the copy is recorded, never waited
/// for by this module.
#[test]
fn a_real_compact_and_clone_copy_reach_the_fence() {
    use crate::command::{Allocator, List};
    use crate::queue::{Direct, DirectQueue};
    use windows::Win32::Graphics::Direct3D12::ID3D12CommandList;
    use windows::core::Interface;

    let (device, info) = ray_device();
    let (_vertices, plan) = compactable_blas(&device);
    let source = Acceleration::create(&device, &info, &plan).expect("the BLAS");
    // The exact compacted size is a postbuild measurement this module does
    // not query (unported); the prebuild max is a proven upper bound, so the
    // copy is sized at it and still records for real.
    let max = source.size();
    let source = source.stating_compacted(max);
    let memory = std::sync::Arc::new(
        crate::resource::alloc::Allocator::new(device.clone(), &info, Default::default()).expect("the allocator"),
    );
    let compact =
        Acceleration::create_destination(&memory, &info, source.size(), source.build_flags())
            .expect("the compact destination");
    let clone =
        Acceleration::create_destination(&memory, &info, source.size(), source.build_flags())
            .expect("the clone destination");
    assert!(compact.is_copy_destination());
    assert_eq!(compact.size(), source.size());
    assert_eq!(clone.size(), source.size());
    let queue = DirectQueue::create(&device).expect("the direct queue");
    let allocator = Allocator::<Direct>::create(&device).expect("the direct allocator");
    let mut list = List::<Direct>::create(&device, &allocator).expect("the direct list");
    list.reset(&allocator).expect("the list reopens");
    // A destination is never built: the refusal is decided before the list
    // is touched, while the list is open.
    assert_eq!(
        unsupported(compact.build(list.raw())),
        "acceleration-copy-destination-build"
    );
    source.build(list.raw()).expect("the build records");
    source
        .copy_compacted(&compact, list.raw())
        .expect("the compact copy records");
    source
        .copy_clone(&clone, list.raw())
        .expect("the clone copy records");
    list.close().expect("the list closes");
    let submitted: ID3D12CommandList = list.raw().cast().expect("the list cast");
    queue
        .execute(&[Some(submitted)])
        .expect("the copies submit");
    let mut fence = queue.create_fence(&device).expect("the fence");
    fence.signal(1).expect("the signal");
    fence.wait_for(1, 30_000).expect("the fence is reached");
    assert_eq!(fence.completed().expect("the completed value"), 1);
}

#[test]
fn compact_copy_refuses_null_and_same_resource_by_name() {
    let allow_compact = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_COMPACTION;
    // Null or zero source and destination are refused before any record.
    assert_eq!(
        unsupported(check_copy(
            0,
            0x100,
            allow_compact,
            0x80,
            0x2000,
            0x100,
            CopyMode::Compact
        )),
        "acceleration-copy-buffer-null"
    );
    assert_eq!(
        unsupported(check_copy(
            0x1000,
            0,
            allow_compact,
            0x80,
            0x2000,
            0x100,
            CopyMode::Compact
        )),
        "acceleration-copy-buffer-null"
    );
    assert_eq!(
        unsupported(check_copy(
            0x1000,
            0x100,
            allow_compact,
            0x80,
            0,
            0x100,
            CopyMode::Compact
        )),
        "acceleration-copy-buffer-null"
    );
    assert_eq!(
        unsupported(check_copy(
            0x1000,
            0x100,
            allow_compact,
            0x80,
            0x2000,
            0,
            CopyMode::Compact
        )),
        "acceleration-copy-buffer-null"
    );
    // Same source and destination VA is refused.
    assert_eq!(
        unsupported(check_copy(
            0x1000,
            0x100,
            allow_compact,
            0x80,
            0x1000,
            0x100,
            CopyMode::Compact
        )),
        "acceleration-copy-same-resource"
    );
    // Compact on a source not built with ALLOW_COMPACTION is refused.
    assert_eq!(
        unsupported(check_copy(
            0x1000,
            0x100,
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_NONE,
            0x80,
            0x2000,
            0x100,
            CopyMode::Compact
        )),
        "acceleration-copy-mode"
    );
    // A destination short of the stated compacted size is refused.
    assert_eq!(
        unsupported(check_copy(
            0x1000,
            0x200,
            allow_compact,
            0x100,
            0x2000,
            0x80,
            CopyMode::Compact
        )),
        "acceleration-copy-destination-small"
    );
    // A distinct destination holding exactly the compacted size passes,
    // even though it is smaller than the source's prebuild max.
    assert!(
        check_copy(
            0x1000,
            0x200,
            allow_compact,
            0x100,
            0x2000,
            0x100,
            CopyMode::Compact
        )
        .is_ok()
    );
    // CLONE does not require ALLOW_COMPACTION on the source.
    assert!(
        check_copy(
            0x1000,
            0x100,
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_NONE,
            0,
            0x2000,
            0x100,
            CopyMode::Clone
        )
        .is_ok()
    );
    // A clone destination must hold the whole source: a smaller one is the
    // same named refusal, not a truncated copy.
    assert_eq!(
        unsupported(check_copy(
            0x1000,
            0x200,
            D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_NONE,
            0,
            0x2000,
            0x100,
            CopyMode::Clone
        )),
        "acceleration-copy-destination-small"
    );
}

/// The engine allocates its compact destination at the compacted size
/// (`record+0x20` sized from `record+0x38`), which is smaller than the
/// prebuild max: a `COMPACT` copy accepts exactly that block.
#[test]
fn compact_copy_accepts_a_compacted_destination() {
    let allow_compact = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_COMPACTION;
    // The compacted destination, one byte short of the prebuild max.
    assert!(
        check_copy(
            0x1000,
            0x4000,
            allow_compact,
            0x1800,
            0x2000,
            0x1800,
            CopyMode::Compact
        )
        .is_ok(),
        "the exact compacted capacity is enough"
    );
    // A block larger than the compacted size is enough too.
    assert!(
        check_copy(
            0x1000,
            0x4000,
            allow_compact,
            0x1800,
            0x2000,
            0x3800,
            CopyMode::Compact
        )
        .is_ok()
    );
    // One byte short of the compacted size is the named refusal.
    assert_eq!(
        unsupported(check_copy(
            0x1000,
            0x4000,
            allow_compact,
            0x1800,
            0x2000,
            0x17FF,
            CopyMode::Compact
        )),
        "acceleration-copy-destination-small"
    );
}

/// A `CLONE` writes the whole source structure, so it still requires the
/// prebuild max: a block that only holds the compacted size is refused.
#[test]
fn clone_copy_still_requires_the_prebuild_max() {
    let none = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_NONE;
    assert_eq!(
        unsupported(check_copy(
            0x1000,
            0x4000,
            none,
            0x1800,
            0x2000,
            0x1800,
            CopyMode::Clone
        )),
        "acceleration-copy-destination-small"
    );
    assert!(
        check_copy(
            0x1000,
            0x4000,
            none,
            0x1800,
            0x2000,
            0x4000,
            CopyMode::Clone
        )
        .is_ok(),
        "the prebuild max holds the whole structure"
    );
}

/// A compact source whose compacted size was never learned cannot size a
/// destination below its prebuild max: the missing measurement is the named
/// refusal, never a guessed capacity.
#[test]
fn compact_without_a_compacted_answer_is_refused() {
    let allow_compact = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_COMPACTION;
    assert_eq!(
        unsupported(check_copy(
            0x1000,
            0x4000,
            allow_compact,
            0,
            0x2000,
            0x1800,
            CopyMode::Compact
        )),
        "acceleration-copy-compacted-unknown"
    );
    // The prebuild max is a proven bound even when no compacted answer was
    // read, so that destination is accepted.
    assert!(
        check_copy(
            0x1000,
            0x4000,
            allow_compact,
            0,
            0x2000,
            0x4000,
            CopyMode::Compact
        )
        .is_ok()
    );
}

/// The destination-capacity rule the backend applies before it creates a
/// copy destination: a stated compacted size bounds a compactable source,
/// every other source is bounded by its whole prebuild max. The booking
/// itself lives in `D3d12Backend::acceleration_copy_destination`, so the
/// booked-plan tests sit with it in `resource/backend.rs`.
#[test]
fn the_destination_capacity_is_the_stated_compacted_size_or_the_max() {
    let allow_compact = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_ALLOW_COMPACTION;
    let none = D3D12_RAYTRACING_ACCELERATION_STRUCTURE_BUILD_FLAG_NONE;
    assert_eq!(destination_capacity(0x4000, 0x1800, allow_compact), 0x1800);
    assert_eq!(destination_capacity(0x4000, 0, allow_compact), 0x4000);
    assert_eq!(destination_capacity(0x4000, 0x1800, none), 0x4000);
    assert!(check_copy_destination(0x1800, 0x4000, 0x1800, allow_compact).is_ok());
    assert_eq!(
        check_copy_destination(0x1000, 0x4000, 0x1800, allow_compact),
        Err("acceleration-copy-destination-small")
    );
}

#[test]
fn copy_modes_decode_only_structure_to_structure_modes() {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_DESERIALIZE,
        D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_SERIALIZE,
        D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_VISUALIZATION_DECODE_FOR_TOOLS,
    };

    assert_eq!(
        CopyMode::from_d3d12(D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_CLONE).ok(),
        Some(CopyMode::Clone)
    );
    assert_eq!(
        CopyMode::from_d3d12(D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_COMPACT).ok(),
        Some(CopyMode::Compact)
    );
    assert_eq!(CopyMode::Clone.name(), "clone");
    assert_eq!(CopyMode::Compact.name(), "compact");
    assert_eq!(
        CopyMode::Clone.d3d12(),
        D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_CLONE
    );
    assert_eq!(
        CopyMode::Compact.d3d12(),
        D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_COMPACT
    );
    for mode in [
        D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_SERIALIZE,
        D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_DESERIALIZE,
        D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE_VISUALIZATION_DECODE_FOR_TOOLS,
        D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE(0x8000_0005u32 as i32),
    ] {
        assert_eq!(
            unsupported(CopyMode::from_d3d12(mode)),
            "acceleration-copy-mode"
        );
    }
}
