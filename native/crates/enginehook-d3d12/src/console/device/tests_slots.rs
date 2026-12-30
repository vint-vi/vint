//! Slot-table tests of the create-device contract: every offset the engine
//! calls is installed (a native slot or a named stop, never `E_NOTIMPL`), the
//! new named stops, and the native heap / query heap / command signature /
//! readback slots on a real adapter.

use super::*;
use super::tests::*;
use crate::console::list::LIST_IID;
use windows::Win32::Graphics::Direct3D12::{
    ID3D12CommandSignature, ID3D12QueryHeap, ID3D12Resource,
    D3D12_INDIRECT_ARGUMENT_TYPE_DRAW_INDEXED, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::Interface;

/// Every offset the create-device contract's slot table lists: the 41 offsets
/// the engine reaches plus the refusal-only rows (`0x50/0x58`, `0xb0/0xb8`,
/// `0xe0/0xe8`).
const CONTRACT_OFFSETS: [usize; 47] = [
    0x00, 0x10, 0x40, 0x48, 0x50, 0x58, 0x70, 0x78, 0x80, 0x88, 0x90, 0x98, 0xa0, 0xa8, 0xb0,
    0xb8, 0xc0, 0xc8, 0xd0, 0xd8, 0xe0, 0xe8, 0x120, 0x138, 0x148, 0x180, 0x188, 0x190, 0x1b8,
    0x1c8, 0x1e8, 0x1f0, 0x218, 0x230, 0x238, 0x248, 0x250, 0x270, 0x278, 0x280, 0x288, 0x2b0,
    0x328, 0x360, 0x3b8, 0x3f8, 0x420,
];

const HEAP_IID: Iid = object::guid(
    0x8efb471d,
    0x616c,
    0x4f49,
    [0x90, 0xf7, 0x12, 0x7b, 0xb7, 0x63, 0xfa, 0x51],
);
const QUERY_HEAP_IID: Iid = object::guid(
    0x0d9658ae,
    0xed45,
    0x469e,
    [0xa6, 0x1d, 0x97, 0x0e, 0xc5, 0x83, 0xca, 0xb4],
);
const SIGNATURE_IID: Iid = object::guid(
    0xc36a797c,
    0xec80,
    0x4f0a,
    [0x89, 0x85, 0xa7, 0xb2, 0x47, 0x50, 0x82, 0xd1],
);
const RESOURCE_IID: Iid = object::guid(
    0x696442be,
    0xa72e,
    0x4059,
    [0xbc, 0x79, 0x5b, 0x5c, 0x98, 0x04, 0x0f, 0xad],
);

#[test]
fn no_offset_of_the_contract_table_answers_e_notimpl() {
    let base: [*const (); DEVICE_SLOTS] = object::missing_table::<0, DEVICE_SLOTS>();
    for offset in CONTRACT_OFFSETS.into_iter().chain([0x428]) {
        assert_ne!(
            entry(offset),
            base[offset / 8],
            "slot {offset:#x} is still the object base's E_NOTIMPL"
        );
    }
}

#[test]
fn the_new_stops_carry_the_contracts_names() {
    for (offset, name) in [
        (0x190, "device-lost"),
        (0x3b8, "device-lost"),
        (0x420, "device-lost"),
        (0x250, "page-pool-registration"),
        (0x328, "state-object-unported"),
        (0x360, "resource-layout-unported"),
    ] {
        assert_eq!(refusal_name(offset), Some(name), "slot {offset:#x}");
        let text = stopped(move || {
            slot_body(offset, SlotArgs::default());
        });
        assert!(text.contains(name), "slot {offset:#x}: {text}");
    }
}

#[test]
fn the_native_slots_are_no_longer_stops() {
    for offset in [slot::DESCRIPTOR_HEAP, slot::COMMITTED_RESOURCE, slot::QUERY_HEAP, slot::SIGNATURE_CREATE] {
        assert_eq!(refusal_name(offset), None, "slot {offset:#x}");
    }
    assert_eq!(entry(slot::DESCRIPTOR_HEAP), create_descriptor_heap as *const ());
    assert_eq!(entry(slot::QUERY_HEAP), create_query_heap as *const ());
    assert_eq!(entry(slot::SIGNATURE_CREATE), create_command_signature as *const ());
    assert_eq!(entry(slot::COMMITTED_RESOURCE), create_committed_resource as *const ());
}

fn heap_desc(heap_type: u32, count: u32, flags: u32) -> DescriptorHeapDesc {
    DescriptorHeapDesc { heap_type, count, flags, node_mask: 1 }
}

#[test]
fn the_bring_up_heaps_decode_and_the_placed_heap_is_named() {
    // SAMPLER 128 visible, SAMPLER 128, RTV 4096, DSV 2048, CPU CBV_SRV_UAV 3128.
    for desc in [
        heap_desc(1, 128, 1),
        heap_desc(0, 3128, 0),
    ] {
        assert!(matches!(descriptor_heap_shape(&desc), Ok(HeapPlan::Plain(_))), "{desc:?}");
    }
    // RTV 4096, DSV 2048 and the CPU samplers: engine RAM at the CPU start (free-list links),
    // the native heap at the same index.
    use crate::descriptor::targets::TargetKind;
    assert!(matches!(descriptor_heap_shape(&heap_desc(2, 4096, 0)), Ok(HeapPlan::Target(TargetKind::Rtv, _))));
    assert!(matches!(descriptor_heap_shape(&heap_desc(3, 2048, 0)), Ok(HeapPlan::Target(TargetKind::Dsv, _))));
    assert_eq!(
        descriptor_heap_shape(&heap_desc(0, 100_000, 1)),
        Ok(HeapPlan::Placed { count: 100_000 }),
        "the placed shader-visible heap is the identity heap"
    );
    // The visible sampler heap holds the immediate samplers above the title's.
    match descriptor_heap_shape(&heap_desc(1, 128, 1)) {
        Ok(HeapPlan::Plain(native)) => assert_eq!(native.NumDescriptors, 2048),
        other => panic!("{other:?}"),
    }
    match descriptor_heap_shape(&heap_desc(1, 128, 0)) {
        Ok(HeapPlan::Target(TargetKind::Sampler, native)) => assert_eq!(native.NumDescriptors, 128),
        other => panic!("{other:?}"),
    }
    for (desc, shape) in [
        (heap_desc(1, 1025, 1), "sampler-heap-immediate-overlap"),
        (heap_desc(2, 8, 1), "descriptor-heap-visibility"),
        (heap_desc(4, 8, 0), "descriptor-heap-type"),
        (heap_desc(2, 0, 0), "descriptor-heap-count"),
        (heap_desc(2, 8, 2), "descriptor-heap-flags"),
        (DescriptorHeapDesc { node_mask: 0, ..heap_desc(2, 8, 0) }, "descriptor-heap-node-mask"),
    ] {
        assert_eq!(descriptor_heap_shape(&desc).unwrap_err(), shape, "{desc:?}");
    }
}

/// The engine's placed desc: the 16-byte desc and the two qwords the engine
/// stores after it.
#[repr(C)]
struct PlacedDesc {
    desc: DescriptorHeapDesc,
    tail: PlacedHeapTail,
}

enginehook_contract::test_card::card_test! {
because "WARP's view descriptors are not the 32 bytes the title's heap needs";
fn the_placed_heap_answers_the_engine_start_and_the_native_gpu_start() {
    let (_device, console) = console_on(enginehook_contract::test_card::card().device());
    // Engine RAM stands in for R1: the identity heap never touches it.
    let r1 = vec![0u8; 64 * 32 + 32];
    let base = (r1.as_ptr() as u64 + 31) & !31;
    let placed = PlacedDesc {
        desc: heap_desc(0, 64, 1),
        tail: PlacedHeapTail { base, bytes: 64 * 32 },
    };
    let mut out: This = std::ptr::null();
    let answer = descriptor_heap_body(console, &placed.desc, &HEAP_IID, &mut out);
    assert_eq!(answer, object::S_OK);
    let heap = unsafe { &*out.cast::<crate::descriptor::console_heap::ConsoleDescriptorHeap>() };
    assert_eq!(heap.cpu() as u64, base, "the engine's check of the CPU start passes");
    let identity = crate::descriptor::identity::get().expect("published");
    assert_eq!(heap.gpu(), identity.gpu_start());
    // The engine's bias makes its handle the native one.
    let bias = heap.gpu().wrapping_sub(base);
    assert_eq!((base + 5 * 32).wrapping_add(bias), identity.gpu_start() + 5 * 32);
    assert!(identity.contains_gpu(identity.gpu_start() + 63 * 32));
    assert!(!identity.contains_gpu(identity.gpu_start() + 64 * 32));
    // A second placed heap is a second index space: named.
    let text = stopped(move || {
        let placed = PlacedDesc { desc: heap_desc(0, 64, 1), tail: PlacedHeapTail { base, bytes: 64 * 32 } };
        let mut out: This = std::ptr::null();
        descriptor_heap_body(console, &placed.desc, &HEAP_IID, &mut out);
    });
    assert!(text.contains("descriptor-identity-second"), "{text}");
}
}

#[test]
fn the_plain_heaps_are_console_faces_of_native_heaps() {
    let (device, console) = console_on_host();
    for desc in [heap_desc(1, 128, 1), heap_desc(0, 3128, 0)] {
        let mut out: This = std::ptr::null();
        assert_eq!(descriptor_heap_body(console, &desc, &HEAP_IID, &mut out), object::S_OK);
        let heap = unsafe { &*out.cast::<crate::descriptor::console_heap::ConsoleDescriptorHeap>() };
        assert!(heap.fronts_native());
        // The handle model knows the heap by its native CPU start.
        let range = crate::descriptor::heaps::find(heap.cpu(), 1).expect("registered");
        assert_eq!(range.count, desc.count);
        assert_eq!(range.heap_type, desc.heap_type);
        assert_eq!(range.gpu_start.is_some(), desc.flags == 1);
        assert_eq!(heap.gpu(), range.gpu_start.unwrap_or(0));
        assert_eq!(object::release_boxed::<crate::descriptor::console_heap::ConsoleDescriptorHeap>(out), 0);
    }
    drop(device);
    assert_eq!(object::release_boxed::<ConsoleDevice>(console), 0);
}

/// The engine writes `index + 1` into the first dword of each CPU sampler
/// before it creates any: the memory is its own.
#[test]
fn the_cpu_sampler_heap_answers_memory_the_engine_can_write() {
    // The only unit test that creates this heap (one live heap per kind).
    use crate::descriptor::targets::{self, TargetKind};
    let (device, console) = console_on_host();
    let mut out: This = std::ptr::null();
    assert_eq!(descriptor_heap_body(console, &heap_desc(1, 128, 0), &HEAP_IID, &mut out), object::S_OK);
    let heap = unsafe { &*out.cast::<crate::descriptor::console_heap::ConsoleDescriptorHeap>() };
    let range = targets::range(TargetKind::Sampler).expect("published");
    assert_eq!((heap.cpu(), heap.gpu()), (range.engine_start, 0));
    assert_eq!(range.span, 128 * range.increment);
    for i in 0..128 {
        unsafe { ((heap.cpu() + i * range.increment) as *mut u32).write(i as u32 + 1) };
    }
    assert_eq!(range.native_run(heap.cpu() + 127 * range.increment, 1), Some(range.native_start + 127 * range.increment));
    assert_eq!(object::release_boxed::<crate::descriptor::console_heap::ConsoleDescriptorHeap>(out), 0);
    assert!(targets::range(TargetKind::Sampler).is_none(), "retired");
    drop(device);
    assert_eq!(object::release_boxed::<ConsoleDevice>(console), 0);
}

#[test]
fn the_rtv_heap_answers_engine_ram_with_the_native_heap_at_the_same_index() {
    // The only unit test that creates an RTV heap (the target identity is
    // process-wide, one live heap per type).
    use crate::descriptor::heaps::{find, native_rtv};
    use windows::Win32::Graphics::Direct3D12::D3D12_CPU_DESCRIPTOR_HANDLE;
    let (device, console) = console_on_host();
    let desc = heap_desc(2, 64, 0);
    let mut out: This = std::ptr::null();
    assert_eq!(descriptor_heap_body(console, &desc, &HEAP_IID, &mut out), object::S_OK);
    let heap = unsafe { &*out.cast::<crate::descriptor::console_heap::ConsoleDescriptorHeap>() };
    assert!(heap.fronts_native());
    let engine = heap.cpu();
    assert!(find(engine, 1).is_none(), "not a plain heap");
    // The engine writes its free-list links into the RAM it was answered.
    let increment = unsafe {
        device.GetDescriptorHandleIncrementSize(windows::Win32::Graphics::Direct3D12::D3D12_DESCRIPTOR_HEAP_TYPE_RTV)
    } as usize;
    for i in 0..64 {
        unsafe { ((engine + i * increment) as *mut u32).write(i as u32 + 1) };
    }
    let first = native_rtv(D3D12_CPU_DESCRIPTOR_HANDLE { ptr: engine }).expect("translated").ptr;
    let last = native_rtv(D3D12_CPU_DESCRIPTOR_HANDLE { ptr: engine + 63 * increment }).expect("translated").ptr;
    assert_eq!(last - first, 63 * increment);
    assert!(native_rtv(D3D12_CPU_DESCRIPTOR_HANDLE { ptr: engine + 64 * increment }).is_none());
    // Slot 0xa0 at an engine handle: the native RTV lands at the same index.
    let target = render_target(&device);
    let view = windows::Win32::Graphics::Direct3D12::D3D12_RENDER_TARGET_VIEW_DESC {
        Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT(28),
        ViewDimension: windows::Win32::Graphics::Direct3D12::D3D12_RTV_DIMENSION(4),
        ..Default::default()
    };
    render_target_view_body(console, target.as_raw(), &view, engine + 5 * increment);
    let raw = target.as_raw() as usize;
    let text = stopped(move || {
        render_target_view_body(console, raw as *mut c_void, &view, engine + 1);
    });
    assert!(text.contains("descriptor-rtv-destination"), "{text}");
    assert_eq!(object::release_boxed::<crate::descriptor::console_heap::ConsoleDescriptorHeap>(out), 0);
    assert!(native_rtv(D3D12_CPU_DESCRIPTOR_HANDLE { ptr: engine }).is_none(), "retired with the object");
    drop(device);
    assert_eq!(object::release_boxed::<ConsoleDevice>(console), 0);
}

/// A committed 16x16 R8G8B8A8 render target on `device`.
fn render_target(device: &ID3D12Device) -> windows::Win32::Graphics::Direct3D12::ID3D12Resource {
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
    let props = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
        Width: 16,
        Height: 16,
        DepthOrArraySize: 1,
        MipLevels: 1,
        Format: DXGI_FORMAT_R8G8B8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
        ..Default::default()
    };
    let mut resource: Option<ID3D12Resource> = None;
    unsafe {
        device
            .CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut resource)
            .expect("render target");
    }
    resource.expect("render target")
}

