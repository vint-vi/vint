//! Device-free tests of the identity plan, the handle model, the fill batch
//! planning and the CBV decode.

use super::fill::{self, Scratch, Starts, plan_record, table_index};
use super::heaps::HeapRange;
use super::identity::{self, IdentityPlan};
use super::resolve::{self, Source, Target, classify, source};
use super::write;

const BASE: u64 = 0x10_0000_0000;

fn plan() -> IdentityPlan {
    IdentityPlan::new(BASE, 4096 * 32, 4096, 32).unwrap()
}

fn cpu_heap(start: usize, heap_type: u32) -> HeapRange {
    HeapRange { cpu_start: start, count: 3128, increment: 32, heap_type, gpu_start: None, words: crate::descriptor::view_word::WordTable::NONE }
}

#[test]
fn identity_math_maps_engine_index_to_native_index() {
    let plan = plan();
    // Engine handle R1 + 32*i + bias == gpu_start + 32*i with bias = gpu - R1.
    let gpu_start: u64 = 0xFFFF_0000_0000;
    let bias = gpu_start.wrapping_sub(BASE);
    for i in [0u32, 1, 77, 4095] {
        let engine_cpu = BASE + 32 * u64::from(i);
        assert_eq!(engine_cpu.wrapping_add(bias), gpu_start + 32 * u64::from(i));
        assert_eq!(plan.index_of(engine_cpu as usize), Some(i));
    }
    assert_eq!(plan.index_of((BASE + 4096 * 32) as usize), None);
    assert_eq!(plan.index_of((BASE - 32) as usize), None);
    assert_eq!(plan.index_of((BASE + 16) as usize), None, "not on a descriptor boundary");
}

#[test]
fn identity_plan_refusals_are_named() {
    assert_eq!(IdentityPlan::new(BASE, 64, 2, 64), Err(identity::INCREMENT));
    assert_eq!(IdentityPlan::new(0, 64, 2, 32), Err(identity::HEAP_BASE));
    assert_eq!(IdentityPlan::new(BASE + 8, 64, 2, 32), Err(identity::HEAP_BASE));
    assert_eq!(IdentityPlan::new(BASE, 0, 0, 32), Err(identity::HEAP_SIZE));
    assert_eq!(IdentityPlan::new(BASE, 65, 2, 32), Err(identity::HEAP_SPAN));
    assert_eq!(IdentityPlan::new(u64::MAX - 31, 64, 2, 32), Err(identity::HEAP_SPAN));
}

#[test]
fn classify_names_placed_native_and_unknown() {
    let plan = plan();
    let heap = cpu_heap(0x5000, 0);
    assert_eq!(classify(Some(&plan), [heap], (BASE + 64) as usize, 1), Ok(Target::Placed(2)));
    assert_eq!(classify(Some(&plan), [heap], 0x5000 + 32 * 3, 1), Ok(Target::Native(heap)));
    assert_eq!(classify(Some(&plan), [heap], 0x5000 + 33, 1), Err(resolve::ADDRESS_UNKNOWN));
    assert_eq!(classify(Some(&plan), [heap], 0x9_0000, 1), Err(resolve::ADDRESS_UNKNOWN));
    assert_eq!(
        classify(Some(&plan), [heap], (BASE + 4095 * 32) as usize, 2),
        Err(resolve::ADDRESS_UNKNOWN),
        "a range past the heap end"
    );
    assert_eq!(classify(None, [heap], (BASE + 64) as usize, 1), Err(resolve::ADDRESS_UNKNOWN));
}

#[test]
fn copy_sources_are_cpu_only() {
    let visible = HeapRange { gpu_start: Some(0x1_0000), ..cpu_heap(0x5000, 1) };
    assert_eq!(source(Target::Placed(4), 0, 0), Ok(Source::Staging(4)));
    assert_eq!(source(Target::Placed(4), 0, 1), Err(resolve::HEAP_TYPE_MISMATCH));
    assert_eq!(source(Target::Native(cpu_heap(0x5000, 0)), 0x5020, 0), Ok(Source::Native(0x5020)));
    assert_eq!(source(Target::Native(cpu_heap(0x5000, 1)), 0x5020, 0), Err(resolve::HEAP_TYPE_MISMATCH));
    assert_eq!(source(Target::Native(visible), 0x5020, 1), Err(resolve::COPY_FROM_VISIBLE));
}

