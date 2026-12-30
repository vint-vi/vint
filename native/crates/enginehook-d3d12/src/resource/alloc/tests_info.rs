//! The remembered placement answers: the cache without a device, then the
//! allocator's answers against the device's own.

use std::cell::Cell;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
    D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE, D3D12_RESOURCE_FLAG_NONE, D3D12_TEXTURE_LAYOUT_UNKNOWN, ID3D12Device,
    ID3D12Device12,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_BC7_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R9G9B9E5_SHAREDEXP, DXGI_FORMAT_R32_UINT, DXGI_SAMPLE_DESC,
};
use windows::core::Interface;

use super::heaps::{HeapCategory, PLACEMENT_ALIGN, SMALL_PLACEMENT_ALIGN, TIGHT_BUFFER_ALIGN};
use super::info_cache::{Info, InfoCache, class_width};
use super::{Allocator, AllocatorConfig};
use crate::device::DeviceInfo;
use crate::heap::RESOURCE_FLAG_USE_TIGHT_ALIGNMENT;
use crate::resource::buffer::buffer_desc;

fn texture(width: u64) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Alignment: 0,
        Width: width,
        Height: 64,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
        Flags: D3D12_RESOURCE_FLAG_NONE,
    }
}

const ANSWER: Info = Info { size: 0x4000, alignment: 0x1000, placed: 0x1000 };

#[test]
fn an_answer_is_asked_once_and_every_field_is_part_of_the_key() {
    let cache = InfoCache::default();
    let asked = Cell::new(0);
    let get = |desc: &D3D12_RESOURCE_DESC| {
        cache.get(desc, None, || {
            asked.set(asked.get() + 1);
            Info { size: 0x4000 + asked.get(), ..ANSWER }
        })
    };
    let base = texture(64);
    let mut shapes = vec![base; 11];
    shapes[1].Width = 65;
    shapes[2].Height = 65;
    shapes[3].DepthOrArraySize = 2;
    shapes[4].MipLevels = 2;
    shapes[5].Format = DXGI_FORMAT_BC7_UNORM;
    shapes[6].Flags = D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS;
    shapes[7].Alignment = PLACEMENT_ALIGN;
    shapes[8].SampleDesc.Count = 4;
    shapes[9].SampleDesc.Quality = 1;
    shapes[10].Layout.0 = 1;
    for round in 0..2 {
        for (i, desc) in shapes.iter().enumerate() {
            assert_eq!(get(desc), Info { size: 0x4001 + i as u64, ..ANSWER }, "shape {i} round {round}");
        }
    }
    assert_eq!(asked.get(), shapes.len() as u64, "the second round asks nothing");
}

#[test]
fn an_invalid_answer_and_an_unpackable_shape_are_never_remembered() {
    let cache = InfoCache::default();
    let asked = Cell::new(0);
    let get = |desc: &D3D12_RESOURCE_DESC, size: u64| {
        cache.get(desc, None, || {
            asked.set(asked.get() + 1);
            Info { size, ..ANSWER }
        })
    };
    let mut wide = texture(64);
    wide.SampleDesc.Quality = 0xffff_ffff;
    for (desc, size) in [(texture(64), u64::MAX), (texture(64), 0), (wide, 0x4000)] {
        assert_eq!(get(&desc, size).size, size);
        assert_eq!(get(&desc, size).size, size);
    }
    assert_eq!(asked.get(), 6);
}

/// More shapes than slots, from several threads at once: every answer is its
/// own shape's, whatever was replaced or being written.
#[test]
fn racing_threads_always_get_their_own_shape_s_answer() {
    let cache = InfoCache::default();
    std::thread::scope(|s| {
        for t in 0..4u64 {
            let cache = &cache;
            s.spawn(move || {
                for i in 0..60_000u64 {
                    let width = 1 + (i * 7919 + t * 13) % 6_000;
                    let want = Info { size: width * 3, alignment: width, placed: width ^ 1 };
                    assert_eq!(cache.get(&texture(width), None, || want), want);
                }
            });
        }
    });
}

