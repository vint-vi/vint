//! The range allocator and the block pool are pure and tested without a
//! device. The heap allocator runs on a real adapter (a
//! machine without one fails these by name, like the staging-ring tests).

use std::cell::Cell;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};

use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COMMON};

use super::pool::{self, BlockSource, Pool};
use super::range::{RANGE_BAD_ALIGNMENT, RANGE_FULL, RANGE_STALE, RANGE_ZERO_SIZE, RangeAllocator};
use super::{Allocator, AllocatorConfig, HeapKind};
use crate::device::DeviceInfo;
use crate::resource::buffer::buffer_desc;
use crate::resource::tests::ring_test_device;
use enginehook_core::budget::MemoryUsage;

const G: u64 = 256;
const MIB: u64 = 1 << 20;

// ---- range allocator -------------------------------------------------------

#[test]
fn zero_size_and_bad_alignment_are_refused() {
    let mut r = RangeAllocator::new(MIB, G).unwrap();
    assert_eq!(r.alloc(0, G).unwrap_err(), RANGE_ZERO_SIZE);
    assert_eq!(r.alloc(10, 3).unwrap_err(), RANGE_BAD_ALIGNMENT);
    assert_eq!(r.alloc(10, 0).unwrap_err(), RANGE_BAD_ALIGNMENT);
    assert!(RangeAllocator::new(0, G).is_err());
    assert!(RangeAllocator::new(MIB, 100).is_err());
    assert!(r.is_empty());
}

#[test]
fn sizes_round_up_to_the_granule_and_fill_exactly() {
    let mut r = RangeAllocator::new(4 * G, G).unwrap();
    let a = r.alloc(1, 1).unwrap();
    assert_eq!((a.offset, a.size), (0, G));
    let b = r.alloc(G + 1, 1).unwrap();
    assert_eq!((b.offset, b.size), (G, 2 * G));
    let c = r.alloc(G, 1).unwrap();
    assert_eq!(c.offset, 3 * G);
    assert_eq!(r.used(), 4 * G);
    assert_eq!(r.alloc(1, 1).unwrap_err(), RANGE_FULL);
    assert_eq!(r.largest_free_bound(), 0);
}

#[test]
fn free_coalesces_in_every_order() {
    for order in [[0, 1, 2], [2, 1, 0], [1, 0, 2], [0, 2, 1], [1, 2, 0], [2, 0, 1]] {
        let mut r = RangeAllocator::new(3 * MIB, G).unwrap();
        let ranges: Vec<_> = (0..3).map(|_| r.alloc(MIB, G).unwrap()).collect();
        assert_eq!(r.alloc(G, G).unwrap_err(), RANGE_FULL);
        for i in order {
            r.free(ranges[i].handle).unwrap();
        }
        assert!(r.is_empty());
        // Fully merged: one allocation of the whole capacity fits again.
        let all = r.alloc(3 * MIB, G).unwrap();
        assert_eq!((all.offset, all.size), (0, 3 * MIB), "order {order:?}");
    }
}

#[test]
fn alignment_is_respected_and_padding_is_reusable() {
    let mut r = RangeAllocator::new(16 * MIB, G).unwrap();
    let a = r.alloc(G, G).unwrap();
    assert_eq!(a.offset, 0);
    let big = r.alloc(MIB, 4 * MIB).unwrap();
    assert_eq!(big.offset % (4 * MIB), 0);
    assert_eq!(big.offset, 4 * MIB);
    // The padding before the aligned range is free and usable.
    let pad = r.alloc(2 * MIB, G).unwrap();
    assert!(pad.offset >= G && pad.offset + pad.size <= 4 * MIB);
    r.free(a.handle).unwrap();
    r.free(big.handle).unwrap();
    r.free(pad.handle).unwrap();
    assert!(r.is_empty());
    assert_eq!(r.alloc(16 * MIB, G).unwrap().size, 16 * MIB);
}

#[test]
fn alignment_that_cannot_fit_is_full_not_misaligned() {
    let mut r = RangeAllocator::new(MIB, G).unwrap();
    let _a = r.alloc(G, G).unwrap();
    assert_eq!(r.alloc(MIB - G, MIB).unwrap_err(), RANGE_FULL);
}