#[test]
fn a_fill_merges_contiguous_destinations_into_one_range() {
    let plan = plan();
    let ranges = [cpu_heap(0x5000, 0)];
    let starts = Starts { visible_cpu: 0xA000_0000, staging_cpu: 0xB000_0000, staging_words: crate::descriptor::view_word::WordTable::NONE };
    let table = table_index(&plan, (BASE + 32 * 8) as usize).unwrap();
    assert_eq!(table, 8);
    let mut scratch = Scratch::default();
    // Slots 0,1,2 from a node descriptor and two R1 defaults, then slot 5.
    plan_record(&mut scratch, &plan, ranges.iter().copied(), starts, table, 0, 0x5000 + 32).unwrap();
    plan_record(&mut scratch, &plan, ranges.iter().copied(), starts, table, 1, BASE as usize).unwrap();
    plan_record(&mut scratch, &plan, ranges.iter().copied(), starts, table, 2, (BASE + 32) as usize).unwrap();
    plan_record(&mut scratch, &plan, ranges.iter().copied(), starts, table, 5, 0x5000).unwrap();
    let runs: Vec<_> = scratch.runs().collect();
    assert_eq!(runs, vec![(0xA000_0000 + 8 * 32, 3), (0xA000_0000 + 13 * 32, 1)]);
    let sources: Vec<_> = scratch.sources().collect();
    assert_eq!(sources, vec![0x5020, 0xB000_0000, 0xB000_0020, 0x5000]);
}

#[test]
fn a_fill_refuses_unknown_sources_and_tables() {
    let plan = plan();
    let starts = Starts { visible_cpu: 0, staging_cpu: 0, staging_words: crate::descriptor::view_word::WordTable::NONE };
    let mut scratch = Scratch::default();
    assert_eq!(
        plan_record(&mut scratch, &plan, [], starts, 0, 0, 0x1234_5000),
        Err(resolve::ADDRESS_UNKNOWN)
    );
    assert_eq!(scratch.sources().count(), 0, "a refusal adds nothing");
    assert_eq!(table_index(&plan, 0x1000), Err(fill::TABLE_OUTSIDE));
    // A table near the heap end is short: its start is accepted, each slot
    // written past the end is refused (live: a table 137 descriptors from the end).
    let last = plan.range().1 - 2;
    let table = table_index(&plan, BASE as usize + 32 * last as usize).expect("the start is inside");
    let ranges = [cpu_heap(0x5000, 0)];
    let mut scratch = Scratch::default();
    plan_record(&mut scratch, &plan, ranges.iter().copied(), starts, table, 1, 0x5000).expect("the last slot fits");
    assert_eq!(
        plan_record(&mut scratch, &plan, ranges.iter().copied(), starts, table, 2, 0x5000),
        Err(fill::SLOT_OUTSIDE)
    );
}

/// The title asks for more slots than the NVIDIA and Intel flavours' heaps have: the ones
/// past it are refused by the limit's name in that flavour alone, by the
/// engine's own end in every one.
#[test]
fn a_slot_past_the_builds_view_limit_is_refused_by_name() {
    const ASKED: u32 = 1_245_184;
    let plan = IdentityPlan::new(BASE, u64::from(ASKED) * 32, ASKED, 32).unwrap();
    // The flavour's last slot is the null view, no title slot.
    let limit = if crate::gpu_build::VIEW_SLOTS != u32::MAX { 999_999 } else { ASKED };
    assert_eq!(plan.slots(), limit);
    assert_eq!(plan.null_slot(), (crate::gpu_build::VIEW_SLOTS != u32::MAX).then_some(limit));
    let at = |index: u32| (BASE + 32 * u64::from(index)) as usize;
    assert_eq!(classify(Some(&plan), [], at(limit - 1), 1), Ok(Target::Placed(limit - 1)));
    if let Some(null) = plan.null_slot() {
        assert_eq!(classify(Some(&plan), [], at(null), 1), Err(identity::VIEW_LIMIT));
    }
    let last = classify(Some(&plan), [], at(ASKED - 1), 1);
    assert_eq!(last, if crate::gpu_build::VIEW_SLOTS != u32::MAX { Err(identity::VIEW_LIMIT) } else { Ok(Target::Placed(ASKED - 1)) });
    assert_eq!(classify(Some(&plan), [], at(ASKED - 1), 2), Err(resolve::ADDRESS_UNKNOWN));
}

/// A heap the title asked shorter than the limit still ends with the null view
/// the shaders name by number.
#[test]
fn the_null_view_stays_where_the_shaders_look_for_it() {
    const ASKED: u32 = 999_424;
    let plan = IdentityPlan::new(BASE, u64::from(ASKED) * 32, ASKED, 32).unwrap();
    assert_eq!(plan.slots(), ASKED);
    let (made, null) = if crate::gpu_build::VIEW_SLOTS != u32::MAX { (1_000_000, Some(999_999)) } else { (ASKED, None) };
    assert_eq!((plan.made(), plan.null_slot()), (made, null));
}

