//! The ported slots' tests: each decision (barrier translation, render-target
//! plan, shading-rate plan, pipeline proof) is pure and asserted by name, and
//! the recording paths run on a live host list.
//!
//! A refusal through an `extern "system"` slot is a `STRICT STOP` that aborts at
//! the boundary, so the refusals are asserted on the pure decisions; the live
//! tests prove the success paths record into an open list without a fault.

use super::tests::{as_this, drop_proven, headless, live_list, test_device};
use super::*;
use std::ffi::c_void;
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D12::{
    ID3D12CommandSignature, ID3D12QueryHeap, ID3D12Resource, D3D12_COMMAND_SIGNATURE_DESC,
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE, D3D12_HEAP_TYPE_DEFAULT,
    D3D12_HEAP_TYPE_READBACK, D3D12_INDIRECT_ARGUMENT_DESC, D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH,
    D3D12_QUERY_HEAP_DESC, D3D12_QUERY_HEAP_TYPE_OCCLUSION, D3D12_QUERY_HEAP_TYPE_PIPELINE_STATISTICS,
    D3D12_QUERY_HEAP_TYPE_TIMESTAMP, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};

const COPY_DEST: u32 = 0x400;
const COPY_SOURCE: u32 = 0x800;

fn transition(resource: usize, before: u32, after: u32, flags: u32) -> ConsoleBarrier {
    ConsoleBarrier {
        kind: 0,
        flags,
        first: resource as *mut c_void,
        second: 0xFFFF_FFFF | (u64::from(before) << 32),
        third: u64::from(after),
    }
}

#[test]
fn a_transition_keeps_the_desktop_states() {
    let barrier = transition(0x1000, COPY_DEST, COPY_SOURCE, 0);
    assert_eq!(
        translate_barrier(&barrier),
        Ok(Translated::Host {
            kind: 0,
            flags: 0,
            first: 0x1000,
            second: 0xFFFF_FFFF | (u64::from(COPY_DEST) << 32),
            third: u64::from(COPY_SOURCE),
        })
    );
    // Split halves pass through.
    assert!(matches!(
        translate_barrier(&transition(0x1000, COPY_DEST, COPY_SOURCE, 1)),
        Ok(Translated::Host { flags: 1, .. })
    ));
}

#[test]
fn every_untranslatable_barrier_has_its_own_name() {
    let cases = [
        (transition(0x1000, COPY_DEST, COPY_DEST, 0), "barrier-same-state"),
        (transition(0x1000, 0x8000_0000, COPY_DEST, 0), "barrier-state"),
        (transition(0x1000, COPY_DEST, 0x4000, 0), "barrier-state"),
        (transition(0x1000, COPY_DEST | 0x1000_0000, COPY_SOURCE, 0), "barrier-state"),
        (transition(0x1000, COPY_DEST, COPY_SOURCE, 0x0001_0000), "barrier-flags"),
        (transition(0x1000, COPY_DEST, COPY_SOURCE, 3), "barrier-flags"),
        (transition(0x1000, COPY_DEST, COPY_SOURCE, 0x20), "barrier-flags"),
        (transition(0, COPY_DEST, COPY_SOURCE, 0), "barrier-resource-null"),
        (
            ConsoleBarrier { kind: 1, flags: 0, first: 0x1000 as *mut c_void, second: 0, third: 0 },
            "barrier-alias-destination-null",
        ),
        (
            ConsoleBarrier { kind: 3, flags: 0, first: 0x1000 as *mut c_void, second: 0, third: 0 },
            "barrier-type",
        ),
    ];
    for (barrier, name) in cases {
        assert_eq!(translate_barrier(&barrier), Err(name), "{barrier:?}");
    }
    // An aliasing barrier may name no "before" resource (any placed resource).
    let alias = ConsoleBarrier { kind: 1, flags: 0, first: std::ptr::null_mut(), second: 0x2000, third: 0 };
    assert!(matches!(translate_barrier(&alias), Ok(Translated::Host { kind: 1, .. })));
    // A UAV barrier on no resource means every UAV access (the global UAV
    // barrier the route records for any UAV barrier).
    let every = ConsoleBarrier { kind: 2, flags: 0, first: std::ptr::null_mut(), second: 0, third: 0 };
    assert!(matches!(translate_barrier(&every), Ok(Translated::Host { kind: 2, first: 0, .. })));
    // UAV and structure accesses on both sides, as the specification has it.
    let global = super::barrier_states::uav_global(0).unwrap();
    assert_eq!([global.AccessBefore.0, global.AccessAfter.0], [0x10 | 0x4000 | 0x8000; 2]);
    assert_eq!([global.SyncBefore.0, global.SyncAfter.0], [1, 1]);
    assert_eq!(super::barrier_states::uav_global(1).err(), Some("barrier-uav-split"));
}