#[test]
fn stale_and_double_free_are_refused() {
    let mut r = RangeAllocator::new(MIB, G).unwrap();
    let a = r.alloc(G, G).unwrap();
    let b = r.alloc(G, G).unwrap();
    r.free(a.handle).unwrap();
    assert_eq!(r.free(a.handle).unwrap_err(), RANGE_STALE);
    // The node is reused by a new allocation: the old handle stays stale.
    let c = r.alloc(G, G).unwrap();
    assert_eq!(r.free(a.handle).unwrap_err(), RANGE_STALE);
    r.free(c.handle).unwrap();
    r.free(b.handle).unwrap();
    assert!(r.is_empty());
}

#[test]
fn fragmentation_then_full_recovery() {
    let mut r = RangeAllocator::new(1024 * G, G).unwrap();
    let all: Vec<_> = (0..1024).map(|_| r.alloc(G, G).unwrap()).collect();
    // Free every other range: 512 holes of one granule.
    for a in all.iter().step_by(2) {
        r.free(a.handle).unwrap();
    }
    assert_eq!(r.alloc(2 * G, G).unwrap_err(), RANGE_FULL, "no hole holds two granules");
    let mut again = Vec::new();
    for _ in 0..512 {
        again.push(r.alloc(G, G).unwrap());
    }
    assert_eq!(r.alloc(G, G).unwrap_err(), RANGE_FULL);
    for a in all.iter().skip(1).step_by(2) {
        r.free(a.handle).unwrap();
    }
    for a in &again {
        r.free(a.handle).unwrap();
    }
    assert!(r.is_empty());
    assert_eq!(r.alloc(1024 * G, G).unwrap().offset, 0);
}

#[test]
fn ranges_never_overlap_under_a_mixed_workload() {
    // A deterministic xorshift: sizes 1..40 granules, alignments 1..64.
    let mut s = 0x9E37_79B9_7F4A_7C15u64;
    let mut next = move || {
        s ^= s << 13;
        s ^= s >> 7;
        s ^= s << 17;
        s
    };
    let mut r = RangeAllocator::new(4096 * G, G).unwrap();
    let mut live: Vec<(u64, u64, super::range::RangeHandle)> = Vec::new();
    for _ in 0..4000 {
        if live.len() > 40 || (next() % 3 == 0 && !live.is_empty()) {
            let i = (next() as usize) % live.len();
            let (_, _, h) = live.swap_remove(i);
            r.free(h).unwrap();
        } else {
            let size = (1 + next() % 40) * G;
            let align = G << (next() % 7);
            if let Ok(a) = r.alloc(size, align) {
                assert_eq!(a.offset % align, 0);
                assert!(a.size >= size);
                assert!(a.offset + a.size <= r.capacity());
                for (o, s, _) in &live {
                    assert!(a.offset + a.size <= *o || *o + *s <= a.offset, "overlap");
                }
                live.push((a.offset, a.size, a.handle));
            }
        }
        assert_eq!(r.used(), live.iter().map(|l| l.1).sum::<u64>());
    }
    for (_, _, h) in live {
        r.free(h).unwrap();
    }
    assert!(r.is_empty());
    assert_eq!(r.alloc(4096 * G, G).unwrap().size, 4096 * G);
}

#[test]
fn the_free_bound_never_under_reports() {
    let mut r = RangeAllocator::new(MIB, G).unwrap();
    assert!(r.largest_free_bound() >= MIB);
    let a = r.alloc(300 * G, G).unwrap();
    assert!(r.largest_free_bound() >= MIB - a.size);
}

// ---- block pool (a fake block source) --------------------------------------

struct Fake {
    created: Cell<u32>,
    destroyed: Cell<u32>,
}

impl BlockSource for Fake {
    type Block = u32;
    fn create(&self) -> Result<u32, enginehook_contract::refusal::Refusal> {
        self.created.set(self.created.get() + 1);
        Ok(self.created.get())
    }
    fn destroyed(&self, _: &u32) {
        self.destroyed.set(self.destroyed.get() + 1);
    }
}

fn fake() -> Fake {
    Fake { created: Cell::new(0), destroyed: Cell::new(0) }
}