#[test]
fn a_fill_refuses_more_records_than_a_stream_carries() {
    let plan = plan();
    let starts = Starts { visible_cpu: 0, staging_cpu: 0, staging_words: crate::descriptor::view_word::WordTable::NONE };
    let ranges = [cpu_heap(0x5000, 0)];
    let mut scratch = Scratch::default();
    for record in 0..fill::MAX_RECORDS as u32 {
        plan_record(&mut scratch, &plan, ranges.iter().copied(), starts, 0, record, 0x5000).expect("inside the stream");
    }
    assert_eq!(
        plan_record(&mut scratch, &plan, ranges.iter().copied(), starts, 0, 0, 0x5000),
        Err(fill::TOO_MANY)
    );
    assert_eq!(scratch.sources().count(), fill::MAX_RECORDS, "a refusal adds nothing");
    assert_eq!(scratch.runs().collect::<Vec<_>>(), vec![(0, fill::MAX_RECORDS as u32)], "one merged run");
}

#[test]
fn the_buffer_cbv_decode_refuses_null_unaligned_and_oversized_views() {
    assert_eq!(write::buffer_cbv_desc(0, 16).err(), Some(write::CBV_SHAPE));
    assert_eq!(write::buffer_cbv_desc(0x1000, 0).err(), Some(write::CBV_SHAPE));
    assert_eq!(write::buffer_cbv_desc(0x1010, 16).err(), Some(write::CBV_ALIGNMENT));
    assert_eq!(write::buffer_cbv_desc(0x1000, u32::MAX).err(), Some(write::CBV_SHAPE), "rounds past u32");
    let desc = write::buffer_cbv_desc(0x1000, 0x110).expect("a booked buffer");
    assert_eq!((desc.BufferLocation, desc.SizeInBytes), (0x1000, 0x200));
}

#[test]
fn the_cbv_decode_keeps_the_null_view_and_refuses_node_addresses() {
    let null = write::cbv_desc(0, 0).expect("the null view is a desc of address 0");
    assert_eq!((null.BufferLocation, null.SizeInBytes), (0, 0));
    assert_eq!(write::cbv_desc(0, 16), Err(write::CBV_SHAPE));
    assert_eq!(write::cbv_desc(0x1000_0010, 16), Err(write::CBV_ALIGNMENT));
    // No arena is registered in this test binary: a node VA has no native home.
    assert_eq!(write::cbv_desc(0x1000_0000, 16), Err(write::NODE_VA_UNPORTED));
}

#[test]
fn arena_range_arithmetic() {
    use super::arena::within;
    assert!(within(0x1000, 0x1000, 0x1000, 0x100));
    assert!(within(0x1000, 0x1000, 0x1F00, 0x100));
    assert!(!within(0x1000, 0x1000, 0x1F00, 0x200));
    assert!(!within(0x1000, 0x1000, 0x0F00, 0x10));
}

#[test]
fn the_console_heap_answers_its_starts_by_value() {
    use super::console_heap::{CPU_START, ConsoleDescriptorHeap, GPU_START, table_entry};
    let heap = ConsoleDescriptorHeap::placed(BASE as usize, 0xFFFF_0000_0000);
    assert_eq!(heap.cpu(), BASE as usize);
    assert_eq!(heap.gpu(), 0xFFFF_0000_0000);
    assert!(!heap.fronts_native());
    // The two getters take `this` only and return the handle in `rax`.
    let cpu: extern "system" fn(crate::object::This) -> usize =
        unsafe { std::mem::transmute(table_entry(CPU_START)) };
    let gpu: extern "system" fn(crate::object::This) -> u64 =
        unsafe { std::mem::transmute(table_entry(GPU_START)) };
    let this = std::ptr::from_ref(&heap).cast::<crate::object::Object>();
    assert_eq!(cpu(this), BASE as usize);
    assert_eq!(gpu(this), 0xFFFF_0000_0000);
}

/// The engine's placed heap (R1..R3) asks 1,572,864 descriptors (its own
/// 1,245,184 and the doubled persistent slots), above the
/// tier-2 limit of 1,000,000: this GPU must create a shader-visible heap that
/// large, or the identity heap stops with `descriptor-heap-create`.
#[test]
fn this_gpu_creates_the_engine_sized_visible_heap() {
    let device = enginehook_contract::test_card::warp().device();
    super::identity::create_heap(&device, 1_572_864, true).expect("visible heap of the engine's size");
    super::identity::create_heap(&device, 1_572_864, false).expect("staging heap of the engine's size");
}
