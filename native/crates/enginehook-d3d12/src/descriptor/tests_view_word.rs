//! View words: the encoding per view kind (device-free), the word sources of
//! copies and fills, and one real-device test of the create and copy paths
//! on plain CPU heaps.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BUFFER_SRV, D3D12_BUFFER_SRV_FLAGS, D3D12_DESCRIPTOR_HEAP_DESC,
    D3D12_DESCRIPTOR_HEAP_FLAG_NONE, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
    D3D12_SHADER_RESOURCE_VIEW_DESC, D3D12_SHADER_RESOURCE_VIEW_DESC_0, D3D12_SRV_DIMENSION,
    ID3D12DescriptorHeap,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use super::*;
use crate::descriptor::heaps::{self, HeapRange};
use crate::descriptor::resolve::Target;

fn buffer(format: i32, first: u64, count: u32, stride: u32, raw: bool) -> D3D12_SHADER_RESOURCE_VIEW_DESC {
    D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: DXGI_FORMAT(format),
        ViewDimension: D3D12_SRV_DIMENSION(1),
        Shader4ComponentMapping: 0x1688,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_SRV {
                FirstElement: first,
                NumElements: count,
                StructureByteStride: stride,
                Flags: D3D12_BUFFER_SRV_FLAGS(i32::from(raw)),
            },
        },
    }
}

fn first_count(desc: &D3D12_SHADER_RESOURCE_VIEW_DESC) -> (u64, u32) {
    // SAFETY: buffer views only.
    let b = unsafe { desc.Anonymous.Buffer };
    (b.FirstElement, b.NumElements)
}

#[test]
fn a_raw_view_starts_on_16_bytes_and_keeps_the_remainder() {
    let mut desc = buffer(39, 5, 10, 0, true);
    assert_eq!(srv_word(&mut desc, false), Ok(1 | (4 << VIEW_START_SHIFT)));
    assert_eq!(first_count(&desc), (4, 11), "start aligned down, end unchanged");
    let mut aligned = buffer(39, 8, 3, 0, true);
    assert_eq!(srv_word(&mut aligned, false), Ok(1));
    assert_eq!(first_count(&aligned), (8, 3));
    let mut full = buffer(39, 3, u32::MAX, 0, true);
    assert_eq!(srv_word(&mut full, false), Err(WORD_RANGE));
}

/// RADV takes the exact start: view and word follow the fact the translator
/// goes by, so no word has a remainder there and the view is the console's.
#[test]
fn on_radv_a_raw_view_keeps_its_exact_start() {
    use crate::pipeline::{exact_view_starts, with_test_device};
    const AMD: u32 = crate::gpu_build::AMD_VENDOR;
    for (vendor, radv, exact) in [(0, false, false), (0, true, false), (AMD, false, false), (AMD, true, true)] {
        with_test_device((vendor, false, 0, radv, false), || {
            assert_eq!(exact_view_starts(), exact);
            for start in 0..9u64 {
                let rest = if exact { 0 } else { start % 4 };
                let raw = &mut buffer(39, start, 10, 0, true);
                let node = &mut buffer(0, 0, 2, 20, false);
                assert_eq!(srv_word(raw, false), Ok(1 | (rest as u32 * 4) << VIEW_START_SHIFT));
                assert_eq!(srv_word_at(node, false, start * 4), Ok(20 | (rest as u32 * 4) << VIEW_START_SHIFT));
                for view in [raw, node] {
                    assert_eq!(first_count(view), (start - rest, 10 + rest as u32), "start {start}");
                    // The end is the resource's in both forms.
                    assert_eq!(srv_plan(view, Some((start + 10) * 4)), Ok(BufferView::Live));
                    assert_eq!(srv_plan(view, Some((start + 10) * 4 - 1)), Err(VIEW_BUFFER_RANGE));
                }
            }
            // Nothing for the host to refuse, wherever the view goes.
            let raw = srv_word(&mut buffer(39, 5, 10, 0, true), false).unwrap();
            assert_eq!(check_start(raw, Target::Placed(7)), if exact { Ok(()) } else { Err(START_UNREAD) });
        });
    }
}