#[test]
fn the_pool_grows_by_blocks_and_reuses_free_room() {
    let src = fake();
    let pool = crate::locks::NativeMutex::new(&crate::locks::HEAP_POOL, Pool::<u32>::new(MIB, G, MIB / 4));
    // Each request is a quarter block: four per block.
    let mut live = Vec::new();
    for _ in 0..8 {
        live.push(pool::alloc(&pool, &src, MIB / 4, G).unwrap());
    }
    assert_eq!(src.created.get(), 2);
    let blocks: HashSet<u32> = live.iter().map(|l| l.1).collect();
    assert_eq!(blocks.len(), 2);
    // Free one in the first block and take it again: no third block.
    let (a, _) = live.remove(0);
    pool::free(&pool, &src, &a).unwrap();
    assert_eq!(pool.lock().unwrap().free_bytes(), MIB / 4, "the freed room is the pool's");
    let again = pool::alloc(&pool, &src, MIB / 4, G).unwrap();
    assert_eq!(pool.lock().unwrap().free_bytes(), 0);
    assert_eq!(src.created.get(), 2);
    assert_eq!(again.0.offset, a.offset);
}

#[test]
fn one_empty_block_is_kept_and_the_rest_are_released() {
    let src = fake();
    let pool = crate::locks::NativeMutex::new(&crate::locks::HEAP_POOL, Pool::<u32>::new(MIB, G, MIB / 4));
    let live: Vec<_> = (0..12).map(|_| pool::alloc(&pool, &src, MIB / 4, G).unwrap()).collect();
    assert_eq!(src.created.get(), 3);
    for (a, _) in &live {
        pool::free(&pool, &src, a).unwrap();
    }
    assert_eq!(src.destroyed.get(), 2, "three empty blocks: one spare stays");
    assert_eq!(pool.lock().unwrap().blocks(), 1);
    assert_eq!(pool.lock().unwrap().free_bytes(), MIB, "the released blocks' room is gone with them");
    // The spare is reused: no create churn.
    let _x = pool::alloc(&pool, &src, MIB / 4, G).unwrap();
    assert_eq!(src.created.get(), 3);
}

#[test]
fn a_request_above_a_quarter_block_is_not_a_pool_request() {
    let src = fake();
    let pool = crate::locks::NativeMutex::new(&crate::locks::HEAP_POOL, Pool::<u32>::new(MIB, G, MIB / 4));
    assert_eq!(pool::alloc(&pool, &src, MIB / 4 + G, G).unwrap_err(), pool::POOL_REQUEST_TOO_LARGE);
    assert_eq!(src.created.get(), 0);
}

#[test]
fn a_block_the_pool_does_not_keep_is_accounted_back() {
    // A granule no range allocator takes: the fresh block is refused.
    let src = fake();
    let pool = crate::locks::NativeMutex::new(&crate::locks::HEAP_POOL, Pool::<u32>::new(MIB, 3, MIB / 4));
    assert_eq!(pool::alloc(&pool, &src, G, 1).unwrap_err(), RANGE_BAD_ALIGNMENT);
    assert_eq!((src.created.get(), src.destroyed.get()), (1, 1));
    assert_eq!(pool.lock().unwrap().blocks(), 0);

    // A request the fresh block refuses: the block does not stay behind.
    let src = fake();
    let pool = crate::locks::NativeMutex::new(&crate::locks::HEAP_POOL, Pool::<u32>::new(MIB, G, MIB / 4));
    assert_eq!(pool::alloc(&pool, &src, G, 3).unwrap_err(), RANGE_BAD_ALIGNMENT);
    assert_eq!((src.created.get(), src.destroyed.get()), (1, 1));
    assert_eq!(pool.lock().unwrap().blocks(), 0);
    // The pool still serves the next request.
    pool::alloc(&pool, &src, G, G).unwrap();
    assert_eq!(pool.lock().unwrap().blocks(), 1);
}

#[test]
fn a_range_of_another_block_generation_is_a_stale_block() {
    let src = fake();
    let pool = crate::locks::NativeMutex::new(&crate::locks::HEAP_POOL, Pool::<u32>::new(MIB, G, MIB / 4));
    // Two blocks; the second empties while the first is the kept spare.
    let first: Vec<_> = (0..4).map(|_| pool::alloc(&pool, &src, MIB / 4, G).unwrap().0).collect();
    let second = pool::alloc(&pool, &src, MIB / 4, G).unwrap().0;
    for a in &first {
        pool::free(&pool, &src, a).unwrap();
    }
    pool::free(&pool, &src, &second).unwrap();
    assert_eq!(src.destroyed.get(), 1);
    // Its block left the pool: the handle names no live block.
    assert_eq!(pool::free(&pool, &src, &second).unwrap_err(), pool::POOL_STALE_BLOCK);
    // A block made in the same place is another generation.
    for _ in 0..4 {
        pool::alloc(&pool, &src, MIB / 4, G).unwrap();
    }
    let again = pool::alloc(&pool, &src, MIB / 4, G).unwrap().0;
    assert_eq!(again.block, second.block);
    assert_eq!(pool::free(&pool, &src, &second).unwrap_err(), pool::POOL_STALE_BLOCK);
}

