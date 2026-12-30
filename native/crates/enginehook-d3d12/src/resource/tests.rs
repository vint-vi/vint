//! Device-free checks of the heap table and the CPU-only block. Device tests
//! (create, upload, ready, destroy against a real adapter) are `#[ignore]`d.

use enginehook_contract::plan::Purpose;
use super::buffer::{class_for, resource_flags};
use crate::heap::HeapKind;
use super::cpu::CpuBlock;
use enginehook_contract::plan::BufferFlags;

#[test]
fn the_purpose_alone_picks_the_heap() {
    assert_eq!(class_for(Purpose::GpuOnly), Some(HeapKind::Default));
    assert_eq!(class_for(Purpose::Upload { persistent_map: true }), Some(HeapKind::GpuUpload));
    // Rewritten through its lock: DEFAULT memory fed by staging copies.
    assert_eq!(class_for(Purpose::Upload { persistent_map: false }), Some(HeapKind::Default));
    assert_eq!(class_for(Purpose::Readback), Some(HeapKind::Readback));
    assert!(class_for(Purpose::CpuOnly).is_none(), "no D3D12 object for CPU-only");
}

#[test]
fn buffer_flags_map_to_pc_bits_only() {
    let none = resource_flags(BufferFlags::default());
    assert_eq!(none.0, 0);
    let uav = resource_flags(BufferFlags { unordered_access: true, deny_shader_resource: false });
    assert_ne!(uav.0, 0);
}

#[test]
fn a_cpu_block_is_real_writable_ram() {
    let block = CpuBlock::new(4096).unwrap();
    assert_eq!(block.size(), 4096);
    // SAFETY: the block commits 4096 zeroed read/write bytes.
    unsafe {
        let p = block.as_ptr().cast::<u8>();
        assert_eq!(*p.add(4095), 0, "committed memory starts zeroed");
        *p.add(4095) = 7;
        assert_eq!(*p.add(4095), 7);
    }
    assert!(CpuBlock::new(0).is_err());
}

// ---- the staging ring on a real device -------------------------------------

use windows::Win32::Graphics::Direct3D12::{
    D3D12_RANGE, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST, ID3D12Device,
};

use super::buffer::committed_buffer;
use super::stage::SEGMENT_BYTES;
use super::upload::Uploader;

/// A host device. A machine without one cannot run these tests; a skip would
/// not be evidence, so it fails by name.
pub(crate) fn ring_test_device() -> ID3D12Device {
    enginehook_contract::test_card::warp().device()
}

/// Blocks the TEST (never the product) until the uploader's fence reaches
/// `value`. The open batch is submitted first, as an engine queue would.
pub(crate) fn wait_fence(uploader: &Uploader, value: u64) {
    uploader.flush().unwrap();
    use windows::Win32::Foundation::WAIT_OBJECT_0;
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
    // SAFETY: a fresh event handed to the fence and waited on once.
    unsafe {
        let event = CreateEventW(None, false, false, None).unwrap();
        let (fence, value) = uploader.proof_of(value);
        fence.SetEventOnCompletion(value, event).unwrap();
        assert_eq!(WaitForSingleObject(event, 20_000), WAIT_OBJECT_0, "the fence reached {value}");
        let _ = windows::Win32::Foundation::CloseHandle(event);
    }
}

/// An uploader for tests: overwrites need no engine binding (they never wait
/// on an engine queue).
pub(crate) fn bound_uploader(device: &ID3D12Device) -> Uploader {
    let direct = crate::queue::DirectQueue::create(device).unwrap();
    Uploader::new(device, &std::sync::Arc::new(direct)).unwrap()
}

/// Blocks the TEST until `fence` reaches `value`, bounded: false when not.
fn reached(fence: &windows::Win32::Graphics::Direct3D12::ID3D12Fence, value: u64, ms: u32) -> bool {
    use windows::Win32::Foundation::WAIT_OBJECT_0;
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
    // SAFETY: a fresh event handed to the fence and waited on once (never
    // closed: a timed-out wait leaves it armed).
    unsafe {
        let event = CreateEventW(None, false, false, None).unwrap();
        fence.SetEventOnCompletion(value, event).unwrap();
        WaitForSingleObject(event, ms) == WAIT_OBJECT_0
    }
}

#[test]
fn an_overwrite_waits_on_no_engine_queue() {
    let device = ring_test_device();
    let up = bound_uploader(&device);
    // An engine fence that never advances: an overwrite still completes.
    let stuck = engine_fence(&device);
    let first = up.record(up.lease(crate::resource::upload::Class::Visible).on(crate::resource::upload::Engine::Copy), |_| Ok(None)).unwrap();
    wait_fence(&up, first);
    let again = up.record_overwrite(up.lease(crate::resource::upload::Class::Visible).on(crate::resource::upload::Engine::Copy), |_| Ok(None)).unwrap();
    wait_fence(&up, again);
    // SAFETY: a live fence.
    assert_eq!(unsafe { stuck.GetCompletedValue() }, 0);
}