#[test]
fn a_buffer_is_asked_by_the_unit_its_range_is_rounded_to() {
    let width = |bytes, granule| class_width(&buffer_desc(bytes, D3D12_RESOURCE_FLAG_NONE), granule);
    assert_eq!(width(1, TIGHT_BUFFER_ALIGN), 256);
    assert_eq!(width(256, TIGHT_BUFFER_ALIGN), 256);
    assert_eq!(width(20_000, TIGHT_BUFFER_ALIGN), 20_224);
    assert_eq!(width(20_000, PLACEMENT_ALIGN), PLACEMENT_ALIGN);
    assert_eq!(width((64 << 20) + 1, TIGHT_BUFFER_ALIGN), (64 << 20) + 1, "a large buffer is asked exactly");
    assert_eq!(class_width(&texture(65), PLACEMENT_ALIGN), 65);
}

/// The allocator's answers on `device` against the driver's own: a buffer's
/// range covers what the driver asks for its exact width at the driver's
/// alignment, and is the range the exact answer would take; a texture's
/// answer is the driver's, the same at the second asking.
fn answers_are_the_device_s(device: ID3D12Device) {
    let info = DeviceInfo::from_device(&device).unwrap();
    let a = Allocator::new(device.clone(), &info, AllocatorConfig::default()).unwrap();
    // SAFETY: one initialised desc, read by value.
    let ask = |desc: &D3D12_RESOURCE_DESC| unsafe { device.GetResourceAllocationInfo(0, std::slice::from_ref(desc)) };
    let tight = a.tight_buffers();
    let plain = [D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE].map(|f| (f, HeapCategory::Buffers));
    let written = [(D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, HeapCategory::Written)];
    for (flags, category) in plain.into_iter().chain(written) {
        let granule = if tight && category == HeapCategory::Buffers { TIGHT_BUFFER_ALIGN } else { PLACEMENT_ALIGN };
        let widths = (1..=0x1_0100u64).chain((0x1_0100..0x30_0000).step_by(4_093));
        for width in widths {
            let (placed, got) = a.allocation_info(category, &buffer_desc(width, flags), None);
            assert_eq!(placed.Width, width, "the resource keeps its width");
            assert_eq!(placed.Flags.contains(RESOURCE_FLAG_USE_TIGHT_ALIGNMENT), granule == TIGHT_BUFFER_ALIGN);
            let exact = ask(&placed);
            assert!(got.SizeInBytes >= exact.SizeInBytes && got.Alignment >= exact.Alignment, "{width}: {got:?} {exact:?}");
            assert_eq!(got.SizeInBytes.next_multiple_of(granule), exact.SizeInBytes.next_multiple_of(granule), "{width}");
        }
    }
    for width in [4, 64, 128, 256, 512, 2_048] {
        for format in [DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_BC7_UNORM] {
            let desc = D3D12_RESOURCE_DESC { Format: format, ..texture(width) };
            let (first, one) = a.allocation_info(HeapCategory::Textures, &desc, None);
            let (second, two) = a.allocation_info(HeapCategory::Textures, &desc, None);
            assert_eq!((first.Alignment, one.SizeInBytes, one.Alignment), (second.Alignment, two.SizeInBytes, two.Alignment));
            assert!(first.Alignment == 0 || first.Alignment == SMALL_PLACEMENT_ALIGN);
            let own = ask(&first);
            assert_eq!((one.SizeInBytes, one.Alignment), (own.SizeInBytes, own.Alignment), "{width} {format:?}");
        }
    }
}

/// A castable texture has an answer of its own, never the one of the same
/// description alone.
#[test]
fn a_castable_format_is_part_of_the_key() {
    let cache = InfoCache::default();
    let casts = [None, Some(DXGI_FORMAT_R9G9B9E5_SHAREDEXP), Some(DXGI_FORMAT_R32_UINT)];
    for _ in 0..2 {
        for (i, cast) in casts.into_iter().enumerate() {
            let want = Info { size: 0x4000 + i as u64, ..ANSWER };
            assert_eq!(cache.get(&texture(64), cast, || want), want);
        }
    }
}