#[test]
fn a_range_past_the_unit_space_is_refused_by_name() {
    use super::range::RANGE_TOO_LARGE;
    assert_eq!(RangeAllocator::new(1 << 31, 1).err(), Some(RANGE_TOO_LARGE));
    assert_eq!(RangeAllocator::new(G - 1, G).err(), Some(RANGE_ZERO_SIZE));
    assert!(RangeAllocator::new((1 << 31) - 1, 1).is_ok());
}

#[test]
fn a_stale_block_generation_is_refused() {
    let src = fake();
    let pool = crate::locks::NativeMutex::new(&crate::locks::HEAP_POOL, Pool::<u32>::new(MIB, G, MIB / 4));
    let a = pool::alloc(&pool, &src, G, G).unwrap().0;
    let b = pool::alloc(&pool, &src, MIB / 4, G).unwrap().0; // same block
    pool::free(&pool, &src, &a).unwrap();
    assert!(pool::free(&pool, &src, &a).is_err(), "double free");
    pool::free(&pool, &src, &b).unwrap();
}

#[test]
fn pools_are_safe_across_threads() {
    let src = Arc::new(Mutex::new(()));
    struct Sync1(Arc<Mutex<()>>);
    impl BlockSource for Sync1 {
        type Block = u32;
        fn create(&self) -> Result<u32, enginehook_contract::refusal::Refusal> {
            let _g = self.0.lock().unwrap();
            Ok(7)
        }
        fn destroyed(&self, _: &u32) {}
    }
    let pool = Arc::new(crate::locks::NativeMutex::new(&crate::locks::HEAP_POOL, Pool::<u32>::new(MIB, G, MIB / 4)));
    let threads: Vec<_> = (0..8)
        .map(|t| {
            let pool = pool.clone();
            let src = Sync1(src.clone());
            std::thread::spawn(move || {
                let mut mine = Vec::new();
                for i in 0..500u64 {
                    let (a, _) = pool::alloc(&pool, &src, G * (1 + (i + t) % 8), G).unwrap();
                    mine.push(a);
                    if mine.len() > 20 {
                        let a = mine.remove(0);
                        pool::free(&pool, &src, &a).unwrap();
                    }
                }
                for a in mine {
                    pool::free(&pool, &src, &a).unwrap();
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    assert_eq!(pool.lock().unwrap().blocks(), 1, "everything freed: one spare");
}

// ---- on a device -----------------------------------------------------------

pub(crate) fn allocator() -> Arc<Allocator> {
    let device = ring_test_device();
    let info = DeviceInfo::from_device(&device).unwrap();
    Arc::new(Allocator::new(device, &info, AllocatorConfig { block_bytes: 16 * MIB }).unwrap())
}

#[test]
fn placed_resources_share_heaps_and_local_bytes_follows_them() {
    let a = allocator();
    assert_eq!(a.local_bytes(), 0);
    let desc = buffer_desc(MIB, D3D12_RESOURCE_FLAG_NONE);
    let p1 = a.create_placed_resource(HeapKind::Default, &desc, D3D12_RESOURCE_STATE_COMMON, None).unwrap();
    let p2 = a.create_placed_resource(HeapKind::Default, &desc, D3D12_RESOURCE_STATE_COMMON, None).unwrap();
    let block = super::heaps::pool_block_bytes(16 * MIB, (HeapKind::Default, super::HeapCategory::Buffers, super::heaps::SizeClass::Medium));
    assert_eq!(a.local_bytes(), block, "two 1 MiB buffers, one block");
    assert_eq!(p1.allocation.heap().as_raw(), p2.allocation.heap().as_raw());
    assert_ne!(p1.allocation.offset(), p2.allocation.offset());
    assert_eq!(p1.allocation.offset() % (64 * 1024), 0);
    a.free_placed(p1).unwrap();
    a.free_placed(p2).unwrap();
    assert_eq!(a.local_bytes(), block, "the empty block is the spare");
    drop(a);
}

use windows::core::Interface;

#[test]
fn a_big_resource_gets_a_dedicated_heap_that_dies_with_it() {
    let a = allocator();
    let desc = buffer_desc(8 * MIB, D3D12_RESOURCE_FLAG_NONE);
    let p = a.create_placed_resource(HeapKind::Default, &desc, D3D12_RESOURCE_STATE_COMMON, None).unwrap();
    assert!(p.allocation.is_dedicated());
    assert_eq!(a.local_bytes(), 8 * MIB);
    a.free_placed(p).unwrap();
    assert_eq!(a.local_bytes(), 0);
}

#[test]
fn upload_and_readback_are_not_local_and_hold_buffers_only() {
    let a = allocator();
    let desc = buffer_desc(MIB, D3D12_RESOURCE_FLAG_NONE);
    let up = a.create_placed_resource(HeapKind::Upload, &desc, D3D12_RESOURCE_STATE_COMMON, None).unwrap();
    let rb = a.create_placed_resource(HeapKind::Readback, &desc, D3D12_RESOURCE_STATE_COMMON, None).unwrap();
    assert_eq!(a.local_bytes(), 0);
    let mut ptr = std::ptr::null_mut();
    // SAFETY: an upload-heap buffer is mappable.
    unsafe { up.resource.Map(0, None, Some(&mut ptr)).unwrap() };
    assert!(!ptr.is_null());
    // SAFETY: 1 MiB mapped.
    unsafe { ptr.cast::<u8>().write(0x5A) };
    // SAFETY: matches the Map above.
    unsafe { up.resource.Unmap(0, None) };
    let tex = windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_DESC {
        Dimension: windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: 64,
        Height: 64,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        ..Default::default()
    };
    let err = a.create_placed_resource(HeapKind::Upload, &tex, D3D12_RESOURCE_STATE_COMMON, None).err();
    assert_eq!(err.unwrap(), super::ALLOC_BUFFERS_ONLY);
    a.free_placed(up).unwrap();
    a.free_placed(rb).unwrap();
}

#[test]
fn textures_and_msaa_are_placed_aligned() {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        D3D12_RESOURCE_STATE_RENDER_TARGET,
    };
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
    let a = allocator();
    let mk = |count| D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: 256,
        Height: 256,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: count, Quality: 0 },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        ..Default::default()
    };
    let t = a.create_placed_resource(HeapKind::Default, &mk(1), D3D12_RESOURCE_STATE_RENDER_TARGET, None).unwrap();
    let m = a.create_placed_resource(HeapKind::Default, &mk(4), D3D12_RESOURCE_STATE_RENDER_TARGET, None).unwrap();
    assert_eq!(m.allocation.offset() % (4 * MIB), 0);
    assert_eq!(m.allocation.category(), super::HeapCategory::Msaa);
    a.free_placed(t).unwrap();
    a.free_placed(m).unwrap();
}

#[test]
fn gpu_upload_is_granted_or_refused_by_name() {
    let a = allocator();
    let desc = buffer_desc(MIB, D3D12_RESOURCE_FLAG_NONE);
    match a.create_placed_resource(HeapKind::GpuUpload, &desc, D3D12_RESOURCE_STATE_COMMON, None) {
        Ok(p) => {
            let key = (HeapKind::GpuUpload, super::HeapCategory::Buffers, super::heaps::SizeClass::Medium);
            assert_eq!(a.local_bytes(), super::heaps::pool_block_bytes(16 * MIB, key), "GPU upload memory is local video memory");
            a.free_placed(p).unwrap();
        }
        Err(e) => assert_eq!(e, super::ALLOC_GPU_UPLOAD_UNSUPPORTED),
    }
}

// ---- size classes, small placement, categories ------------------------------

#[test]
fn requests_go_to_the_small_or_medium_pool_by_size_or_get_their_own_heap() {
    use super::HeapCategory::{Accel, Buffers, Msaa, Textures, Written};
    use super::heaps::{SizeClass, size_class, size_class_shape};
    const KIB: u64 = 1024;
    let block = 64 * MIB;
    assert_eq!(size_class_shape(block), [(8 * MIB, 256 * KIB), (64 * MIB, 4 * MIB)]);
    assert_eq!(size_class(block, Textures, 20 * KIB, 4 * KIB), Some(SizeClass::Small));
    assert_eq!(size_class(block, Buffers, 64 * KIB, 64 * KIB), Some(SizeClass::Small));
    assert_eq!(size_class(block, Buffers, 256 * KIB, 64 * KIB), Some(SizeClass::Small));
    assert_eq!(size_class(block, Written, 320 * KIB, 64 * KIB), Some(SizeClass::Medium));
    assert_eq!(size_class(block, Textures, 4 * MIB, 64 * KIB), Some(SizeClass::Medium));
    assert_eq!(size_class(block, Buffers, 4 * MIB + 64 * KIB, 64 * KIB), None, "past 4 MiB: a heap of its own");
    // Streamed textures share blocks up to a quarter of one.
    assert_eq!(size_class(block, Textures, 16 * MIB, 64 * KIB), Some(SizeClass::Medium));
    assert_eq!(size_class(block, Textures, 16 * MIB + 64 * KIB, 64 * KIB), None);
    // Ray-tracing build memory shares blocks up to half of one.
    assert_eq!(size_class(block, Accel, 128 * KIB, 64 * KIB), Some(SizeClass::Small));
    assert_eq!(size_class(block, Accel, 28 * MIB, 64 * KIB), Some(SizeClass::Medium));
    assert_eq!(size_class(block, Accel, 32 * MIB + 64 * KIB, 64 * KIB), None);
    // MSAA never takes a small block: its 4 MiB placement would waste it.
    assert_eq!(size_class(block, Msaa, 64 * KIB, 4 * MIB), Some(SizeClass::Medium));
}

#[test]
fn only_small_single_sample_textures_without_rt_or_ds_ask_for_small_placement() {
    use super::heaps::small_placement_candidate;
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL,
        D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    };
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_BC7_UNORM, DXGI_SAMPLE_DESC};
    let tex = |w: u64, h: u32| D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: w,
        Height: h,
        DepthOrArraySize: 1,
        MipLevels: 5,
        Format: DXGI_FORMAT_BC7_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        ..Default::default()
    };
    assert!(small_placement_candidate(&tex(64, 64)));
    assert!(small_placement_candidate(&tex(512, 512)), "the device decides at this size");
    assert!(!small_placement_candidate(&tex(2048, 2048)));
    assert!(small_placement_candidate(&D3D12_RESOURCE_DESC { Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, ..tex(64, 64) }));
    assert!(!small_placement_candidate(&D3D12_RESOURCE_DESC { Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET, ..tex(64, 64) }));
    assert!(!small_placement_candidate(&D3D12_RESOURCE_DESC { Flags: D3D12_RESOURCE_FLAG_ALLOW_DEPTH_STENCIL, ..tex(64, 64) }));
    assert!(!small_placement_candidate(&D3D12_RESOURCE_DESC { SampleDesc: DXGI_SAMPLE_DESC { Count: 4, Quality: 0 }, ..tex(64, 64) }));
    assert!(!small_placement_candidate(&buffer_desc(4096, D3D12_RESOURCE_FLAG_NONE)));
}

