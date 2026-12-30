//! The per-allocator upload data: placement, growth and rewind.

use super::*;
use crate::device::DeviceInfo;
use crate::resource::alloc::AllocatorConfig;
use enginehook_core::budget::MemoryUsage;
use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATE_COMMON;
use windows::core::Interface;

/// Empty blocks on WARP (never the real GPU: placement, growth and
/// retirement are bookkeeping plus creates), and the memory they come from.
fn data() -> (AllocatorData, Arc<Allocator>) {
    let device = crate::texture::gpu_detile::tests::warp_device();
    let info = DeviceInfo::from_device(&device).unwrap();
    let memory = Arc::new(Allocator::new(device, &info, AllocatorConfig { block_bytes: 64 << 20 }).unwrap());
    (AllocatorData::new(Arc::clone(&memory)), memory)
}

#[test]
fn placements_are_aligned_distinct_and_reused_after_rewind() {
    let (mut data, _memory) = data();
    let a = data.place(&[1; 48], 16).unwrap();
    let b = data.place(&[2; 4], 16).unwrap();
    let c = data.place(&[3; 48], 16).unwrap();
    assert!(a % 16 == 0 && b % 16 == 0 && c % 16 == 0);
    assert_eq!(b, a + 48);
    assert_eq!(c, b + 16);
    assert_eq!(data.committed(), BLOCK_BYTES);
    data.rewind();
    assert_eq!(data.place(&[4; 48], 16).unwrap(), a);
    assert_eq!(data.committed(), BLOCK_BYTES, "rewind keeps the block");
}

/// The bytes of the first block at `offset`.
fn placed(data: &AllocatorData, offset: u64) -> [u8; SAME_BYTES] {
    // SAFETY: inside the first block's mapping (the callers placed there).
    unsafe { data.blocks[0].cpu.add(offset as usize).cast::<[u8; SAME_BYTES]>().read_unaligned() }
}

#[test]
fn the_same_words_are_placed_once_until_the_rewind() {
    let (mut data, _memory) = data();
    let words = [1, 2, 3, 4, 5, 6, 7, 8];
    let first = data.place_same(&words, 4).unwrap();
    let used = data.blocks[0].used;
    let again = data.place_same(&words, 4).unwrap();
    assert_eq!((again.resource.as_raw(), again.offset), (first.resource.as_raw(), first.offset));
    assert_eq!(data.blocks[0].used, used, "named again: nothing is stored");
    data.place(&[9; 48], 16).unwrap();
    assert_eq!(data.place_same(&words, 4).unwrap().offset, first.offset, "other bytes placed meanwhile do not move them");
    assert_eq!(placed(&data, first.offset), words);

    let other = [8, 7, 6, 5, 4, 3, 2, 1];
    let second = data.place_same(&other, 4).unwrap();
    assert_ne!(second.offset, first.offset, "other words get a place of their own");
    assert_eq!((placed(&data, first.offset), placed(&data, second.offset)), (words, other));
    // Kept words at an offset the asked alignment does not divide are placed anew.
    data.place(&[9; 4], 4).unwrap();
    let odd = data.place_same(&words, 4).unwrap();
    assert_eq!(data.place_same(&words, 16).unwrap().offset % 16, 0);
    assert_eq!(odd.offset % 4, 0);

    // The rewind frees every range: what is placed first takes the old
    // places, so the words named after it must be stored again.
    data.rewind();
    data.place(&vec![0xEE; data.blocks[0].bytes as usize / 2], 4).unwrap();
    let after = data.place_same(&other, 4).unwrap();
    assert_eq!(placed(&data, after.offset), other, "a rewind forgets the kept words");
    assert_eq!(placed(&data, second.offset), [0xEE; SAME_BYTES], "their old place holds other bytes now");

    assert_eq!(data.place_same(&words, 0).err(), Some(SHAPE));
    assert_eq!(data.place_same(&words, 24).err(), Some(SHAPE));
}