/// The live `STAGE_STALLED` interleaving (61.2 s): compute submission
/// 626 is handed to its queue waiting label L that a *later* direct
/// submission writes; an overwrite batch is recorded after 626 was handed
/// over; the direct submission then GPU-waits the batch and writes L. With
/// the batch behind compute 626 this was a cycle (626 -> L -> direct ->
/// batch -> 626). The batch now waits on no engine queue: all three finish.
#[test]
fn a_compute_submission_waiting_a_later_label_never_cycles_with_an_overwrite() {
    use crate::queue::{ComputeQueue, DirectQueue};
    let device = ring_test_device();
    let up = bound_uploader(&device);
    let compute = ComputeQueue::create(&device).unwrap();
    let direct = DirectQueue::create(&device).unwrap();
    let compute_fence = engine_fence(&device);
    let label = engine_fence(&device);
    let _release = crate::test_gpu_release::GpuWaitRelease::new(&device)
        .wait(&label, 1)
        .queue(compute.raw())
        .queue(direct.raw())
        .queue(up.timeline().queue_for_test(crate::resource::upload::Engine::Copy));
    // Compute 626: waits label L >= 1 (no writer handed over yet), signals 626.
    // SAFETY: live queues and fences; the GPU waits, the CPU does not.
    unsafe {
        compute.raw().Wait(&label, 1).unwrap();
        compute.raw().Signal(&compute_fence, 626).unwrap();
    }
    // The overwrite batch, recorded after 626 was handed over.
    let overwrite = up.record_overwrite(up.lease(crate::resource::upload::Class::Visible).on(crate::resource::upload::Engine::Copy), |_| Ok(None)).unwrap();
    // The direct submission: its upload wait, then its label write.
    let target = up.submit_open().unwrap();
    assert!(target >= overwrite, "the later submission waits the overwrite");
    // SAFETY: as above.
    unsafe {
        direct.raw().Wait(up.proof_of(target).0, target).unwrap();
        direct.raw().Signal(&label, 1).unwrap();
    }
    assert!(reached(up.proof_of(overwrite).0, overwrite, 5_000), "the overwrite completes: it waits on no engine queue");
    assert!(reached(&label, 1, 5_000), "the direct submission passes its upload wait");
    assert!(reached(&compute_fence, 626, 5_000), "compute 626 passes its label wait: no cycle");
}

#[test]
fn a_ring_held_by_unrecorded_leases_grows_past_the_bound() {
    use super::stage::MAX_STAGING;
    let device = ring_test_device();
    let up = bound_uploader(&device);
    let mut lease = up.lease(crate::resource::upload::Class::Visible).on(crate::resource::upload::Engine::Copy);
    // Held slices up to the bound, then one more: nothing in flight can free
    // room, so it gets a segment of its own.
    let _a = lease.alloc(MAX_STAGING / 2, 512).unwrap();
    let segments = up.ring_segments();
    let b = lease.alloc(MAX_STAGING / 2, 512).unwrap();
    assert_eq!(b.len(), MAX_STAGING / 2);
    assert_eq!(up.ring_segments(), segments + 1);
}

/// One engine object larger than the whole bound, on a drained ring: its own
/// segment of exactly its size, retired when its copy completes. A second
/// one while the first is not recorded yet gets its own too.
#[test]
fn one_request_past_the_bound_gets_its_own_segment_on_a_drained_ring() {
    use super::stage::MAX_STAGING;
    let device = ring_test_device();
    let up = bound_uploader(&device);
    let mut lease = up.lease(crate::resource::upload::Class::Visible).on(crate::resource::upload::Engine::Copy);
    let big = lease.alloc(MAX_STAGING + 1, 512).unwrap();
    assert_eq!(big.len(), MAX_STAGING + 1);
    assert_eq!(up.ring_segments(), 2, "the current segment and the dedicated one");
    let mut other = up.lease(crate::resource::upload::Class::Visible).on(crate::resource::upload::Engine::Copy);
    let second = other.alloc(MAX_STAGING + 1, 512).unwrap();
    assert_eq!(up.ring_segments(), 3, "the first is not recorded: no wait could free it");
    drop(second);
    drop(other);
    drop(big);
    let value = up.record(lease, |_| Ok(None)).unwrap();
    up.flush().unwrap();
    up.wait_copy(value, 5_000).unwrap();
    let mut again = up.lease(crate::resource::upload::Class::Visible).on(crate::resource::upload::Engine::Copy);
    let _small = again.alloc(512, 512).unwrap();
    assert_eq!(up.ring_segments(), 1, "the dedicated segment retired with its copy");
}