#[test]
fn a_heap_asked_under_a_foreign_iid_stops_by_name() {
    let (_device, console) = console_on_host();
    let text = stopped(move || {
        let mut out: This = std::ptr::null();
        descriptor_heap_body(console, &heap_desc(2, 8, 0), &LIST_IID, &mut out);
    });
    assert!(text.contains("descriptor-heap-iid"), "{text}");
}

#[test]
fn the_query_heap_types_are_the_contracts_two() {
    for (heap_type, expected) in [(0, "occlusion"), (2, "pipeline-statistics")] {
        let native = query_heap_shape(&QueryHeapDesc { heap_type, count: 16, node_mask: 1 }).expect(expected);
        assert_eq!(native.Count, 16);
        assert_eq!(native.Type.0, heap_type as i32, "{expected}");
    }
    for (desc, shape) in [
        (QueryHeapDesc { heap_type: 1, count: 4, node_mask: 1 }, "query-heap-type"),
        (QueryHeapDesc { heap_type: 0, count: 0, node_mask: 1 }, "query-heap-count"),
        (QueryHeapDesc { heap_type: 0, count: 4, node_mask: 2 }, "query-heap-node-mask"),
    ] {
        assert_eq!(query_heap_shape(&desc).unwrap_err(), shape);
    }
}