#[test]
fn the_shading_rate_plan_names_the_feature_it_needs() {
    assert_eq!(shading_rate_plan(0x5, None), Ok((CAP_VRS_TIER1, None)));
    // All-pass-through combiners are the base rate on every tier: not passed.
    assert_eq!(shading_rate_plan(0x0, Some([0, 0])), Ok((CAP_VRS_TIER1, None)));
    assert_eq!(
        shading_rate_plan(0xA, Some([1, 2])),
        Ok((CAP_VRS_TIER1 | CAP_VRS_ADDITIONAL | CAP_VRS_TIER2, Some([1, 2])))
    );
    assert_eq!(shading_rate_plan(0x2, None), Err("shading-rate-value"));
    assert_eq!(shading_rate_plan(0x5, Some([5, 0])), Err("shading-rate-combiner-value"));
}

#[test]
fn the_render_target_plan_checks_count_heaps_and_the_null_depth() {
    use windows::Win32::Graphics::Direct3D12::D3D12_CPU_DESCRIPTOR_HANDLE as H;
    let none: [H; 0] = [];
    let unbound = |depth: Option<H>| {
        render_targets_plan(&none, 0, false, depth).map(|plan| plan.depth)
    };
    // The title's null depth handle, also with stack garbage in the top word.
    assert_eq!(unbound(Some(H { ptr: NULL_DEPTH as usize })), Ok(None));
    assert_eq!(unbound(Some(H { ptr: 0xABCD_FFFF_FFFF_FFFF_u64 as usize })), Ok(None));
    assert_eq!(unbound(None), Ok(None));
    // No live heap holds these addresses.
    assert_eq!(unbound(Some(H { ptr: 0x10 })), Err("depth-stencil-outside-heap"));
    assert_eq!(
        render_targets_plan(&[H { ptr: 0x10 }], 1, false, None).map(|_| ()),
        Err("render-target-outside-heap")
    );
    assert_eq!(
        render_targets_plan(&[H { ptr: 0x10 }], 2, true, None).map(|_| ()),
        Err("render-target-outside-heap")
    );
    assert_eq!(
        render_targets_plan(&[H { ptr: 0x10 }; 9], 9, false, None).map(|_| ()),
        Err("render-targets-count")
    );
}

#[test]
fn only_a_published_pipeline_object_resolves() {
    assert!(pipeline_of(std::ptr::null()).is_none());
    assert!(pipeline_of(0x1001 as This).is_none(), "misaligned");
    // A console list is an object with another table.
    let list = headless(ListKind::Direct);
    assert!(pipeline_of(as_this(list)).is_none());
    drop(unsafe { Box::from_raw(list) });
}

fn buffer(device: &ID3D12Device, heap: D3D12_HEAP_TYPE, bytes: u64, state: u32) -> ID3D12Resource {
    let props = D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_UNKNOWN,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut resource: Option<ID3D12Resource> = None;
    unsafe {
        device.CreateCommittedResource(
            &props,
            D3D12_HEAP_FLAG_NONE,
            &desc,
            windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATES(state as i32),
            None,
            &mut resource,
        )
    }
    .expect("a test buffer");
    resource.expect("a test buffer")
}