/// A start off 16 bytes is taken where the programs read its remainder, a
/// table view of an element that is no whole 16 bytes, and refused elsewhere.
#[test]
fn a_start_off_16_is_refused_where_no_program_reads_it() {
    let plain = Target::Native(HeapRange {
        cpu_start: 0x1000,
        count: 8,
        increment: 32,
        heap_type: 0,
        gpu_start: None,
        words: WordTable::NONE,
    });
    for (offset, rest) in [(0, 0), (4, 4), (8, 8), (12, 12), (16, 0)] {
        for (stride, read) in [(4, true), (8, true), (28, true), (1580, true), (16, false), (48, false), (2048, false)] {
            let word = srv_word_at(&mut buffer(0, 0, 8, stride, false), false, offset).expect("a word");
            assert_eq!(word, stride | rest << VIEW_START_SHIFT);
            let refused = |ok: bool| if rest == 0 || ok { Ok(()) } else { Err(START_UNREAD) };
            assert_eq!(check_start(word, plain), refused(read), "a table view of stride {stride} at {offset}");
            assert_eq!(check_start(word, Target::Placed(7)), refused(false), "a heap index, stride {stride} at {offset}");
        }
    }
    let raw = srv_word(&mut buffer(39, 5, 10, 0, true), false).expect("a word");
    assert_eq!(check_start(raw, plain), Err(START_UNREAD));
    assert_eq!(check_start(VIEW_RTAS, Target::Placed(7)), Ok(()));
}

#[test]
fn structured_and_typed_views_carry_their_element() {
    // A structured SRV is placed raw: bytes 72..168 -> raw elements 18..42,
    // start aligned down to element 16 with 8 bytes in the word, which
    // keeps stride 24.
    let mut structured = buffer(0, 3, 4, 24, false);
    assert_eq!(srv_word(&mut structured, false), Ok(24 | (8 << VIEW_START_SHIFT)));
    assert_eq!(first_count(&structured), (16, 26));
    assert_eq!(structured.Format, DXGI_FORMAT(39));
    // SAFETY: a buffer view.
    let b = unsafe { structured.Anonymous.Buffer };
    assert_eq!((b.StructureByteStride, b.Flags.0), (0, 1));
    // A stride that leaves a byte start off 4 is refused by name.
    assert_eq!(srv_word(&mut buffer(0, 1, 2, 6, false), false), Err(WORD_STRUCTURED_UNALIGNED));
    // A byte offset is only for structured views.
    assert_eq!(srv_word_at(&mut buffer(39, 0, 4, 0, true), false, 16), Err(WORD_STRUCTURED_UNALIGNED));
    assert_eq!(srv_word(&mut buffer(0, 0, 4, 1 << 26, false), false), Err(WORD_STRIDE));
    // R32_UINT, R16G16_SINT, R32_FLOAT, R8_UINT, R32G32B32A32_FLOAT.
    assert_eq!(srv_word(&mut buffer(42, 0, 4, 0, false), false), Ok(4 | VIEW_INTEGER));
    assert_eq!(srv_word(&mut buffer(38, 0, 4, 0, false), false), Ok(4 | VIEW_INTEGER | VIEW_SIGNED));
    assert_eq!(srv_word(&mut buffer(41, 0, 4, 0, false), false), Ok(4));
    assert_eq!(srv_word(&mut buffer(62, 0, 4, 0, false), false), Ok(1 | VIEW_INTEGER));
    assert_eq!(srv_word(&mut buffer(2, 0, 4, 0, false), false), Ok(16));
    assert_eq!(srv_word(&mut buffer(87, 0, 4, 0, false), false), Err(super::super::shape::BUFFER_FORMAT), "BGRA has no buffer element here");
}

/// The bytes a chunk view's resource holds before the buffer move every view
/// kind's start and nothing else; no lead leaves the desc as it is.
#[test]
fn a_lead_moves_a_view_to_the_same_bytes() {
    // (format, stride, raw, element bytes): raw, structured, R16_UINT, R32G32B32_FLOAT.
    for (format, stride, raw, element) in [(39, 0, true, 4u64), (0, 20, false, 20), (57, 0, false, 2), (6, 0, false, 12)] {
        for lead in [0u64, 0x10, 0x30, 0xF0, 0x3450] {
            let mut desc = buffer(format, 4, 8, stride, raw);
            // SAFETY: a buffer view.
            let b = unsafe { &mut desc.Anonymous.Buffer };
            let offset = led_start(format, b.Flags.0, stride, &mut b.FirstElement, lead);
            if format == 6 && lead % 12 != 0 {
                assert_eq!(offset, Err(VIEW_LEAD_ELEMENT), "{lead:#x}");
                continue;
            }
            let word = srv_word_at(&mut desc, false, offset.unwrap()).unwrap();
            let on_host = if raw || stride != 0 { 4 } else { element };
            let rest = u64::from((word & VIEW_START_MASK) >> VIEW_START_SHIFT);
            assert_eq!(first_count(&desc).0 * on_host + rest, lead + 4 * element, "format {format} lead {lead:#x}");
        }
    }
}