#[test]
fn the_query_heap_is_a_native_query_heap() {
    let (_device, console) = console_on_host();
    for heap_type in [0, 2] {
        let mut out: This = std::ptr::null();
        let desc = QueryHeapDesc { heap_type, count: 32, node_mask: 1 };
        assert_eq!(query_heap_body(console, &desc, &QUERY_HEAP_IID, &mut out), object::S_OK);
        drop(unsafe { ID3D12QueryHeap::from_raw(out.cast_mut().cast()) });
    }
    assert_eq!(object::release_boxed::<ConsoleDevice>(console), 0);
}

fn indirect_arg(kind: i32) -> ConsoleArgumentDesc {
    ConsoleArgumentDesc { kind, fields: [0; 3] }
}

#[test]
fn the_command_signature_decodes_known_argument_types_only() {
    let draw = [indirect_arg(D3D12_INDIRECT_ARGUMENT_TYPE_DRAW_INDEXED.0)];
    let ok = CommandSignatureDesc { byte_stride: 20, arg_count: 1, args: draw.as_ptr(), node_mask: 0 };
    assert_eq!(command_signature_shape(&ok).map(|args| args.len()), Ok(1));
    let unknown = [indirect_arg(99)];
    let bad = CommandSignatureDesc { args: unknown.as_ptr(), ..ok };
    assert_eq!(command_signature_shape(&bad).err(), Some("command-signature-arg-type"));
    let none = CommandSignatureDesc { arg_count: 0, ..ok };
    assert_eq!(command_signature_shape(&none).err(), Some("command-signature-args"));
    let node = CommandSignatureDesc { node_mask: 2, ..ok };
    assert_eq!(command_signature_shape(&node).err(), Some("command-signature-node-mask"));
}