#[test]
fn some_pools_have_smaller_blocks_and_take_the_same_requests() {
    use super::heaps::{HeapCategory, SizeClass, medium_max, pool_block_bytes, pool_index, pool_key, size_class_shape};
    const KIB: u64 = 1024;
    let block = super::heaps::DEFAULT_BLOCK_BYTES;
    let readback = pool_index(HeapKind::Readback, HeapCategory::Buffers, SizeClass::Medium);
    let buffers = pool_index(HeapKind::Default, HeapCategory::Buffers, SizeClass::Medium);
    let outputs = pool_index(HeapKind::Default, HeapCategory::Build, SizeClass::Medium);
    let little = [
        readback,
        pool_index(HeapKind::GpuUpload, HeapCategory::Buffers, SizeClass::Medium),
        pool_index(HeapKind::Default, HeapCategory::Msaa, SizeClass::Medium),
    ];
    for i in 0..=readback {
        let key = pool_key(i);
        let usual = size_class_shape(block)[key.2 as usize].0;
        assert_eq!(pool_block_bytes(block, key), if little.contains(&i) { 16 * MIB } else if i == buffers || i == outputs { 32 * MIB } else { usual }, "{key:?}");
    }
    // A multisampled target sits at 4 MiB steps: four in a block.
    assert!((16 * MIB).is_multiple_of(super::heaps::MSAA_ALIGN) && 16 * MIB / super::heaps::MSAA_ALIGN == 4);
    // Four of the largest requests fill one block; the next takes another.
    // The largest build output takes a whole block, empty or made for it.
    let whole = medium_max(block, HeapCategory::Build);
    assert_eq!(whole, pool_block_bytes(block, pool_key(outputs)));
    let mut range = super::range::RangeAllocator::new(whole, super::heaps::PLACEMENT_ALIGN).unwrap();
    assert!(range.largest_free_bound() >= whole);
    assert_eq!(range.alloc(whole, super::heaps::PLACEMENT_ALIGN).unwrap().offset, 0);
    let (bytes, largest) = (pool_block_bytes(block, pool_key(readback)), medium_max(block, HeapCategory::Buffers));
    let mut pool: Pool<u32> = Pool::new(bytes, 64 * KIB, largest);
    assert_eq!(pool.max_request(), 4 * MIB);
    pool.insert_and_alloc(1, largest, 64 * KIB).unwrap();
    for _ in 0..3 {
        assert!(pool.try_alloc(largest, 64 * KIB).unwrap().is_some());
    }
    assert!(pool.try_alloc(largest, 64 * KIB).unwrap().is_none());
    assert_eq!((pool.blocks(), pool.free_bytes()), (1, 0));
}