#[test]
fn structured_uavs_are_raw_views_like_srvs() {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_BUFFER_UAV, D3D12_BUFFER_UAV_FLAGS, D3D12_UAV_DIMENSION_BUFFER, D3D12_UNORDERED_ACCESS_VIEW_DESC,
        D3D12_UNORDERED_ACCESS_VIEW_DESC_0,
    };
    let mut desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
        Format: DXGI_FORMAT(0),
        ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
        Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
            Buffer: D3D12_BUFFER_UAV {
                FirstElement: 3,
                NumElements: 4,
                StructureByteStride: 24,
                CounterOffsetInBytes: 0,
                Flags: D3D12_BUFFER_UAV_FLAGS(0),
            },
        },
    };
    assert_eq!(uav_word(&mut desc, false), Ok(24 | (8 << VIEW_START_SHIFT)));
    // SAFETY: a buffer view.
    let b = unsafe { desc.Anonymous.Buffer };
    assert_eq!((b.FirstElement, b.NumElements, b.StructureByteStride, b.Flags.0), (16, 26, 0, 1));
    assert_eq!(desc.Format, DXGI_FORMAT(39));
}

#[test]
fn an_empty_buffer_view_is_a_null_descriptor() {
    // The live removal: structured stride 16, first 2770784, count 0 on a buffer
    // of 11407360 * 16 bytes. Converted to raw it stays empty: a null descriptor,
    // word 0, never `NumElements = 0`.
    let mut empty = buffer(0, 2_770_784, 0, 16, false);
    srv_word(&mut empty, false).unwrap();
    assert_eq!(first_count(&empty).1, 0);
    assert_eq!(srv_plan(&mut empty, Some(11_407_360 * 16)), Ok(BufferView::Null));
    assert_eq!(first_count(&empty), (0, 1), "a valid null desc");
    // Typed and raw empties alike, with or without a resource.
    assert_eq!(srv_plan(&mut buffer(42, 9, 0, 0, false), None), Ok(BufferView::Null));
    assert_eq!(srv_plan(&mut buffer(39, 8, 0, 0, true), Some(16)), Ok(BufferView::Null));
    // An empty start off 16 bytes is as empty: no elements before it.
    let mut prefix = buffer(39, 5, 0, 0, true);
    assert_eq!(srv_word(&mut prefix, false), Ok(1));
    assert_eq!(srv_plan(&mut prefix, Some(64)), Ok(BufferView::Null));
}

#[test]
fn a_buffer_view_past_its_resource_is_named() {
    // Raw: (first + count) * 4; typed: * the format size; never clamped.
    assert_eq!(srv_plan(&mut buffer(39, 12, 4, 0, true), Some(64)), Ok(BufferView::Live));
    assert_eq!(srv_plan(&mut buffer(39, 12, 5, 0, true), Some(64)), Err(VIEW_BUFFER_RANGE));
    assert_eq!(srv_plan(&mut buffer(2, 3, 1, 0, false), Some(64)), Ok(BufferView::Live));
    assert_eq!(srv_plan(&mut buffer(2, 4, 1, 0, false), Some(64)), Err(VIEW_BUFFER_RANGE));
    assert_eq!(srv_plan(&mut buffer(39, u64::MAX, 4, 0, true), Some(64)), Err(VIEW_BUFFER_RANGE));
    // A null resource has no bytes to compare.
    assert_eq!(srv_plan(&mut buffer(39, 1 << 40, 4, 0, true), None), Ok(BufferView::Live));
    // A texture view is not a buffer plan.
    let mut texture = buffer(28, 0, 0, 0, false);
    texture.ViewDimension = D3D12_SRV_DIMENSION(4);
    assert_eq!(srv_plan(&mut texture, Some(0)), Ok(BufferView::Live));
}

#[test]
fn textures_and_null_views_are_no_buffer() {
    let mut texture = buffer(28, 0, 0, 0, false);
    texture.ViewDimension = D3D12_SRV_DIMENSION(4);
    assert_eq!(srv_word(&mut texture, false), Ok(0));
    let mut null = buffer(39, 5, 10, 0, true);
    assert_eq!(srv_word(&mut null, true), Ok(0));
    assert_eq!(first_count(&null), (4, 11), "a null raw view is still a valid D3D12 desc");
}

#[test]
fn word_tables_and_copy_sources() {
    let staging = WordTable::leak(8);
    staging.set(3, 0x11);
    staging.set(8, 0x99);
    assert_eq!(staging.get(8), 0, "outside the table");
    let plain = WordTable::leak(4);
    plain.set(2, 0x22);
    let range = HeapRange { cpu_start: 0x1000, count: 4, increment: 32, heap_type: 0, gpu_start: None, words: plain };
    assert_eq!(word_in(Target::Placed(2), 0, 1, staging), 0x11);
    assert_eq!(word_in(Target::Native(range), 0x1020, 1, staging), 0x22);
    staging.clear(8);
    assert_eq!(staging.get(3), 0);
}