#[test]
fn the_command_signature_is_a_native_command_signature() {
    let (_device, console) = console_on_host();
    let draw = [indirect_arg(D3D12_INDIRECT_ARGUMENT_TYPE_DRAW_INDEXED.0)];
    let desc = CommandSignatureDesc { byte_stride: 20, arg_count: 1, args: draw.as_ptr(), node_mask: 0 };
    let mut out: This = std::ptr::null();
    assert_eq!(
        command_signature_body(console, &desc, std::ptr::null(), &SIGNATURE_IID, &mut out),
        object::S_OK
    );
    drop(unsafe { ID3D12CommandSignature::from_raw(out.cast_mut().cast()) });
    let unknown = [indirect_arg(99)];
    let bad = CommandSignatureDesc { args: unknown.as_ptr(), ..desc };
    let text = stopped(move || {
        let mut out: This = std::ptr::null();
        command_signature_body(console, &bad, std::ptr::null(), &SIGNATURE_IID, &mut out);
    });
    assert!(text.contains("command-signature-arg-type"), "{text}");
    assert_eq!(object::release_boxed::<ConsoleDevice>(console), 0);
}

fn readback_props() -> HeapPropsDesc {
    HeapPropsDesc { heap_type: 3, cpu_page: 0, pool: 0, creation_node: 1, visible_node: 1 }
}