#[test]
fn a_large_buffer_goes_where_it_went_with_blocks_of_32_mib() {
    use super::heaps::{DEFAULT_BLOCK_BYTES, HeapCategory, SizeClass, pool_block_bytes, size_class};
    let place = 64 * 1024;
    // The limit follows the size class, not the pool's own block: 4 MiB is
    // still pooled and the next step still has a heap of its own.
    assert_eq!(size_class(DEFAULT_BLOCK_BYTES, HeapCategory::Buffers, 4 * MIB, place), Some(SizeClass::Medium));
    assert_eq!(size_class(DEFAULT_BLOCK_BYTES, HeapCategory::Buffers, 4 * MIB + place, place), None);
    let bytes = pool_block_bytes(DEFAULT_BLOCK_BYTES, (HeapKind::Default, HeapCategory::Buffers, SizeClass::Medium));
    let mut pool: Pool<u32> = Pool::new(bytes, place, 4 * MIB);
    pool.insert_and_alloc(1, 4 * MIB, place).unwrap();
    for _ in 0..7 {
        assert!(pool.try_alloc(4 * MIB, place).unwrap().is_some());
    }
    assert!(pool.try_alloc(4 * MIB, place).unwrap().is_none(), "eight fill a block");
}

#[test]
fn a_pool_takes_requests_up_to_its_limit_only() {
    let src = fake();
    let pool = crate::locks::NativeMutex::new(&crate::locks::HEAP_POOL, Pool::<u32>::new(MIB, G, MIB / 32));
    assert_eq!(pool.lock().unwrap().max_request(), MIB / 32);
    assert!(pool::alloc(&pool, &src, MIB / 32, G).is_ok());
    assert_eq!(pool::alloc(&pool, &src, MIB / 32 + G, G).unwrap_err(), pool::POOL_REQUEST_TOO_LARGE);
}

