use super::*;

const GIB: u64 = 1 << 30;

fn segment(budget: u64, usage: u64) -> MemorySegment {
    MemorySegment {
        budget,
        usage,
        ..Default::default()
    }
}

fn video(local: MemorySegment, shared: MemorySegment) -> VideoMemory {
    VideoMemory { local, shared }
}

#[test]
fn the_budget_percentage_and_free_bytes_follow_the_card_segment() {
    let memory = video(segment(10 * GIB, 7 * GIB), segment(16 * GIB, 2 * GIB));
    assert_eq!(memory.used_percent(), 70);
    assert_eq!(memory.local_free(), 3 * GIB);
    assert_eq!(video(segment(0, 10), segment(0, 0)).used_percent(), 0);
    assert_eq!(video(segment(10, 20), segment(0, 0)).local_free(), 0);
    assert_eq!(video(segment(10, 12), segment(0, 0)).used_percent(), 120);
}

#[test]
fn written_card_memory_asks_for_a_high_priority_and_nothing_else_does() {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_HEAP_TYPE_GPU_UPLOAD, D3D12_HEAP_TYPE_UPLOAD, D3D12_MEMORY_POOL_L0,
        D3D12_MEMORY_POOL_UNKNOWN, D3D12_RESOURCE_FLAG_NONE,
    };
    let written = D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET;
    assert_eq!(
        written_priority(written, D3D12_HEAP_TYPE_DEFAULT, D3D12_MEMORY_POOL_UNKNOWN),
        Some(D3D12_RESIDENCY_PRIORITY_HIGH)
    );
    assert_eq!(
        written_priority(written, D3D12_HEAP_TYPE_CUSTOM, D3D12_MEMORY_POOL_L1),
        Some(D3D12_RESIDENCY_PRIORITY_HIGH)
    );
    assert_eq!(
        written_priority(written, D3D12_HEAP_TYPE_CUSTOM, D3D12_MEMORY_POOL_L0),
        None
    );
    assert_eq!(
        written_priority(written, D3D12_HEAP_TYPE_UPLOAD, D3D12_MEMORY_POOL_UNKNOWN),
        None
    );
    assert_eq!(
        written_priority(
            written,
            D3D12_HEAP_TYPE_GPU_UPLOAD,
            D3D12_MEMORY_POOL_UNKNOWN
        ),
        None
    );
    assert_eq!(
        written_priority(
            D3D12_RESOURCE_FLAG_NONE,
            D3D12_HEAP_TYPE_DEFAULT,
            D3D12_MEMORY_POOL_UNKNOWN
        ),
        None
    );
    let depth = D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL;
    assert_eq!(
        written_priority(depth, D3D12_HEAP_TYPE_DEFAULT, D3D12_MEMORY_POOL_UNKNOWN),
        Some(D3D12_RESIDENCY_PRIORITY_HIGH)
    );
    let uav = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
    assert_eq!(
        written_priority(uav, D3D12_HEAP_TYPE_DEFAULT, D3D12_MEMORY_POOL_UNKNOWN),
        Some(D3D12_RESIDENCY_PRIORITY_HIGH)
    );
}

#[test]
fn a_residency_request_with_no_object_is_refused_by_name() {
    let error = check_objects(Step::ResidencyPriority, 0).unwrap_err();
    assert_eq!(error.name(), "unsupported-shape");
    assert_eq!(error.step(), Step::ResidencyPriority);
    assert!(error.to_string().ends_with("unsupported shape residency-objects-empty"), "{error}");
    assert!(check_objects(Step::ResidencyPriority, 1).is_ok());
}