#[test]
fn ring_slices_reach_the_gpu_intact_and_are_reclaimed() {
    let device = ring_test_device();
    let up = bound_uploader(&device);
    let readback = committed_buffer(
        &device,
        windows::Win32::Graphics::Direct3D12::D3D12_HEAP_TYPE_READBACK,
        D3D12_RESOURCE_STATE_COPY_DEST,
        1024,
        D3D12_RESOURCE_FLAG_NONE,
    )
    .unwrap();
    let mut lease = up.lease(crate::resource::upload::Class::Visible).on(crate::resource::upload::Engine::Copy);
    let mut a = lease.alloc(256, 16).unwrap();
    let mut b = lease.alloc(512, 512).unwrap();
    assert_eq!(b.offset() % 512, 0);
    assert_eq!(b.gpu_va() - a.gpu_va(), b.offset() - a.offset(), "one buffer, linear");
    a.bytes_mut().fill(0xA5);
    b.bytes_mut().fill(0x5A);
    let dst = readback.clone();
    let value = up
        .record(lease, |list| {
            // SAFETY: the readback buffer and the ring outlive the recording.
            unsafe {
                list.raw().CopyBufferRegion(&dst, 0, a.resource(), a.offset(), 256);
                list.raw().CopyBufferRegion(&dst, 256, b.resource(), b.offset(), 512);
            }
            Ok(None)
        })
        .unwrap();
    wait_fence(&up, value);
    let mut mapped: *mut core::ffi::c_void = std::ptr::null_mut();
    let all = D3D12_RANGE { Begin: 0, End: 768 };
    // SAFETY: a readback buffer of 1024 bytes, mapped for the read below.
    unsafe {
        readback.Map(0, Some(&all), Some(&mut mapped)).unwrap();
        let got = std::slice::from_raw_parts(mapped.cast::<u8>(), 768);
        assert!(got[..256].iter().all(|&x| x == 0xA5));
        assert!(got[256..].iter().all(|&x| x == 0x5A));
        readback.Unmap(0, None);
    }
    // The fence passed: the whole ring is free again, so a full-size request
    // starts at offset 0 without growing.
    let mut again = up.lease(crate::resource::upload::Class::Visible).on(crate::resource::upload::Engine::Copy);
    let c = again.alloc(SEGMENT_BYTES, 512).unwrap();
    assert_eq!(c.offset(), 0, "reclaimed, not grown");
    assert_eq!(up.ring_segments(), 1);
}

#[test]
fn a_full_ring_grows_and_the_old_segment_retires_without_waiting() {
    let device = ring_test_device();
    let up = bound_uploader(&device);
    let mut lease = up.lease(crate::resource::upload::Class::Visible).on(crate::resource::upload::Engine::Copy);
    let _held = lease.alloc(SEGMENT_BYTES, 512).unwrap();
    assert_eq!(up.ring_segments(), 1);
    // Nothing is tagged yet: the next request cannot reclaim, so it grows.
    let grown = lease.alloc(4096, 512).unwrap();
    assert_eq!(up.ring_segments(), 2, "another segment is current, the full one is old");
    // A request bigger than any ring gets a dedicated segment of its own.
    let big = lease.alloc(SEGMENT_BYTES * 4, 512).unwrap();
    assert_eq!(up.ring_segments(), 3);
    assert_eq!(big.offset(), 0);
    let value = up.record(lease, |_| Ok(None)).unwrap();
    wait_fence(&up, value);
    drop(grown);
    // Everything completed: the next allocation retires both old segments.
    let mut next = up.lease(crate::resource::upload::Class::Visible).on(crate::resource::upload::Engine::Copy);
    next.alloc(16, 16).unwrap();
    assert_eq!(up.ring_segments(), 1, "no drained segment stays in flight");
}

#[test]
fn an_unsubmitted_lease_frees_its_slices_at_once() {
    let device = ring_test_device();
    let up = bound_uploader(&device);
    {
        let mut lease = up.lease(crate::resource::upload::Class::Visible).on(crate::resource::upload::Engine::Copy);
        lease.alloc(SEGMENT_BYTES, 512).unwrap();
    }
    let mut lease = up.lease(crate::resource::upload::Class::Visible).on(crate::resource::upload::Engine::Copy);
    assert_eq!(lease.alloc(SEGMENT_BYTES, 512).unwrap().offset(), 0);
    assert_eq!(up.ring_segments(), 1, "no growth: the dropped lease released its space");
}