type Barrier = extern "system" fn(This, u32, *const ConsoleBarrier) -> u64;
type Copy2 = extern "system" fn(This, This, This);
type CopyRegion = extern "system" fn(This, This, u64, This, u64, u64);
type EndQuery = extern "system" fn(This, This, u32, u32);
type Resolve = extern "system" fn(This, This, u32, u32, u32, This, u64);
type Indirect = extern "system" fn(This, This, u32, This, u64, This, u64);
type Bounds = extern "system" fn(This, f32, f32);
type Rate = extern "system" fn(This, u32, *const [u32; 2]);

fn slot<T>(offset: usize) -> T {
    let f = TABLE.0[offset / 8];
    assert!(!f.is_null());
    unsafe { std::mem::transmute_copy(&f) }
}

fn raw(object: &impl Interface) -> This {
    object.as_raw() as This
}

#[test]
fn barriers_and_copies_record_on_a_live_list() {
    let device = test_device();
    let (list, _allocator) = live_list(&device);
    let this = as_this(list);
    let a = buffer(&device, D3D12_HEAP_TYPE_DEFAULT, 256, D3D12_RESOURCE_STATE_COMMON.0 as u32);
    let b = buffer(&device, D3D12_HEAP_TYPE_DEFAULT, 256, D3D12_RESOURCE_STATE_COMMON.0 as u32);
    let records = [
        transition(a.as_raw() as usize, 0, COPY_DEST, 0),
        transition(b.as_raw() as usize, 0, COPY_SOURCE, 0),
    ];
    let barrier: Barrier = slot(console_slot::RESOURCE_BARRIER);
    assert_eq!(barrier(this, records.len() as u32, records.as_ptr()), 0);
    // More than one stack batch, in order: `a` alternates and ends in
    // COPY_DEST (an even number of flips).
    let many: Vec<ConsoleBarrier> = (0..(BATCH * 2 + 4))
        .map(|i| {
            let (before, after) = if i % 2 == 0 { (COPY_DEST, COPY_SOURCE) } else { (COPY_SOURCE, COPY_DEST) };
            transition(a.as_raw() as usize, before, after, 0)
        })
        .collect();
    assert_eq!(barrier(this, many.len() as u32, many.as_ptr()), 0);
    let region: CopyRegion = slot(console_slot::COPY_BUFFER_REGION);
    region(this, raw(&a), 0, raw(&b), 0, 128);
    let copy: Copy2 = slot(console_slot::COPY_RESOURCE);
    copy(this, raw(&a), raw(&b));
    assert!(!unsafe { &*list }.faulted());
    if let Err(error) = unsafe { &mut *list }.close_native() {
        panic!("the recorded list closes: {error}");
    }
    drop_proven(list);
}

#[test]
fn queries_and_indirect_record_native_objects_unchanged() {
    let device = test_device();
    let (list, _allocator) = live_list(&device);
    let this = as_this(list);
    let mut heap: Option<ID3D12QueryHeap> = None;
    let desc = D3D12_QUERY_HEAP_DESC { Type: D3D12_QUERY_HEAP_TYPE_TIMESTAMP, Count: 2, NodeMask: 0 };
    unsafe { device.CreateQueryHeap(&desc, &mut heap) }.expect("a timestamp heap");
    let heap = heap.expect("a timestamp heap");
    let readback = buffer(&device, D3D12_HEAP_TYPE_READBACK, 16, D3D12_RESOURCE_STATE_COPY_DEST.0 as u32);
    let end: EndQuery = slot(console_slot::END_QUERY);
    end(this, raw(&heap), 2, 0);
    let resolve: Resolve = slot(console_slot::RESOLVE_QUERY_DATA);
    resolve(this, raw(&heap), 2, 0, 1, raw(&readback), 0);

    let argument = D3D12_INDIRECT_ARGUMENT_DESC { Type: D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH, ..Default::default() };
    let signature_desc = D3D12_COMMAND_SIGNATURE_DESC {
        ByteStride: 12,
        NumArgumentDescs: 1,
        pArgumentDescs: &argument,
        NodeMask: 0,
    };
    let mut signature: Option<ID3D12CommandSignature> = None;
    unsafe { device.CreateCommandSignature(&signature_desc, None, &mut signature) }.expect("a dispatch signature");
    let signature = signature.expect("a dispatch signature");
    let arguments = buffer(&device, D3D12_HEAP_TYPE_DEFAULT, 12, D3D12_RESOURCE_STATE_COMMON.0 as u32);
    let indirect: Indirect = slot(console_slot::EXECUTE_INDIRECT);
    indirect(this, raw(&signature), 1, raw(&arguments), 0, std::ptr::null(), 0);
    assert!(!unsafe { &*list }.faulted());
    unsafe { &mut *list }.close_native().expect("the recorded list closes");
    drop_proven(list);
}