#[test]
fn churned_small_blocks_empty_and_go_back() {
    // Like-sized requests in small blocks: after a churn that frees most of
    // them, the emptied blocks are released (one spare stays) and the
    // pool's blocks stay close to what is allocated.
    let src = fake();
    let pool = crate::locks::NativeMutex::new(&crate::locks::HEAP_POOL, Pool::<u32>::new(MIB, G, MIB / 32));
    let mut live: Vec<_> = (0..256).map(|_| pool::alloc(&pool, &src, MIB / 32, G).unwrap()).collect();
    assert_eq!(src.created.get(), 8);
    // Keep the newest 32 (one block's worth), free the rest oldest first.
    for (a, _) in live.drain(..224) {
        pool::free(&pool, &src, &a).unwrap();
    }
    let stats = pool.lock().unwrap().stats();
    assert_eq!(stats.used_bytes, MIB);
    assert_eq!(stats.blocks, 2, "the live block and one spare");
    assert_eq!(src.destroyed.get(), 6);
    for (a, _) in live {
        pool::free(&pool, &src, &a).unwrap();
    }
}

#[test]
fn the_stats_name_blocks_a_few_ranges_keep() {
    // Two full blocks; all but one range of the first and all of the second
    // go back: the first is kept by its survivor, the second is the spare.
    let src = fake();
    let pool = crate::locks::NativeMutex::new(&crate::locks::HEAP_POOL, Pool::<u32>::new(MIB, G, MIB / 32));
    let live: Vec<_> = (0..64).map(|_| pool::alloc(&pool, &src, MIB / 32, G).unwrap()).collect();
    let full = pool.lock().unwrap().stats();
    assert_eq!((full.blocks, full.empty_blocks, full.sparse_blocks, full.sparse_free_bytes), (2, 0, 0, 0));
    for (a, _) in &live[1..] {
        pool::free(&pool, &src, a).unwrap();
    }
    let stats = pool.lock().unwrap().stats();
    assert_eq!((stats.blocks, stats.empty_blocks, stats.sparse_blocks), (2, 1, 1));
    assert_eq!(stats.sparse_free_bytes, MIB - MIB / 32);
}