#[test]
fn a_fill_record_carries_its_source_word() {
    use crate::descriptor::fill::{Scratch, Starts, plan_record};
    use crate::descriptor::identity::IdentityPlan;
    const BASE: u64 = 0x7_0000_0000;
    let plan = IdentityPlan::new(BASE, 32 * 4096, 4096, 32).expect("plan");
    let staging = WordTable::leak(4096);
    staging.set(1, 0x0BAD);
    let plain = WordTable::leak(8);
    plain.set(1, 24);
    let ranges = [HeapRange { cpu_start: 0x5000, count: 8, increment: 32, heap_type: 0, gpu_start: None, words: plain }];
    let starts = Starts { visible_cpu: 0xA000_0000, staging_cpu: 0xB000_0000, staging_words: staging };
    let mut scratch = Scratch::default();
    plan_record(&mut scratch, &plan, ranges.iter().copied(), starts, 8, 0, 0x5020).unwrap();
    plan_record(&mut scratch, &plan, ranges.iter().copied(), starts, 8, 1, (BASE + 32) as usize).unwrap();
    plan_record(&mut scratch, &plan, ranges.iter().copied(), starts, 8, 2, 0x5000).unwrap();
    assert_eq!(scratch.words(), &[(8, 24), (9, 0x0BAD), (10, 0)]);
}

#[test]
fn an_rtas_word_carries_its_address_pair() {
    let staging = WordTable::leak(8);
    staging.set(3, VIEW_RTAS);
    staging.set_address(3, 0x7_1234_5600);
    staging.set_address(8, 1);
    assert_eq!(staging.address(8), 0, "outside the table");
    assert_eq!(staging.get(4), 0, "a pair lives past the words, not in them");
    let plain = WordTable::leak(4);
    plain.set_address(1, 0x9_0000_0100);
    let range = HeapRange { cpu_start: 0x1000, count: 4, increment: 32, heap_type: 0, gpu_start: None, words: plain };
    assert_eq!(address_in(Target::Placed(2), 0, 1, staging), 0x7_1234_5600);
    assert_eq!(address_in(Target::Native(range), 0x1020, 0, staging), 0x9_0000_0100);
    assert_eq!(carried(24, || unreachable!()), Ok(None), "no other word reads a pair");
    assert_eq!(carried(VIEW_RTAS, || 0x100), Ok(Some(0x100)));
    assert_eq!(carried(VIEW_RTAS, || 0), Err(WORD_RTAS_ADDRESS));
}

#[test]
fn a_fill_record_carries_an_rtas_address_or_refuses_without_one() {
    use crate::descriptor::fill::{Scratch, Starts, plan_record};
    use crate::descriptor::identity::IdentityPlan;
    const BASE: u64 = 0x7_0000_0000;
    let plan = IdentityPlan::new(BASE, 32 * 4096, 4096, 32).expect("plan");
    let plain = WordTable::leak(8);
    plain.set(1, VIEW_RTAS);
    plain.set_address(1, 0x7_4000_0000);
    plain.set(2, VIEW_RTAS);
    let ranges = [HeapRange { cpu_start: 0x5000, count: 8, increment: 32, heap_type: 0, gpu_start: None, words: plain }];
    let starts = Starts { visible_cpu: 0xA000_0000, staging_cpu: 0xB000_0000, staging_words: WordTable::leak(4096) };
    let mut scratch = Scratch::default();
    plan_record(&mut scratch, &plan, ranges.iter().copied(), starts, 8, 0, 0x5020).unwrap();
    plan_record(&mut scratch, &plan, ranges.iter().copied(), starts, 8, 1, 0x5060).unwrap();
    assert_eq!(scratch.words(), &[(8, VIEW_RTAS), (9, 0)]);
    assert_eq!(scratch.addresses(), &[(8, 0x7_4000_0000)]);
    assert_eq!(
        plan_record(&mut scratch, &plan, ranges.iter().copied(), starts, 8, 2, 0x5040),
        Err(WORD_RTAS_ADDRESS)
    );
}