#[test]
fn begin_query_records_the_occlusion_and_statistics_types() {
    let device = test_device();
    let (list, _allocator) = live_list(&device);
    let this = as_this(list);
    let begin: EndQuery = slot(console_slot::BEGIN_QUERY);
    let end: EndQuery = slot(console_slot::END_QUERY);
    // The two heap forms the engine creates: kind 1 -> occlusion (0), kind 4 ->
    // pipeline statistics (3).
    for (heap_type, kind) in [(D3D12_QUERY_HEAP_TYPE_OCCLUSION, 0), (D3D12_QUERY_HEAP_TYPE_PIPELINE_STATISTICS, 3)] {
        let mut heap: Option<ID3D12QueryHeap> = None;
        let desc = D3D12_QUERY_HEAP_DESC { Type: heap_type, Count: 2, NodeMask: 0 };
        unsafe { device.CreateQueryHeap(&desc, &mut heap) }.expect("a query heap");
        let heap = heap.expect("a query heap");
        begin(this, raw(&heap), kind, 1);
        end(this, raw(&heap), kind, 1);
    }
    assert!(!unsafe { &*list }.faulted());
    unsafe { &mut *list }.close_native().expect("the recorded list closes");
    drop_proven(list);
}

#[test]
fn begin_query_names_the_types_the_host_cannot_begin() {
    assert_eq!(begin_query_refusal(0), None);
    assert_eq!(begin_query_refusal(1), None);
    assert_eq!(begin_query_refusal(3), None);
    assert_eq!(begin_query_refusal(2), Some("begin-query-timestamp"));
    assert_eq!(begin_query_refusal(8), Some("query-type"));
    assert_eq!(begin_query_refusal(12), Some("query-type"));
}

#[test]
fn copy_memory_stop_names_every_argument() {
    let fields = copy_memory_fields(0x1_0000, 0x2_0000, 0x4000, 0);
    assert_eq!(
        fields,
        "destination=0x10000 source=0x20000 bytes=0x4000 flags=0x0 caller=texture-readback-item"
    );
    assert_eq!(refusal_name(console_slot::COPY_MEMORY_TO_MEMORY_X), Some("copy-memory-unported"));
}

#[test]
fn a_root_uav_bind_is_refused_by_name_with_its_arguments() {
    for offset in [
        console_slot::SET_COMPUTE_ROOT_UNORDERED_ACCESS_VIEW,
        console_slot::SET_GRAPHICS_ROOT_UNORDERED_ACCESS_VIEW,
    ] {
        assert_eq!(refusal_name(offset), Some("root-uav-count-unported"));
    }
    // The root SRV slots stay ported: they have a producer.
    assert_eq!(refusal_name(console_slot::SET_COMPUTE_ROOT_SHADER_RESOURCE_VIEW), None);
    assert_eq!(refusal_name(console_slot::SET_GRAPHICS_ROOT_SHADER_RESOURCE_VIEW), None);
    assert_eq!(root_uav_fields(3, 0), "root=3 address=0x0 producer=none");
}