#[test]
fn a_full_block_grows_and_a_large_request_gets_its_own() {
    let (mut data, _memory) = data();
    let big = vec![0u8; BLOCK_BYTES as usize - 16];
    data.place(&big, 16).unwrap();
    data.place(&[0; 48], 16).unwrap();
    assert_eq!(data.committed(), 2 * BLOCK_BYTES);
    let large = vec![0u8; BLOCK_BYTES as usize + 1];
    data.place(&large, 16).unwrap();
    assert_eq!(data.committed(), 4 * BLOCK_BYTES);
}

#[test]
fn bad_shapes_are_refused_by_name() {
    let (mut data, _memory) = data();
    assert_eq!(data.place(&[], 16), Err(SHAPE));
    assert_eq!(data.place(&[0; 4], 0), Err(SHAPE));
    assert_eq!(data.place(&[0; 4], 24), Err(SHAPE));
    assert_eq!(data.committed(), 0, "a refusal places nothing");
}

#[test]
fn outputs_are_reserved_in_default_blocks_and_reused_after_rewind() {
    let (mut data, _memory) = data();
    let a = data.reserve(36, 4).unwrap();
    let b = data.reserve(12, 256).unwrap();
    assert_eq!(b.gpu_va, a.gpu_va + 256);
    assert_eq!(a.resource.as_raw(), b.resource.as_raw(), "one block");
    assert_eq!(data.output_committed(), OUTPUT_BLOCK_BYTES);
    assert_eq!(data.committed(), 0, "outputs are not upload data");
    data.rewind();
    assert_eq!(data.reserve(8, 4).unwrap().gpu_va, a.gpu_va);
    let large = data.reserve(OUTPUT_BLOCK_BYTES + 1, 4).unwrap();
    assert_ne!(large.resource.as_raw(), a.resource.as_raw());
    assert_eq!(data.output_committed(), 3 * OUTPUT_BLOCK_BYTES);
    assert!(matches!(data.reserve(0, 4), Err(SHAPE)));
    assert!(matches!(data.reserve(u64::MAX, 4), Err(SHAPE)), "a block size past 64 bits");
}

#[test]
fn scratch_never_shares_an_output_block_and_shares_the_count() {
    let (mut data, _memory) = data();
    let output = data.reserve(64, 256).unwrap();
    let a = data.reserve_scratch(1000, 256).unwrap();
    let b = data.reserve_scratch(8, 256).unwrap();
    assert_ne!(a.resource.as_raw(), output.resource.as_raw(), "scratch blocks are their own");
    assert_eq!(a.resource.as_raw(), b.resource.as_raw());
    assert!(a.gpu_va % 256 == 0 && b.gpu_va == a.gpu_va + 1024);
    assert_eq!(data.output_committed(), 2 * OUTPUT_BLOCK_BYTES, "one count for both");
    data.rewind();
    assert_eq!(data.reserve_scratch(8, 256).unwrap().gpu_va, a.gpu_va);
}

/// No bound of our own: whole blocks of the granule for any length, only a
/// size past 64 bits is a shape (the host refuses a block it cannot commit).
#[test]
fn block_sizes_grow_with_the_request_and_only_overflow_is_refused() {
    assert_eq!(block_size(1, BLOCK_BYTES), Ok(BLOCK_BYTES));
    assert_eq!(block_size(BLOCK_BYTES + 1, BLOCK_BYTES), Ok(2 * BLOCK_BYTES));
    assert_eq!(block_size(3 << 30, OUTPUT_BLOCK_BYTES), Ok(3 << 30), "past the old 2 GiB bound");
    assert_eq!(block_size(u64::MAX, OUTPUT_BLOCK_BYTES), Err(SHAPE));
}

#[test]
fn a_block_ages_only_through_unused_resets() {
    let (mut used, mut idle) = (5, 0);
    assert!(age(&mut used, &mut idle));
    assert_eq!((used, idle), (0, 0), "used this generation: idle run cleared");
    for n in 1..IDLE_REWINDS {
        assert!(age(&mut used, &mut idle));
        assert_eq!(idle, n);
    }
    assert!(!age(&mut used, &mut idle), "released after IDLE_REWINDS unused resets");
}