/// A real device: an SRV created into a registered plain CPU heap writes its
/// word, and `CopyDescriptorsSimple` to a second one carries it.
#[test]
fn creates_and_copies_write_the_word_beside_the_descriptor() {
    let device = crate::resource::tests::ring_test_device();
    let heap = || -> ID3D12DescriptorHeap {
        let desc = D3D12_DESCRIPTOR_HEAP_DESC {
            Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            NumDescriptors: 8,
            Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
            NodeMask: 0,
        };
        // SAFETY: a live device and a complete description.
        unsafe { device.CreateDescriptorHeap(&desc) }.expect("heap")
    };
    let (a, b) = (heap(), heap());
    // SAFETY: live heaps.
    let (a_cpu, b_cpu) = unsafe { (a.GetCPUDescriptorHandleForHeapStart().ptr, b.GetCPUDescriptorHandleForHeapStart().ptr) };
    let range = |cpu_start| HeapRange { cpu_start, count: 8, increment: 32, heap_type: 0, gpu_start: None, words: WordTable::NONE };
    let ia = heaps::register(range(a_cpu)).expect("registered");
    let ib = heaps::register(range(b_cpu)).expect("registered");
    let desc = buffer(39, 5, 10, 0, true);
    crate::descriptor::view::create_srv(&device, std::ptr::null_mut(), &desc, a_cpu + 32).expect("null raw SRV");
    let words_a = heaps::find(a_cpu, 1).expect("a").words;
    assert_eq!(words_a.get(1), 0, "a null view is no buffer");
    words_a.set(2, 0x77);
    crate::descriptor::write::copy_simple(&device, 2, b_cpu + 3 * 32, a_cpu + 32, 0).expect("copy");
    let words_b = heaps::find(b_cpu, 1).expect("b").words;
    assert_eq!((words_b.get(3), words_b.get(4)), (0, 0x77));
    crate::descriptor::write::create_cbv(&device, 0, 0, b_cpu + 4 * 32).expect("null CBV");
    assert_eq!(words_b.get(4), 0, "a CBV overwrites the word with 0");
    // An RTAS word carries its pair; one with no pair is refused by name.
    words_a.set(5, VIEW_RTAS);
    words_a.set_address(5, 0x7_0000_0200);
    crate::descriptor::write::copy_simple(&device, 1, b_cpu + 6 * 32, a_cpu + 5 * 32, 0).expect("RTAS copy");
    assert_eq!((words_b.get(6), words_b.address(6)), (VIEW_RTAS, 0x7_0000_0200));
    words_a.set(7, VIEW_RTAS);
    assert_eq!(
        crate::descriptor::write::copy_simple(&device, 1, b_cpu + 7 * 32, a_cpu + 7 * 32, 0),
        Err(WORD_RTAS_ADDRESS)
    );
    heaps::retire(ia);
    heaps::retire(ib);
}

/// A copy carries words and RTAS pairs between a plain heap and the identity
/// tables with the slots resolved once; a 16-byte increment is a shift.
#[test]
fn carry_resolves_tables_once_and_writes_both_identity_tables() {
    let (staging, visible, plain) = (WordTable::leak(16), WordTable::leak(16), WordTable::leak(8));
    let range = HeapRange { cpu_start: 0x1000, count: 8, increment: 16, heap_type: 0, gpu_start: None, words: plain };
    plain.set(3, 0x44);
    plain.set(4, VIEW_RTAS);
    plain.set_address(4, 0x9_0000_0100);
    carry((Target::Native(range), 0x1000 + 3 * 16), (Target::Placed(10), 0), 2, staging, visible).expect("carry");
    for table in [staging, visible] {
        assert_eq!((table.get(10), table.get(11), table.address(11)), (0x44, VIEW_RTAS, 0x9_0000_0100));
    }
    staging.set(2, 0x55);
    carry((Target::Placed(2), 0), (Target::Native(range), 0x1000 + 7 * 16), 1, staging, visible).expect("back");
    assert_eq!(plain.get(7), 0x55);
    assert_eq!(visible.get(7), 0, "a plain destination leaves the visible table alone");
    // A table in the identity heap: its programs read the start by the stride
    // they declare, so a copy into it is no heap-indexed view off 16.
    let off = 100 | 8 << VIEW_START_SHIFT;
    plain.set(2, off);
    carry((Target::Native(range), 0x1000 + 2 * 16), (Target::Placed(12), 0), 1, staging, visible).expect("a table entry");
    assert_eq!((staging.get(12), visible.get(12)), (off, off));
    staging.set(5, VIEW_RTAS);
    assert_eq!(
        carry((Target::Placed(5), 0), (Target::Native(range), 0x1000), 1, staging, visible),
        Err(WORD_RTAS_ADDRESS)
    );
    // SAFETY: tables this test made, freed once, not used after.
    unsafe {
        staging.free();
        visible.free();
        plain.free();
    }
}
