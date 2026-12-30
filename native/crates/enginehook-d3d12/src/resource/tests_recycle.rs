//! Reuse of retired small buffers ([`super::recycle`]): the shelf's policy
//! without a device; the reuse itself and its cost against a fresh placed
//! buffer on the shipped runtime's software device.

use std::sync::Arc;
use std::time::Instant;

use enginehook_contract::plan::{BufferFlags, BufferPlan, Purpose};
use enginehook_core::budget::MemoryUsage;

use super::alloc::{Allocator, AllocatorConfig};
use super::buffer::HostBuffer;
use super::recycle::{MAX_AGE, RECYCLE_MAX, RecycleKey, Recycler, Shelf, sole_reference};

const UPLOAD: Purpose = Purpose::Upload { persistent_map: true };

fn key(size: u64) -> RecycleKey {
    RecycleKey::of(size, Purpose::GpuOnly, BufferFlags::default()).unwrap()
}

fn plan(size: u64, purpose: Purpose) -> BufferPlan {
    BufferPlan { size, stride: 0, flags: BufferFlags::default(), purpose }
}

#[test]
fn only_small_gpu_read_persistent_upload_and_readback_shapes_have_a_key() {
    let none = BufferFlags::default();
    assert!(RecycleKey::of(4096, Purpose::GpuOnly, none).is_some());
    assert!(RecycleKey::of(RECYCLE_MAX, UPLOAD, none).is_some());
    assert!(RecycleKey::of(RECYCLE_MAX + 1, Purpose::GpuOnly, none).is_none(), "too large");
    assert!(RecycleKey::of(0, Purpose::GpuOnly, none).is_none());
    assert!(RecycleKey::of(4096, Purpose::Upload { persistent_map: false }, none).is_none(), "staging slots");
    assert!(RecycleKey::of(8, Purpose::Readback, none).is_some(), "a structure's compacted size");
    assert!(RecycleKey::of(RECYCLE_MAX + 1, Purpose::Readback, none).is_none(), "too large");
    assert!(RecycleKey::of(4096, Purpose::CpuOnly, none).is_none());
}

#[test]
fn a_take_answers_only_the_exact_shape_most_recent_first() {
    let mut shelf = Shelf::new(1 << 20, 16);
    let mut evicted = Vec::new();
    shelf.put(key(4096), 1, &mut |i| evicted.push(i)).unwrap();
    shelf.put(key(4096), 2, &mut |i| evicted.push(i)).unwrap();
    let uav = RecycleKey::of(4096, Purpose::GpuOnly, BufferFlags { unordered_access: true, ..Default::default() }).unwrap();
    assert_eq!(shelf.take(&uav), None, "other flags");
    assert_eq!(shelf.take(&key(4352)), None, "a larger buffer is never handed out");
    for other in [UPLOAD, Purpose::Readback] {
        assert_eq!(RecycleKey::of(4096, other, BufferFlags::default()).and_then(|k| shelf.take(&k)), None, "other purpose");
    }
    assert_eq!(shelf.take(&key(4096)), Some(2));
    assert_eq!(shelf.take(&key(4096)), Some(1));
    assert_eq!(shelf.take(&key(4096)), None);
    assert_eq!((shelf.bytes(), shelf.items()), (0, 0));
    assert!(evicted.is_empty());
}

#[test]
fn a_full_shelf_answers_the_buffer_back() {
    let mut shelf = Shelf::new(3 * 4096, 16);
    let mut evict = |_: u32| panic!("nothing is aged");
    for i in 0..3 {
        shelf.put(key(4096), i, &mut evict).unwrap();
    }
    assert_eq!(shelf.put(key(4096), 9, &mut evict), Err(9), "byte bound");
    let mut shelf = Shelf::new(1 << 30, 2);
    shelf.put(key(4096), 0, &mut evict).unwrap();
    shelf.put(key(8192), 1, &mut evict).unwrap();
    assert_eq!(shelf.put(key(4096), 9, &mut evict), Err(9), "item bound");
    assert_eq!(shelf.bytes(), 4096 + 8192);
}

#[test]
fn a_buffer_no_create_asks_for_ages_out() {
    let mut shelf = Shelf::new(u64::MAX, usize::MAX);
    let mut evicted = Vec::new();
    shelf.put(key(256), 0u64, &mut |i| evicted.push(i)).unwrap();
    // A busy shape, put and taken: only the idle one ages.
    for i in 1..=2 * MAX_AGE {
        shelf.put(key(512), i, &mut |i| evicted.push(i)).unwrap();
        assert_eq!(shelf.take(&key(512)), Some(i));
    }
    assert_eq!(evicted, vec![0]);
    assert_eq!((shelf.bytes(), shelf.items()), (0, 0));
}

#[test]
fn clear_hands_everything_back() {
    let mut shelf = Shelf::new(u64::MAX, usize::MAX);
    let mut evict = |_: u32| {};
    for i in 0..10 {
        shelf.put(key(256 * (1 + u64::from(i % 3))), i, &mut evict).unwrap();
    }
    let mut back = Vec::new();
    shelf.clear(&mut |i| back.push(i));
    back.sort_unstable();
    assert_eq!(back, (0..10).collect::<Vec<_>>());
    assert_eq!((shelf.bytes(), shelf.items()), (0, 0));
}

