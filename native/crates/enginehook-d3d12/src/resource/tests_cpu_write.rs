//! A CPU-written buffer (`Purpose::Upload { persistent_map: false }`) on a
//! real device: DEFAULT memory, fenced staging slots, one copy per write.

use enginehook_contract::plan::{BufferFlags, BufferPlan, Purpose};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_HEAP_TYPE_READBACK, D3D12_RANGE, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST, ID3D12Resource,
};

use super::buffer::{HostBuffer, committed_buffer};
use super::cpu_write::{WRITE_EXTENT, WRITE_NOT_LOCKED, WRITE_RANGE, WRITE_RELOCKED, copy_len};
use super::tests::{bound_uploader, ring_test_device, wait_fence};
use super::upload::Uploader;
use crate::texture::cpu::SLOTS;

const SIZE: u64 = 4 * 1000;
const CPU_WRITTEN: Purpose = Purpose::Upload { persistent_map: false };

fn plan() -> BufferPlan {
    BufferPlan { size: SIZE, stride: 4, flags: BufferFlags { unordered_access: true, deny_shader_resource: false }, purpose: CPU_WRITTEN }
}

fn allocator_on(device: &windows::Win32::Graphics::Direct3D12::ID3D12Device) -> std::sync::Arc<super::alloc::Allocator> {
    use super::alloc::{Allocator, AllocatorConfig};
    let info = crate::device::DeviceInfo::from_device(device).unwrap();
    std::sync::Arc::new(Allocator::new(device.clone(), &info, AllocatorConfig { block_bytes: 16 << 20 }).unwrap())
}

fn read_back(up: &Uploader, buffer: &ID3D12Resource) -> Vec<u32> {
    let device = up.device().clone();
    let readback =
        committed_buffer(&device, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST, SIZE, D3D12_RESOURCE_FLAG_NONE).unwrap();
    let value = up
        .record(up.lease(crate::resource::upload::Class::Visible), |list| {
            // SAFETY: both buffers outlive the recording.
            unsafe { list.raw().CopyBufferRegion(&readback, 0, buffer, 0, SIZE) };
            Ok(None)
        })
        .unwrap();
    wait_fence(up, value);
    let mut ptr: *mut core::ffi::c_void = std::ptr::null_mut();
    let all = D3D12_RANGE { Begin: 0, End: SIZE as usize };
    // SAFETY: a readback buffer of SIZE bytes, mapped for the read.
    unsafe {
        readback.Map(0, Some(&all), Some(&mut ptr)).unwrap();
        let out = std::slice::from_raw_parts(ptr.cast::<u32>(), (SIZE / 4) as usize).to_vec();
        readback.Unmap(0, None);
        out
    }
}

#[test]
fn a_cpu_written_buffer_is_default_memory_fed_by_one_copy_per_write() {
    let device = ring_test_device();
    let up = bound_uploader(&device);
    let allocator = allocator_on(&device);
    let buffer = HostBuffer::create(&allocator, &plan()).unwrap();
    assert!(buffer.mapped().is_null(), "the buffer itself is not CPU-visible");
    let write = buffer.cpu().expect("a CPU-written buffer has staging slots");
    assert_eq!(buffer.published_mapped(), write.mapped());
    let mut slots = Vec::new();
    for frame in 0..(SLOTS as u32 + 2) {
        let ptr = write.lock(&up).unwrap();
        slots.push(ptr);
        for i in 0..(SIZE / 4) as usize {
            // SAFETY: inside the locked slot of SIZE bytes.
            unsafe { (ptr as *mut u32).add(i).write_unaligned(frame << 16 | i as u32) };
        }
        let value = write.commit(&up, buffer.resource()).unwrap();
        wait_fence(&up, value);
        let got = read_back(&up, buffer.resource());
        assert_eq!((got[0], got[999]), (frame << 16, frame << 16 | 999), "write {frame} landed whole");
    }
    // The writes rotate through every slot; completed copies free them.
    assert_eq!(slots[0], slots[SLOTS]);
    assert!(slots[..SLOTS].windows(2).all(|w| w[0] != w[1]));
}

/// The copy role on the upload direct queue (`queue_layout`): its lists are
/// direct ones and the same writes land.
#[test]
fn copy_work_lands_on_a_direct_queue_too() {
    let device = ring_test_device();
    super::queue_layout::FORCED.set(Some(super::queue_layout::CopyQueueAsked::Direct));
    let up = bound_uploader(&device);
    super::queue_layout::FORCED.set(None);
    let allocator = allocator_on(&device);
    let buffer = HostBuffer::create(&allocator, &plan()).unwrap();
    let write = buffer.cpu().expect("a CPU-written buffer has staging slots");
    for frame in 0..3u32 {
        let ptr = write.lock(&up).unwrap();
        for i in 0..(SIZE / 4) as usize {
            // SAFETY: inside the locked slot of SIZE bytes.
            unsafe { (ptr as *mut u32).add(i).write_unaligned(frame << 16 | i as u32) };
        }
        let value = write.commit(&up, buffer.resource()).unwrap();
        wait_fence(&up, value);
        let got = read_back(&up, buffer.resource());
        assert_eq!((got[0], got[999]), (frame << 16, frame << 16 | 999), "write {frame} landed whole");
    }
}

/// CPU only: the copy's length is the writer's stated extent, else the
/// lock's range; an extent past the lock's range is refused by name.
#[test]
fn the_copy_carries_the_written_extent_else_the_lock_range() {
    assert_eq!(copy_len(2_211_840, None), Ok(2_211_840), "no extent: the lock's range");
    assert_eq!(copy_len(2_211_840, Some(4 * 1234)), Ok(4 * 1234), "the written indices only");
    assert_eq!(copy_len(2_211_840, Some(0)), Ok(0), "nothing stored: no copy");
    assert_eq!(copy_len(2_211_840, Some(2_211_840)), Ok(2_211_840));
    assert_eq!(copy_len(64, Some(68)), Err(WRITE_EXTENT));
}