#[test]
fn the_newer_slots_record_when_the_device_has_the_feature() {
    let device = test_device();
    let (list, _allocator) = live_list(&device);
    let this = as_this(list);
    let caps = unsafe { &*list }.caps;
    assert!(unsafe { &*list }.newer.is_some(), "the host list serves ID3D12GraphicsCommandList6");
    if caps & CAP_DEPTH_BOUNDS != 0 {
        let bounds: Bounds = slot(console_slot::OM_SET_DEPTH_BOUNDS_X);
        bounds(this, 0.0, 1.0);
    }
    if caps & CAP_VRS_TIER1 != 0 {
        let rate: Rate = slot(console_slot::RS_SET_SHADING_RATE);
        rate(this, 0x5, std::ptr::null());
        rate(this, 0x0, &[0, 0]);
    }
    assert!(!unsafe { &*list }.faulted());
    unsafe { &mut *list }.close_native().expect("the recorded list closes");
    drop_proven(list);
}

#[test]
fn a_marker_write_resolves_only_inside_the_one_block() {
    let block = MarkerBlock { cpu: 0x1_0000, gpu_va: 0x9_0000, bytes: 216 };
    let write = |address: u64, flush: u32, flags: u32| ValueWrite { address, value: 7, flush, flags };
    assert_eq!(marker_target(Some(&block), &write(0x1_0000, 0, 0)), Ok(0x9_0000));
    assert_eq!(marker_target(Some(&block), &write(0x1_0000 + 212, 0, 0)), Ok(0x9_0000 + 212));
    assert_eq!(marker_target(None, &write(0x1_0000, 0, 0)), Err("write32-no-marker-block"));
    for address in [0x1_0000 + 216, 0x1_0000 - 4, 0x1_0002, 0, u64::MAX] {
        assert_eq!(
            marker_target(Some(&block), &write(address, 0, 0)),
            Err("write32-cpu-destination"),
            "{address:#x}"
        );
    }
    assert_eq!(marker_target(Some(&block), &write(0x1_0000, 1, 0)), Err("write32-mode-unported"));
    assert_eq!(marker_target(Some(&block), &write(0x1_0000, 0, 1)), Err("write32-mode-unported"));
}

#[test]
fn a_marker_block_needs_a_pointer_an_address_and_bytes() {
    for block in [
        MarkerBlock { cpu: 0, gpu_va: 1, bytes: 216 },
        MarkerBlock { cpu: 1, gpu_va: 0, bytes: 216 },
        MarkerBlock { cpu: 1, gpu_va: 1, bytes: 0 },
    ] {
        assert_eq!(register_marker_block(block), Err(MARKER_BLOCK_SHAPE));
    }
}

#[test]
fn a_gpu_timestamp_resolves_only_inside_a_registered_array() {
    let ranges = [(0x1_0000u64, 4u32), (0x2_0000, 2)];
    let write = |address: u64, value: u64, flush: u32, flags: u32| ValueWrite { address, value, flush, flags };
    let target = |w: ValueWrite| timestamp_target(ranges.iter().copied(), &w);
    assert_eq!(target(write(0x1_0000, 0, 0, 1)), Ok((0, 0)));
    assert_eq!(target(write(0x1_0018, 0, 0, 1)), Ok((0, 3)));
    assert_eq!(target(write(0x2_0008, 0, 0, 1)), Ok((1, 1)));
    for address in [0x1_0020, 0x1_0004, 0x2_0010, 0x0_fff8, 0] {
        assert_eq!(target(write(address, 0, 0, 1)), Err("write64-outside-timestamp-array"), "{address:#x}");
    }
    assert_eq!(target(write(0x1_0000, 0, 0, 2)), Err("write64-mode-unported"));
    assert_eq!(target(write(0x1_0000, 5, 0, 0)), Err("write64-value-unported"));
    assert_eq!(target(write(0x1_0000, 0, 0, 3)), Err("write64-mode-unported"));
    assert_eq!(target(write(0x1_0000, 0, 1, 1)), Err("write64-mode-unported"));
    assert_eq!(target(write(0x1_0000, 7, 0, 1)), Err("write64-mode-unported"));
}