#[test]
fn a_buffer_is_placed_by_the_allocator_and_returns_its_range_on_drop() {
    use enginehook_core::budget::MemoryUsage;
    use enginehook_contract::plan::BufferPlan;

    use super::buffer::HostBuffer;

    let allocator = super::alloc::tests::allocator();
    let before = allocator.local_bytes();
    let plan = |purpose| BufferPlan { size: 4096, stride: 0, flags: BufferFlags::default(), purpose };
    let gpu = HostBuffer::create(&allocator, &plan(Purpose::GpuOnly)).unwrap();
    assert!(gpu.mapped().is_null() && gpu.gpu_va() != 0);
    assert!(allocator.local_bytes() > before, "a default-heap block was made");
    let up = HostBuffer::create(&allocator, &plan(Purpose::Upload { persistent_map: true })).unwrap();
    up.copy_in(0, &[7u8; 16]).unwrap();
    assert!(HostBuffer::create(&allocator, &plan(Purpose::CpuOnly)).is_err());
    drop(gpu);
    drop(up);
    // One empty block per class stays spare; nothing grows past it.
    let again = HostBuffer::create(&allocator, &plan(Purpose::GpuOnly)).unwrap();
    drop(again);
}

fn engine_fence(device: &ID3D12Device) -> windows::Win32::Graphics::Direct3D12::ID3D12Fence {
    use windows::Win32::Graphics::Direct3D12::D3D12_FENCE_FLAG_NONE;
    // SAFETY: a plain fence create; the test signals it from the CPU.
    unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap()
}

#[test]
fn a_full_ring_waits_for_the_oldest_batch_and_a_stuck_gpu_is_a_named_stall() {
    use super::stage::MAX_STAGING;
    let device = ring_test_device();
    let up = bound_uploader(&device);
    let fence = engine_fence(&device);
    let _release = crate::test_gpu_release::GpuWaitRelease::new(&device).wait(&fence, 1).queue(up.timeline().queue_for_test(crate::resource::upload::Engine::Copy));
    // Half the bound held by a submitted batch the GPU cannot finish yet
    // (the test holds the upload queue on a fence not signalled).
    up.timeline().hold_for_test(crate::resource::upload::Engine::Copy, &fence, 1);
    let mut lease = up.lease(crate::resource::upload::Class::Visible).on(crate::resource::upload::Engine::Copy);
    let _held = lease.alloc(MAX_STAGING / 2, 512).unwrap();
    let busy = up.record(lease, |_| Ok(None)).unwrap();
    up.flush().unwrap();
    // The GPU does not progress within the bound: named, never a wait
    // without end.
    let stalled = up.stage_alloc_within(MAX_STAGING / 2, 512, 50).map(|_| ()).unwrap_err();
    assert_eq!(stalled.name(), "upload-ring-stalled");
    // The GPU progresses: the full ring waits for the batch, reclaims its
    // slices and fits the request.
    let late = fence.clone();
    let signaller = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(100));
        // SAFETY: a live fence.
        unsafe { late.Signal(1) }.unwrap();
    });
    let mut lease = up.lease(crate::resource::upload::Class::Visible).on(crate::resource::upload::Engine::Copy);
    let fitted = lease.alloc(MAX_STAGING / 2, 512);
    signaller.join().unwrap();
    assert!(fitted.is_ok(), "back-pressure, not a refusal");
    assert!(up.reached(busy));
}

/// Recording and submitting from many threads: every submission answers a
/// value already signalled, the answers seen by one thread never go down,
/// and every recorded value completes (signals ran in value order: a fence
/// refuses a lower value, which would stop the process).
#[test]
fn concurrent_submissions_signal_in_value_order_and_cover_every_record() {
    let device = ring_test_device();
    let up = std::sync::Arc::new(bound_uploader(&device));
    let threads: Vec<_> = (0..4)
        .map(|t| {
            let up = std::sync::Arc::clone(&up);
            std::thread::spawn(move || {
                let mut newest = 0;
                let mut recorded = Vec::new();
                for i in 0..200 {
                    recorded.push(up.record(up.lease(crate::resource::upload::Class::Visible).on(crate::resource::upload::Engine::Copy), |_| Ok(None)).unwrap());
                    if (i + t) % 3 == 0 {
                        let answer = up.timeline().submit_pending().unwrap();
                        assert!(answer >= newest, "a submission answered a lower value");
                        assert!(up.signalled() >= answer, "the answer is signalled");
                        assert!(answer >= *recorded.last().unwrap(), "the answer covers this thread's record");
                        newest = answer;
                    }
                }
                recorded
            })
        })
        .collect();
    let mut all: Vec<u64> = threads.into_iter().flat_map(|t| t.join().unwrap()).collect();
    all.sort_unstable();
    let last = *all.last().unwrap();
    wait_fence(&up, last);
    assert!(up.reached(last));
    assert_eq!(up.open_value(), 0);
}