/// GPU: a write with a stated extent copies just its prefix; the bytes past
/// it keep the previous write's content; an empty write records nothing;
/// a lock range past the buffer is refused.
#[test]
fn a_written_extent_copies_only_its_prefix() {
    let device = ring_test_device();
    let up = bound_uploader(&device);
    let allocator = allocator_on(&device);
    let buffer = HostBuffer::create(&allocator, &plan()).unwrap();
    let write = buffer.cpu().unwrap();
    let fill = |tag: u32| {
        let ptr = write.lock(&up).unwrap();
        for i in 0..(SIZE / 4) as usize {
            // SAFETY: inside the locked slot of SIZE bytes.
            unsafe { (ptr as *mut u32).add(i).write_unaligned(tag << 16 | i as u32) };
        }
    };
    fill(1);
    wait_fence(&up, write.commit(&up, buffer.resource()).unwrap());
    fill(2);
    let value = write.commit_written(&up, buffer.resource(), Some(4 * 10)).unwrap().expect("a copy");
    wait_fence(&up, value);
    let got = read_back(&up, buffer.resource());
    assert_eq!((got[0], got[9], got[10], got[999]), (2 << 16, 2 << 16 | 9, 1 << 16 | 10, 1 << 16 | 999));
    write.lock(&up).unwrap();
    assert_eq!(write.commit_written(&up, buffer.resource(), Some(0)), Ok(None), "nothing stored");
    write.lock(&up).unwrap();
    assert_eq!(write.commit_written(&up, buffer.resource(), Some(SIZE + 4)), Err(WRITE_EXTENT));
    assert_eq!(write.lock_range(&up, SIZE + 4).map_err(|f| f.refusal), Err(WRITE_RANGE));
    assert_eq!(write.lock_range(&up, 0).map_err(|f| f.refusal), Err(WRITE_RANGE));
}

#[test]
fn a_write_never_takes_a_slot_a_recorded_copy_still_reads() {
    let device = ring_test_device();
    let up = bound_uploader(&device);
    let allocator = allocator_on(&device);
    let buffer = HostBuffer::create(&allocator, &plan()).unwrap();
    let write = buffer.cpu().unwrap();
    // Copies recorded, the batch never submitted: every slot is read.
    let mut taken = Vec::new();
    for _ in 0..SLOTS {
        taken.push(write.lock(&up).unwrap());
        write.commit(&up, buffer.resource()).unwrap();
    }
    taken.sort_unstable();
    taken.dedup();
    assert_eq!(taken.len(), SLOTS, "each in-flight copy keeps its own slot");
    // The next lock waits for the oldest copy (submitting the open batch).
    let ptr = write.lock(&up).unwrap();
    assert!(taken.contains(&ptr));
    write.commit(&up, buffer.resource()).unwrap();
}

#[test]
fn cpu_write_misuse_is_refused_by_name() {
    let device = ring_test_device();
    let up = bound_uploader(&device);
    let allocator = allocator_on(&device);
    let buffer = HostBuffer::create(&allocator, &plan()).unwrap();
    let write = buffer.cpu().unwrap();
    assert_eq!(write.commit(&up, buffer.resource()), Err(WRITE_NOT_LOCKED));
    write.lock(&up).unwrap();
    assert_eq!(write.lock(&up).map_err(|f| f.refusal), Err(WRITE_RELOCKED));
    // A persistently mapped upload buffer has no staging slots.
    let mapped = HostBuffer::create(&allocator, &BufferPlan { purpose: Purpose::Upload { persistent_map: true }, ..plan() }).unwrap();
    assert!(mapped.cpu().is_none() && !mapped.mapped().is_null());
}

#[test]
fn a_rewrite_is_not_ordered_behind_a_pending_load_into_another_buffer() {
    use windows::Win32::Graphics::Direct3D12::D3D12_FENCE_FLAG_NONE;
    let device = ring_test_device();
    let up = bound_uploader(&device);
    let allocator = allocator_on(&device);
    let buffer = HostBuffer::create(&allocator, &plan()).unwrap();
    let write = buffer.cpu().unwrap();
    // First content, so the next copy is an overwrite.
    write.lock(&up).unwrap();
    let first = write.commit(&up, buffer.resource()).unwrap();
    wait_fence(&up, first);
    // A load into another buffer that never lands, and a copy held behind it.
    let other = HostBuffer::create(&allocator, &BufferPlan { purpose: Purpose::GpuOnly, ..plan() }).unwrap();
    // SAFETY: a plain fence create on a live device.
    let fence = unsafe { device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    super::loads::tests::disk(&up, &fence);
    let whole = super::upload::Region::WHOLE;
    up.timeline().loading(enginehook_contract::plan::LoadLane::Buffers, 1, other.resource(), whole);
    let behind = up.record(up.lease_for(other.resource(), whole, super::upload::Class::Streamed).on(super::upload::Engine::Copy), |_| Ok(None)).unwrap();
    // The rewrites run without the disk, and so does the wait for a free slot
    // once every one was used.
    let mut second = 0;
    for _ in 0..SLOTS * 2 {
        write.lock(&up).unwrap();
        second = write.commit(&up, buffer.resource()).unwrap();
    }
    assert!(second > behind);
    wait_fence(&up, second);
    assert!(!up.reached(behind), "the held copy has not run");
}