#[test]
fn only_the_update_cell_wait_is_answered() {
    let cell = 0x7000u64;
    let wait = |address: u64, comparison: u32, mask: Option<u32>, flags: u32| super::waits::ValueWait {
        address,
        comparison,
        reference: 3,
        mask,
        flags,
    };
    assert!(super::waits::is_update_wait(cell, &wait(cell, 7, None, 1)));
    assert!(!super::waits::is_update_wait(0, &wait(cell, 7, None, 1)), "no cell yet");
    assert!(!super::waits::is_update_wait(cell, &wait(cell + 8, 7, None, 1)));
    assert!(!super::waits::is_update_wait(cell, &wait(cell, 3, None, 1)));
    assert!(!super::waits::is_update_wait(cell, &wait(cell, 7, Some(!0), 1)));
    assert!(!super::waits::is_update_wait(cell, &wait(cell, 7, None, 0)));
}

/// An unmatched wait names where its address lies relative to the update
/// cell and the label array.
#[test]
fn an_unmatched_wait_names_the_registered_objects_near_it() {
    let (cell, base) = (0x7000u64, 0x9000u64);
    assert_eq!(
        super::waits::near_registered(0x9308, cell, base),
        "update-cell=0x7000+0x2308 label-array=0x9000 label=97"
    );
    assert_eq!(
        super::waits::near_registered(0x8ff8, cell, base),
        "update-cell=0x7000+0x1ff8 label-array=0x9000..0x9400 offset=-0x8"
    );
    assert_eq!(
        super::waits::near_registered(0x9404, 0, 0),
        "update-cell=unregistered label-array=unregistered"
    );
}

/// Slot `0xd0` on the one barrier model: a texture transition's legacy states
/// become the layouts the enhanced-barrier specification gives them; a state
/// with no layout is refused by name.
#[test]
fn legacy_states_have_their_texture_layouts() {
    use super::barrier_states::state_layout;
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_BARRIER_LAYOUT_COMMON, D3D12_BARRIER_LAYOUT_COPY_SOURCE, D3D12_BARRIER_LAYOUT_DEPTH_STENCIL_READ,
        D3D12_BARRIER_LAYOUT_GENERIC_READ, D3D12_BARRIER_LAYOUT_RENDER_TARGET, D3D12_BARRIER_LAYOUT_SHADER_RESOURCE,
    };
    assert_eq!(state_layout(0), Ok(D3D12_BARRIER_LAYOUT_COMMON));
    assert_eq!(state_layout(0x4), Ok(D3D12_BARRIER_LAYOUT_RENDER_TARGET));
    assert_eq!(state_layout(0xC0), Ok(D3D12_BARRIER_LAYOUT_SHADER_RESOURCE));
    assert_eq!(state_layout(0x80), Ok(D3D12_BARRIER_LAYOUT_SHADER_RESOURCE));
    assert_eq!(state_layout(0x20 | 0x80), Ok(D3D12_BARRIER_LAYOUT_DEPTH_STENCIL_READ));
    assert_eq!(state_layout(COPY_SOURCE), Ok(D3D12_BARRIER_LAYOUT_COPY_SOURCE));
    assert_eq!(state_layout(0xC0 | COPY_SOURCE), Ok(D3D12_BARRIER_LAYOUT_GENERIC_READ));
    assert_eq!(state_layout(0x4 | 0x8), Err("barrier-state-layout"));
    assert_eq!(state_layout(0x10000), Err("barrier-state-layout"), "a video state");
}