#[test]
fn unused_blocks_are_released_after_idle_resets_and_used_ones_kept() {
    let (mut data, _memory) = data();
    let big = vec![0u8; BLOCK_BYTES as usize - 16];
    data.place(&big, 16).unwrap();
    data.place(&[0; 48], 16).unwrap();
    data.reserve(64, 16).unwrap();
    data.reserve_scratch(64, 16).unwrap();
    assert_eq!(data.committed(), 2 * BLOCK_BYTES);
    assert_eq!(data.output_committed(), 2 * OUTPUT_BLOCK_BYTES);
    data.rewind();
    assert_eq!(data.output_committed(), 0, "output and scratch blocks go back at once");
    // Every later generation uses one small placement: only block 0.
    for _ in 0..IDLE_REWINDS {
        data.place(&[0; 48], 16).unwrap();
        data.rewind();
    }
    assert_eq!(data.committed(), BLOCK_BYTES, "the unused upload block is released");
    // Growth after a release starts again cleanly.
    data.reserve(64, 16).unwrap();
    assert_eq!(data.output_committed(), OUTPUT_BLOCK_BYTES);
}

/// A decode-output block sat at the GPU address of a booked buffer destroyed
/// 100 ms earlier, and the address check, which did not know the block, named
/// the destroyed buffer. Every block is a live range of the check for as long
/// as its allocator holds it.
#[cfg(feature = "diagnostics")]
#[test]
fn every_block_is_a_live_range_of_the_address_check_until_it_is_dropped() {
    let (mut data, _memory) = data();
    let placed = data.place(&[7; 48], 16).unwrap();
    let output = data.reserve(1500, 256).unwrap();
    let scratch = data.reserve_scratch(4096, 256).unwrap();
    for address in [placed, output.gpu_va, output.gpu_va + 1499, scratch.gpu_va] {
        assert!(crate::measure::va_check::is_live(address), "{address:#x}");
    }
    let (output_at, scratch_at) = (output.resource.as_raw() as usize, scratch.resource.as_raw() as usize);
    assert!(crate::measure::va_check::holds_resource(output_at) && crate::measure::va_check::holds_resource(scratch_at));
    drop(data);
    // The check forgets a block when its owner drops it (the reservations'
    // own references keep the objects, so the pointers are not reused yet).
    assert!(!crate::measure::va_check::holds_resource(output_at) && !crate::measure::va_check::holds_resource(scratch_at));
}

/// A block goes to another allocator only after the reset of the one that had
/// it, and for either use; a closed list nobody submits changes nothing.
#[test]
fn a_block_is_another_allocators_only_after_the_reset() {
    let (mut one, memory) = data();
    let mut two = AllocatorData::new(Arc::clone(&memory));
    let first = one.reserve(64, 256).unwrap().gpu_va;
    let other = two.reserve(64, 256).unwrap().gpu_va;
    assert_ne!(other, first, "still in use");
    one.rewind();
    assert_eq!(memory.idle_build_bytes(), OUTPUT_BLOCK_BYTES);
    assert_eq!(two.reserve_scratch(64, 256).unwrap().gpu_va, first);
    assert_eq!(memory.idle_build_bytes(), 0);
    assert_ne!(one.reserve(64, 256).unwrap().gpu_va, first, "now the other's");
    drop(one);
    assert_eq!(memory.idle_build_bytes(), OUTPUT_BLOCK_BYTES, "an allocator that goes gives its own back");
}

