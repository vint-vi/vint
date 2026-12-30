//! A pool makes a new block only when no block has room (the guaranteed-fit
//! bound), and which heaps skip the creation zero fill.

use std::cell::Cell;

use windows::Win32::Graphics::Direct3D12::{D3D12_HEAP_FLAG_CREATE_NOT_ZEROED, D3D12_HEAP_FLAG_NONE};

use super::heaps::{Backing, not_zeroed};
use super::pool::{self, BlockSource, Pool};
use super::range::{RangeAllocator, guaranteed_bound};
use super::{HeapCategory, HeapKind};

const G: u64 = 256;
const MIB: u64 = 1 << 20;

struct Counted {
    created: Cell<u32>,
}

impl BlockSource for Counted {
    type Block = u32;
    fn create(&self) -> Result<u32, enginehook_contract::refusal::Refusal> {
        self.created.set(self.created.get() + 1);
        Ok(self.created.get())
    }
    fn destroyed(&self, _: &u32) {}
}

#[test]
fn a_block_at_the_guaranteed_bound_always_takes_the_request() {
    // A small deterministic generator: mixed sizes, alignments and frees.
    let mut seed = 0x2545_f491_4f6c_dd1du64;
    let mut next = move || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let mut r = RangeAllocator::new(4 * MIB, G).unwrap();
    let mut live = Vec::new();
    for _ in 0..4000 {
        if next() % 3 == 0 && !live.is_empty() {
            let i = (next() % live.len() as u64) as usize;
            r.free(live.swap_remove(i)).unwrap();
            continue;
        }
        let size = 1 + next() % (300 * G);
        let align = G << (next() % 4);
        let sure = guaranteed_bound(size, align, G).unwrap();
        let bound = r.largest_free_bound();
        match r.alloc(size, align) {
            Ok(range) => {
                assert_eq!(range.offset % align, 0);
                live.push(range.handle);
            }
            Err(_) => assert!(bound < sure, "bound {bound} reached {sure} but the request missed"),
        }
    }
}

#[test]
fn near_miss_blocks_do_not_make_a_new_block_while_one_has_room() {
    let src = Counted { created: Cell::new(0) };
    // 1 MiB blocks of 4096 units of 256 B; requests up to the whole block.
    let pool = crate::locks::NativeMutex::new(&crate::locks::HEAP_POOL, Pool::<u32>::new(MIB, G, MIB));
    let mut live = Vec::new();
    // Five blocks whose largest free range (1090 units) shares the bucket
    // of a 1100-unit request but is short of it: more than the near
    // candidates tried.
    for _ in 0..5 {
        live.push(pool::alloc(&pool, &src, (4096 - 1090) * G, G).unwrap());
    }
    // One block with 2000 free units.
    live.push(pool::alloc(&pool, &src, (4096 - 2000) * G, G).unwrap());
    assert_eq!(src.created.get(), 6);
    let (a, block) = pool::alloc(&pool, &src, 1100 * G, G).unwrap();
    assert_eq!(src.created.get(), 6, "the block with 2000 free units takes it");
    assert_eq!(block, 6);
    assert_eq!(a.offset, (4096 - 2000) * G);
}

#[test]
fn pool_blocks_and_written_once_dedicated_heaps_skip_the_zero_fill() {
    let all = [HeapCategory::Buffers, HeapCategory::Textures, HeapCategory::Written, HeapCategory::RtDs, HeapCategory::Msaa, HeapCategory::Accel, HeapCategory::Build];
    for class in [HeapKind::Default, HeapKind::Upload, HeapKind::GpuUpload, HeapKind::Readback] {
        for category in all {
            assert_eq!(not_zeroed(class, category, Backing::Pooled), D3D12_HEAP_FLAG_CREATE_NOT_ZEROED);
        }
    }
    for category in [HeapCategory::Textures, HeapCategory::RtDs, HeapCategory::Msaa] {
        assert_eq!(not_zeroed(HeapKind::Default, category, Backing::Dedicated), D3D12_HEAP_FLAG_CREATE_NOT_ZEROED);
    }
    for category in [HeapCategory::Buffers, HeapCategory::Written, HeapCategory::Accel, HeapCategory::Build] {
        assert_eq!(not_zeroed(HeapKind::Default, category, Backing::Dedicated), D3D12_HEAP_FLAG_NONE);
    }
    for class in [HeapKind::Upload, HeapKind::GpuUpload, HeapKind::Readback] {
        assert_eq!(not_zeroed(class, HeapCategory::Buffers, Backing::Dedicated), D3D12_HEAP_FLAG_NONE);
    }
}