/// Slots `0x250`/`0x240` on the engine's label array: only the shapes the
/// engine passes (`>=`, wait flags 0, no mask; flush `0x800`, flags 0) on an
/// 8-aligned label decode to a label; every other one keeps its named stop.
#[test]
fn only_the_engine_label_shapes_decode_to_a_label() {
    let base = 0x2_2684_7C40_00u64;
    let wait = |address: u64, comparison: u32, mask: Option<u32>, flags: u32| super::waits::ValueWait {
        address,
        comparison,
        reference: 0x49E,
        mask,
        flags,
    };
    assert_eq!(super::labels::label_wait(base, &wait(base + 0x1E8, 7, None, 0)), Some(61));
    assert_eq!(super::labels::label_wait(base, &wait(base + 0x218, 7, None, 0)), Some(67));
    assert_eq!(super::labels::label_wait(0, &wait(base + 0x1E8, 7, None, 0)), None, "no array yet");
    assert_eq!(super::labels::label_wait(base, &wait(base + 0x400, 7, None, 0)), None);
    assert_eq!(super::labels::label_wait(base, &wait(base + 0x1E8, 3, None, 0)), None);
    assert_eq!(super::labels::label_wait(base, &wait(base + 0x1E8, 7, Some(!0), 0)), None);
    assert_eq!(super::labels::label_wait(base, &wait(base + 0x308, 7, None, 1)), Some(97));
    assert_eq!(super::labels::label_wait(base, &wait(base + 0x1E8, 7, None, 2)), None, "SELECT_ENGINE_CE");
    assert_eq!(super::labels::label_wait(base, &wait(base + 0x1E8, 7, None, 3)), None);
    assert_eq!(super::labels::label_wait(base, &wait(base + 0x1EC, 7, None, 1)), None);
    let write = |address: u64, flush: u32, flags: u32| ValueWrite { address, value: 0x49E, flush, flags };
    assert_eq!(super::labels::label_write(base, &write(base + 0x1E8, 0x800, 0)), Some(61));
    assert_eq!(super::labels::label_write(base, &write(base + 0x1E8, 0, 0)), None);
    assert_eq!(super::labels::label_write(base, &write(base + 0x1E8, 0x800, 1)), None);
    assert_eq!(super::labels::label_write(base, &write(base + 0x1EC, 0x800, 0)), None);
    assert_eq!(super::labels::label_write(base, &write(base - 8, 0x800, 0)), None);
}

/// The native form of a label wait the same list's earlier write meets: a UAV
/// barrier on every resource (null), recorded in the list at the wait.
#[test]
fn an_ordered_label_wait_is_a_uav_barrier_on_every_resource() {
    use windows::Win32::Graphics::Direct3D12::{D3D12_RESOURCE_BARRIER_FLAG_NONE, D3D12_RESOURCE_BARRIER_TYPE_UAV};
    let barrier = super::labels::ordered_barrier();
    assert_eq!(barrier.Type, D3D12_RESOURCE_BARRIER_TYPE_UAV);
    assert_eq!(barrier.Flags, D3D12_RESOURCE_BARRIER_FLAG_NONE);
    // SAFETY: the UAV arm, which `Type` names.
    assert!(unsafe { barrier.Anonymous.UAV.pResource.is_none() });
}

#[test]
fn a_dispatch_past_the_group_limit_is_refused_by_name_with_its_counts() {
    assert!(!groups_over_limit(0, 0, 0));
    assert!(!groups_over_limit(65_535, 65_535, 65_535));
    assert!(groups_over_limit(65_536, 1, 1));
    assert!(groups_over_limit(1, 65_536, 1));
    assert!(groups_over_limit(1, 1, 1 << 20));
    assert!(groups_over_limit(u32::MAX, 0, 0));
    assert!(wide_in_x(65_536, 1, 1) && wide_in_x(518_400, 1, 1) && wide_in_x(1 << 20, 65_535, 65_535));
    assert!(!wide_in_x((1 << 20) + 1, 1, 1), "past the tested count");
    assert!(!wide_in_x(1, 65_536, 1) && !wide_in_x(1, 1, 65_536), "wide in x alone");
    assert!(!mesh_groups_over_limit(65_535, 64, 1));
    assert!(mesh_groups_over_limit(65_535, 65, 1), "past 2^22 groups in all");
    assert!(!mesh_groups_over_limit(1 << 11, 1 << 11, 1), "exactly 2^22");
    assert!(mesh_groups_over_limit(70_000, 1, 1));
    assert_eq!(
        groups_fields(console_slot::DISPATCH, [2_000_000, 2, 3]),
        "slot=0x70 shape=dispatch-groups-over-limit x=2000000 y=2 z=3"
    );
}