/// Past the limit a recording gets its own ranges again from its first one,
/// never another recording's, however their calls alternate.
#[test]
fn a_recording_past_the_limit_writes_only_its_own_ranges_again() {
    let (mut data, _memory) = data();
    data.records(1);
    let other = data.reserve(1000, 256).unwrap().gpu_va;
    data.records(2);
    let first = data.reserve(1000, 256).unwrap().gpu_va;
    assert_eq!(first, other + 1024, "the same block, after the other's");
    let scratch = data.reserve_scratch(64, 256).unwrap().gpu_va;
    assert!(!data.start_again(2), "not enough taken");
    while data.outputs.taken < RECORDING_BYTES {
        data.reserve(OUTPUT_BLOCK_BYTES / 2, 256).unwrap();
    }
    let held = data.output_committed();
    assert!(!data.start_again(1), "the last ranges are not its own");
    assert!(data.start_again(2));
    assert_eq!(data.reserve(1000, 256).unwrap().gpu_va, first);
    assert_eq!(data.reserve_scratch(64, 256).unwrap().gpu_va, scratch);
    assert!(!data.start_again(2), "counted anew");
    // The first one asks again in between: the second starts after it.
    data.records(1);
    let between = data.reserve(1000, 256).unwrap().gpu_va;
    data.records(2);
    while data.outputs.taken < RECORDING_BYTES {
        data.reserve(OUTPUT_BLOCK_BYTES / 2, 256).unwrap();
    }
    assert!(data.start_again(2));
    let after = data.reserve(1000, 256).unwrap().gpu_va;
    assert!(after != between && after != first, "neither the other's nor its own older one");
    assert!(data.output_committed() <= held + OUTPUT_BLOCK_BYTES, "no more blocks but for the shift");
    data.rewind();
    assert_eq!(data.output_committed(), 0);
}

/// The blocks come from the allocator's pools (no committed create); one
/// nobody took through a whole round of the reserve thread frees its range,
/// and a block of its own size is never kept.
#[test]
fn blocks_nobody_takes_go_back_to_the_pool() {
    let (mut data, memory) = data();
    let first = data.reserve_scratch(64, 256).unwrap().gpu_va;
    let heaps = memory.local_bytes();
    data.rewind();
    memory.tend_build_blocks();
    assert_eq!(memory.idle_build_bytes(), OUTPUT_BLOCK_BYTES, "it came in this round");
    data.reserve(OUTPUT_BLOCK_BYTES + 1, 256).unwrap();
    data.rewind();
    assert_eq!(memory.idle_build_bytes(), OUTPUT_BLOCK_BYTES, "the larger one is not kept");
    memory.free_retired();
    memory.tend_build_blocks();
    assert_eq!(memory.idle_build_bytes(), 0);
    assert_eq!(data.reserve(64, 256).unwrap().gpu_va, first, "the freed range is used again");
    assert_eq!(memory.local_bytes(), heaps, "one build heap served every block");
}

/// Not a check, a measurement on WARP: one output block the old way (a
/// committed create and its release) against the pooled one. WARP shows the
/// call cost only, not the video-memory allocation of a real adapter.
#[test]
#[ignore = "bench"]
fn bench_committed_against_pooled_output_blocks() {
    use windows::Win32::Graphics::Direct3D12::{D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS};
    const N: u32 = 200;
    let (_data, memory) = data();
    let device = memory.device().clone();
    let warm = memory.create_build_buffer(OUTPUT_BLOCK_BYTES, D3D12_RESOURCE_STATE_COMMON).unwrap();
    memory.free_placed(warm).unwrap();
    let start = std::time::Instant::now();
    for _ in 0..N {
        drop(
            crate::resource::buffer::committed_buffer(
                &device,
                D3D12_HEAP_TYPE_DEFAULT,
                D3D12_RESOURCE_STATE_COMMON,
                OUTPUT_BLOCK_BYTES,
                D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            )
            .unwrap(),
        );
    }
    let committed = start.elapsed() / N;
    let mut calling = std::time::Duration::ZERO;
    for _ in 0..N {
        let start = std::time::Instant::now();
        let placed = memory.create_build_buffer(OUTPUT_BLOCK_BYTES, D3D12_RESOURCE_STATE_COMMON).unwrap();
        memory.free_later([placed]);
        calling += start.elapsed();
        memory.free_retired();
    }
    println!("committed create+release {committed:?}, pooled create+free_later {:?}", calling / N);
}
