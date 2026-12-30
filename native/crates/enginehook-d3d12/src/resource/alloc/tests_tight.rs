//! Tight buffer placement.
//!
//! The device tests run on the Agility SDK runtime the product ships
//! (`vendor/agility-sdk`, the one the app's build script copies beside the
//! binary): Windows' own answers tier 0. WARP grants no tight placement on
//! either, so they need the card.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_FLAG_ALLOW_CROSS_ADAPTER, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, D3D12_RESOURCE_FLAG_NONE,
    D3D12_RESOURCE_STATE_COMMON, ID3D12Device,
};
use windows::core::Interface;

use super::heaps::{HeapCategory, PLACEMENT_ALIGN, SMALL_PLACEMENT_ALIGN, TIGHT_BUFFER_ALIGN, min_align, tight_candidate};
use super::{Allocator, AllocatorConfig, HeapKind};
use crate::device::DeviceOpen;
use crate::heap::RESOURCE_FLAG_USE_TIGHT_ALIGNMENT;
use crate::resource::buffer::buffer_desc;

const MIB: u64 = 1 << 20;

/// The software device on the shipped runtime.
pub(crate) fn shipped_runtime_device() -> ID3D12Device {
    enginehook_contract::test_card::warp().shipped(env!("AGILITY_TEST_DIR")).device()
}

fn tight_allocator() -> Allocator {
    let device = enginehook_contract::test_card::card().shipped(env!("AGILITY_TEST_DIR")).device();
    let open = DeviceOpen::from_device(device.clone()).unwrap();
    let info = open.info();
    assert!(info.heap_facts.tight_buffers, "this device grants no tight buffer placement on the shipped runtime");
    Allocator::new(device, info, AllocatorConfig { block_bytes: 16 * MIB }).unwrap()
}

#[test]
fn only_buffer_pool_buffers_are_tight_candidates() {
    let plain = buffer_desc(20_000, D3D12_RESOURCE_FLAG_NONE);
    assert!(tight_candidate(true, HeapCategory::Buffers, &plain));
    assert!(!tight_candidate(false, HeapCategory::Buffers, &plain), "the device decides");
    assert!(!tight_candidate(true, HeapCategory::Written, &plain), "written buffers share 64 KiB pools");
    let aligned = windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_DESC { Alignment: PLACEMENT_ALIGN, ..plain };
    assert!(!tight_candidate(true, HeapCategory::Buffers, &aligned), "an alignment of its own is kept");
    let cross = buffer_desc(20_000, D3D12_RESOURCE_FLAG_ALLOW_CROSS_ADAPTER);
    assert!(!tight_candidate(true, HeapCategory::Buffers, &cross), "cross-adapter stays at 64 KiB");
}

#[test]
fn buffer_pools_take_the_tight_granule_only_when_granted() {
    for class in [HeapKind::Default, HeapKind::Upload, HeapKind::GpuUpload, HeapKind::Readback] {
        assert_eq!(min_align(class, HeapCategory::Buffers, true), TIGHT_BUFFER_ALIGN);
        assert_eq!(min_align(class, HeapCategory::Buffers, false), PLACEMENT_ALIGN);
    }
    assert_eq!(min_align(HeapKind::Default, HeapCategory::Textures, true), SMALL_PLACEMENT_ALIGN);
    assert_eq!(min_align(HeapKind::Default, HeapCategory::Written, true), PLACEMENT_ALIGN);
}

enginehook_contract::test_card::card_test! {
because "WARP grants no tight buffer placement";
fn small_buffers_are_placed_tight_one_resource_each() {
    let a = tight_allocator();
    assert!(a.tight_buffers());
    let desc = buffer_desc(20_000, D3D12_RESOURCE_FLAG_NONE);
    let placed: Vec<_> = (0..8)
        .map(|_| a.create_placed_resource(HeapKind::Default, &desc, D3D12_RESOURCE_STATE_COMMON, None).unwrap())
        .collect();
    let heap = placed[0].allocation.heap().as_raw();
    let mut offsets = Vec::new();
    for p in &placed {
        assert_eq!(p.allocation.heap().as_raw(), heap, "all in one pool block");
        assert_eq!(p.allocation.size(), 20_000u64.next_multiple_of(TIGHT_BUFFER_ALIGN));
        assert_eq!(p.allocation.offset() % TIGHT_BUFFER_ALIGN, 0);
        // SAFETY: a live resource.
        let (va, flags) = unsafe { (p.resource.GetGPUVirtualAddress(), p.resource.GetDesc().Flags) };
        assert_eq!(va % TIGHT_BUFFER_ALIGN, 0, "a CBV/AS-usable base address");
        assert_ne!(flags.0 & RESOURCE_FLAG_USE_TIGHT_ALIGNMENT.0, 0);
        offsets.push(p.allocation.offset());
    }
    offsets.sort_unstable();
    assert!(offsets.windows(2).all(|w| w[1] - w[0] < PLACEMENT_ALIGN), "packed under 64 KiB: {offsets:?}");
    for p in placed {
        a.free_placed(p).unwrap();
    }
}
}

enginehook_contract::test_card::card_test! {
because "WARP grants no tight buffer placement";
fn cpu_visible_and_uav_buffers_place_tight_too() {
    let a = tight_allocator();
    let desc = buffer_desc(4_096, D3D12_RESOURCE_FLAG_NONE);
    let up1 = a.create_placed_resource(HeapKind::Upload, &desc, D3D12_RESOURCE_STATE_COMMON, None).unwrap();
    let up2 = a.create_placed_resource(HeapKind::Upload, &desc, D3D12_RESOURCE_STATE_COMMON, None).unwrap();
    assert_eq!(up1.allocation.size(), 4_096);
    assert_eq!(up1.allocation.offset().abs_diff(up2.allocation.offset()), 4_096);
    // Tier 2: a UAV buffer goes to the written heaps, untouched (64 KiB).
    let uav = buffer_desc(4_096, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS);
    let w = a.create_placed_resource(HeapKind::Default, &uav, D3D12_RESOURCE_STATE_COMMON, None).unwrap();
    if w.allocation.category() == HeapCategory::Written {
        assert_eq!(w.allocation.size(), PLACEMENT_ALIGN);
        // SAFETY: a live resource.
        assert_eq!(unsafe { w.resource.GetDesc() }.Flags.0 & RESOURCE_FLAG_USE_TIGHT_ALIGNMENT.0, 0);
    }
    for p in [up1, up2, w] {
        a.free_placed(p).unwrap();
    }
}
}