/// The linked shelf against a plain list, over a mixed run of puts and takes:
/// the same answers, the same bytes, and nothing kept past its age.
#[test]
fn a_mixed_run_matches_a_plain_list() {
    let mut shelf = Shelf::new(200 * 256, 64);
    let mut model: Vec<(u64, u64, u64)> = Vec::new(); // (size, item, tick)
    let (mut seed, mut tick) = (0x2545_F491_4F6C_DD1Du64, 0);
    let mut next = move |bound: u64| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed % bound
    };
    for item in 0..40_000u64 {
        // The largest shape is asked for rarely: its items age.
        let size = 256 * (1 + next(6));
        if next(2) == 0 {
            tick += 1;
            let mut evicted = Vec::new();
            let kept = shelf.put(key(size), item, &mut |i| evicted.push(i));
            for old in evicted {
                let (_, first, at) = model.remove(0);
                assert_eq!((old, at + MAX_AGE < tick), (first, true), "the oldest, past its age");
            }
            let full = model.len() >= 64 || model.iter().map(|m| m.0).sum::<u64>() + size > 200 * 256;
            assert_eq!(kept.is_err(), full);
            if !full {
                model.push((size, item, tick));
            }
        } else if size != 6 * 256 || next(500) == 0 {
            let at = model.iter().rposition(|m| m.0 == size);
            assert_eq!(shelf.take(&key(size)), at.map(|at| model.remove(at).1));
        }
        assert_eq!(shelf.items(), model.len());
        assert_eq!(shelf.bytes(), model.iter().map(|m| m.0).sum::<u64>());
    }
}

// ---- on the software device ------------------------------------------------

fn allocator() -> Arc<Allocator> {
    let device = super::alloc::tests_tight::shipped_runtime_device();
    let info = crate::device::DeviceInfo::from_device(&device).unwrap();
    Arc::new(Allocator::new(device, &info, AllocatorConfig::default()).unwrap())
}

#[test]
fn a_kept_buffer_comes_back_with_its_address_and_no_content() {
    let a = allocator();
    let recycler = Recycler::default();
    for purpose in [Purpose::GpuOnly, UPLOAD, Purpose::Readback] {
        let p = plan(20_000, purpose);
        let buffer = HostBuffer::create(&a, &p).unwrap();
        buffer.mark_written();
        let (resource, gpu_va, mapped) = (buffer.resource().clone(), buffer.gpu_va(), buffer.published_mapped());
        assert!(!sole_reference(buffer.resource()), "the test holds a second reference");
        let mut released = Vec::new();
        recycler.keep([buffer], &mut |b| released.push(b));
        let buffer = released.pop().expect("a shared reference is not kept");
        drop(resource);
        recycler.keep([buffer], &mut |b| released.push(b));
        assert!(released.is_empty());
        assert_eq!(recycler.bytes(), 20_000);
        let used = a.local_bytes();
        let again = recycler.take(&p).expect("the kept buffer");
        assert_eq!((again.gpu_va(), again.published_mapped()), (gpu_va, mapped));
        assert!(!again.written(), "a reused buffer holds no content");
        assert_eq!(a.local_bytes(), used, "the kept range was counted all along");
        assert!(recycler.take(&p).is_none());
    }
}

/// The cost the shelf saves: a fresh placed buffer (`GetResourceAllocationInfo`,
/// pool range, `CreatePlacedResource`, `GetGPUVirtualAddress`, `Map` on
/// upload memory) and its release (on the release thread in the product),
/// against a shelf take and keep. Prints ns per buffer.
///
/// `cargo test -p enginehook-d3d12 --lib resource::tests_recycle::bench -- --ignored --nocapture`
#[test]
#[ignore = "a measurement, not a check"]
fn bench_fresh_placed_buffer_against_the_shelf() {
    const N: usize = 2000;
    let a = allocator();
    let recycler = Recycler::with_bounds(u64::MAX, usize::MAX);
    for purpose in [Purpose::GpuOnly, UPLOAD] {
        for size in [4 * 1024, 16 * 1024, 64 * 1024] {
            let p = plan(size, purpose);
            let mut live = Vec::with_capacity(N);
            let t = Instant::now();
            for _ in 0..N {
                live.push(HostBuffer::create(&a, &p).unwrap());
            }
            let create = t.elapsed();
            let t = Instant::now();
            drop(live);
            let release = t.elapsed();
            let mut live: Vec<_> = (0..N).map(|_| HostBuffer::create(&a, &p).unwrap()).collect();
            let mut sink = |_: HostBuffer| panic!("the shelf holds the whole set");
            let t = Instant::now();
            recycler.keep(live.drain(..), &mut sink);
            let keep = t.elapsed();
            let t = Instant::now();
            for _ in 0..N {
                live.push(recycler.take(&p).unwrap());
            }
            let take = t.elapsed();
            let per = |d: std::time::Duration| d.as_nanos() / N as u128;
            eprintln!(
                "{purpose:?} {size:>6} B: create {} ns, release {} ns | shelf keep {} ns, take {} ns",
                per(create),
                per(release),
                per(keep),
                per(take)
            );
            drop(live);
        }
    }
}