fn buffer_desc(bytes: u64) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: bytes,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    }
}

const COPY_DEST: u32 = 0x400;

#[test]
fn only_the_query_readback_buffer_is_a_committed_resource() {
    let null = std::ptr::null();
    assert_eq!(
        readback_buffer_shape(&readback_props(), 0, &buffer_desc(4096), COPY_DEST, null),
        Ok(ReadbackBufferPlan { bytes: 4096 })
    );
    let upload = HeapPropsDesc { heap_type: 2, ..readback_props() };
    let default = HeapPropsDesc { heap_type: 1, ..readback_props() };
    for props in [upload, default] {
        assert_eq!(
            readback_buffer_shape(&props, 0, &buffer_desc(64), COPY_DEST, null),
            Err("committed-resource-unported")
        );
    }
    assert_eq!(
        readback_buffer_shape(&readback_props(), 0, &buffer_desc(64), 0, null),
        Err("committed-resource-unported")
    );
    let mut texture = buffer_desc(64);
    texture.Dimension = windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_DIMENSION_TEXTURE2D;
    assert_eq!(
        readback_buffer_shape(&readback_props(), 0, &texture, COPY_DEST, null),
        Err("committed-resource-unported")
    );
    assert_eq!(
        readback_buffer_shape(&readback_props(), 0, &buffer_desc(0), COPY_DEST, null),
        Err("committed-resource-unported")
    );
}

#[test]
fn the_readback_buffer_is_a_native_resource_and_other_shapes_stop() {
    let (_device, console) = console_on_host();
    let mut out: This = std::ptr::null();
    assert_eq!(
        committed_resource_body(
            console,
            &readback_props(),
            0,
            &buffer_desc(8192),
            COPY_DEST,
            std::ptr::null(),
            &RESOURCE_IID,
            &mut out,
        ),
        object::S_OK
    );
    let resource = unsafe { ID3D12Resource::from_raw(out.cast_mut().cast()) };
    assert_eq!(unsafe { resource.GetDesc() }.Width, 8192);
    let text = stopped(move || {
        let mut out: This = std::ptr::null();
        let props = HeapPropsDesc { heap_type: 1, ..readback_props() };
        committed_resource_body(
            console,
            &props,
            0,
            &buffer_desc(8192),
            COPY_DEST,
            std::ptr::null(),
            &RESOURCE_IID,
            &mut out,
        );
    });
    assert!(text.contains("committed-resource-unported"), "{text}");
    drop(resource);
    assert_eq!(object::release_boxed::<ConsoleDevice>(console), 0);
}