/// The range of a castable texture is what the device asks for it with its
/// format list.
fn castable_answers_are_the_device_s(device: ID3D12Device) {
    let info = DeviceInfo::from_device(&device).unwrap();
    let a = Allocator::new(device.clone(), &info, AllocatorConfig::default()).unwrap();
    let twelve: ID3D12Device12 = device.cast().unwrap();
    for (width, height, mips) in [(960, 540, 1), (2_048, 456, 1), (2_560, 1_440, 1), (256, 256, 9)] {
        let desc = D3D12_RESOURCE_DESC {
            Format: DXGI_FORMAT_R32_UINT,
            Height: height,
            MipLevels: mips,
            Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
            ..texture(width)
        };
        let cast = DXGI_FORMAT_R9G9B9E5_SHAREDEXP;
        let (placed, got) = a.allocation_info(HeapCategory::Written, &desc, Some(cast));
        let own = super::castable::castable_info(&twelve, &placed, &cast);
        let (_, alone) = a.allocation_info(HeapCategory::Written, &desc, None);
        println!("{width}x{height}: castable {got:?}, alone {alone:?}");
        assert_ne!(own.SizeInBytes, u64::MAX);
        assert_eq!((got.SizeInBytes, got.Alignment), (own.SizeInBytes, own.Alignment));
    }
}

#[test]
fn castable_answers_are_the_device_s_on_warp() {
    castable_answers_are_the_device_s(crate::texture::gpu_detile::tests::warp_device());
}

#[test]
fn answers_are_the_device_s_on_warp() {
    answers_are_the_device_s(crate::texture::gpu_detile::tests::warp_device());
}

/// The same on WARP with the shipped runtime, whose WARP may grant tight
/// placement.
#[test]
fn answers_are_the_device_s_on_the_shipped_runtime_s_warp() {
    let device = super::tests_tight::shipped_runtime_device();
    println!("tight: {}", DeviceInfo::from_device(&device).unwrap().heap_facts.tight_buffers);
    answers_are_the_device_s(device);
}

enginehook_contract::test_card::card_test! {
because "WARP grants no tight placement, the other half of the answers";
/// The same on the card with the shipped runtime (tight placement).
fn answers_are_the_device_s_on_the_shipped_runtime() {
    answers_are_the_device_s(enginehook_contract::test_card::card().shipped(env!("AGILITY_TEST_DIR")).device());
}
}

enginehook_contract::test_card::card_test! {
because "WARP gives a castable texture the size of a plain one";
fn castable_answers_are_the_device_s_on_the_shipped_runtime() {
    castable_answers_are_the_device_s(enginehook_contract::test_card::card().shipped(env!("AGILITY_TEST_DIR")).device());
}
}

/// A measurement on WARP, not a check: one driver query against one
/// remembered answer. WARP's query is not the product driver's.
#[test]
#[ignore = "micro-benchmark"]
fn bench_query_against_remembered() {
    let device = crate::texture::gpu_detile::tests::warp_device();
    let info = DeviceInfo::from_device(&device).unwrap();
    let a = Allocator::new(device.clone(), &info, AllocatorConfig::default()).unwrap();
    let descs: Vec<_> = (0..512).map(|i| texture(4 + i)).collect();
    let time = |f: &dyn Fn(&D3D12_RESOURCE_DESC)| {
        let began = std::time::Instant::now();
        (0..200).for_each(|_| descs.iter().for_each(f));
        began.elapsed() / (200 * descs.len() as u32)
    };
    // SAFETY: one initialised desc, read by value.
    let query = time(&|d| {
        std::hint::black_box(unsafe { device.GetResourceAllocationInfo(0, std::slice::from_ref(d)) });
    });
    let held = time(&|d| {
        std::hint::black_box(a.allocation_info(HeapCategory::Textures, d, None));
    });
    println!("driver query {query:?}, remembered {held:?}");
}