#[test]
fn small_sampled_textures_are_placed_at_4_kib_when_the_device_grants_it() {
    use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D};
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_BC1_UNORM, DXGI_SAMPLE_DESC};
    let a = allocator();
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: 64,
        Height: 64,
        DepthOrArraySize: 1,
        MipLevels: 5,
        Format: DXGI_FORMAT_BC1_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        ..Default::default()
    };
    let t1 = a.create_placed_resource(HeapKind::Default, &desc, D3D12_RESOURCE_STATE_COMMON, None).unwrap();
    let t2 = a.create_placed_resource(HeapKind::Default, &desc, D3D12_RESOURCE_STATE_COMMON, None).unwrap();
    assert_eq!(t1.allocation.category(), super::HeapCategory::Textures);
    assert_eq!(t1.allocation.heap().as_raw(), t2.allocation.heap().as_raw(), "one small block");
    // SAFETY: a live resource.
    let placed = unsafe { t1.resource.GetDesc() };
    if placed.Alignment == super::heaps::SMALL_PLACEMENT_ALIGN {
        assert!(t1.allocation.size() < 64 * 1024, "a 4 KiB-placed texture takes less than 64 KiB");
        assert_eq!(t2.allocation.offset().abs_diff(t1.allocation.offset()), t1.allocation.size());
    } else {
        assert_eq!(t1.allocation.size(), 64 * 1024, "the device refused small placement");
    }
    a.free_placed(t1).unwrap();
    a.free_placed(t2).unwrap();
}

#[test]
fn gpu_written_memory_gets_its_own_heaps_apart_from_sampled_textures() {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_HEAP_TIER_2, D3D12_RESOURCE_STATE_RENDER_TARGET,
    };
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
    let device = ring_test_device();
    let tier2 = DeviceInfo::from_device(&device).unwrap().resource_heap_tier.0 >= D3D12_RESOURCE_HEAP_TIER_2.0;
    let a = allocator();
    let tex = |flags| D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: 256,
        Height: 256,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: flags,
        ..Default::default()
    };
    let rt = a.create_placed_resource(HeapKind::Default, &tex(D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET), D3D12_RESOURCE_STATE_RENDER_TARGET, None).unwrap();
    let sampled = a.create_placed_resource(HeapKind::Default, &tex(D3D12_RESOURCE_FLAG_NONE), D3D12_RESOURCE_STATE_COMMON, None).unwrap();
    let uav = a.create_placed_resource(HeapKind::Default, &buffer_desc(MIB, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS), D3D12_RESOURCE_STATE_COMMON, None).unwrap();
    let plain = a.create_placed_resource(HeapKind::Default, &buffer_desc(MIB, D3D12_RESOURCE_FLAG_NONE), D3D12_RESOURCE_STATE_COMMON, None).unwrap();
    assert_eq!(sampled.allocation.category(), super::HeapCategory::Textures);
    assert_eq!(plain.allocation.category(), super::HeapCategory::Buffers);
    if tier2 {
        assert_eq!(rt.allocation.category(), super::HeapCategory::Written);
        assert_eq!(uav.allocation.category(), super::HeapCategory::Written);
    } else {
        assert_eq!(rt.allocation.category(), super::HeapCategory::RtDs);
    }
    assert_ne!(rt.allocation.heap().as_raw(), sampled.allocation.heap().as_raw());
    assert_ne!(uav.allocation.heap().as_raw(), plain.allocation.heap().as_raw());
    let (rows, _) = a.stats();
    assert!(rows.iter().all(|r| r.used_bytes <= r.heap_bytes));
    for p in [rt, sampled, uav, plain] {
        a.free_placed(p).unwrap();
    }
}
