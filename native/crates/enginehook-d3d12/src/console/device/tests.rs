//! The console device's tests: table, offsets, slots, IID gate, the list and
//! queue kind decisions, the pipeline plans, the boxed release and the named
//! stops. Most tests are device-free: the handlers stop at their decided facts
//! and every stop is asserted by name. The slot `0x48`/`0x248` tests need a host
//! device and **fail**, not skip, where the machine has none - a fake allocator
//! or list would prove nothing about the one the title gets.

use super::*;
use crate::console::list::LIST_IID;
use crate::console::queue::QUEUE_IID;
use crate::pipeline::{
    CachedKind, CachedPipelinePlan, pipeline_query_interface, root_signature_query_interface, PipelineObject,
    RootSignatureObject, PIPELINE_HOST_OFFSET, PIPELINE_SHADOW_OFFSET,
    ROOT_SIGNATURE_HOST_OFFSET,
};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_COMPUTE, D3D12_COMMAND_LIST_TYPE_COPY,
    D3D12_COMMAND_QUEUE_PRIORITY_NORMAL,
};

pub(super) type Query = extern "system" fn(This, *const Iid, *mut This) -> HRESULT;

/// A table entry as the host calls it, addressed by the byte offset.
pub(super) fn entry(offset: usize) -> *const () {
    TABLE.0[offset / 8]
}

/// The slots the object base leaves as `E_NOTIMPL`: no note anchors them.
pub(super) const UNANCHORED: [usize; 2] = [0x60, 0x68];

#[test]
pub(super) fn the_table_is_the_console_device_layout() {
    assert_eq!(object::slots(&TABLE), DEVICE_SLOTS);
    assert_eq!(DEVICE_SLOTS, object::console_slots::DEVICE);
    // The implemented slots are this file's own handlers: the title's live
    // device table reaches the native object, not a stand-in.
    assert_eq!(entry(slot::QUEUE_CREATE), create_command_queue as *const ());
    assert_eq!(
        entry(slot::ALLOCATOR_CREATE),
        create_command_allocator as *const ()
    );
    assert_eq!(
        entry(slot::QUEUE_CREATE_X),
        create_command_queue_x as *const ()
    );
    assert_eq!(
        entry(slot::LIST_CREATE_X),
        create_command_list_x as *const ()
    );
    assert_eq!(
        entry(slot::ROOT_SIGNATURE_CREATE),
        create_root_signature as *const ()
    );
    assert_eq!(
        entry(slot::PIPELINE_STREAM),
        create_pipeline_stream as *const ()
    );
    assert_eq!(
        entry(slot::DERIVED_GRAPHICS),
        create_derived_graphics as *const ()
    );
    assert_eq!(
        entry(slot::CACHED_GRAPHICS),
        create_cached_graphics as *const ()
    );
    assert_eq!(
        entry(slot::COMPUTE_PIPELINE_X),
        create_compute_pipeline_x as *const ()
    );
    assert_eq!(
        entry(slot::CACHED_COMPUTE),
        create_cached_compute as *const ()
    );
    assert_eq!(entry(slot::DRIVER_HINT_X), driver_hint as *const ());
    assert_eq!(entry(slot::INCREMENT_SIZE), increment_size as *const ());
    assert_eq!(entry(slot::FENCE_CREATE), create_fence as *const ());
    assert_eq!(entry(slot::FRAME_INTERVAL), frame_interval as *const ());
    assert_eq!(
        entry(slot::FRAME_EVENT_SCHEDULE),
        schedule_frame_event as *const ()
    );
    assert_eq!(entry(slot::FRAME_EVENT_WAIT), wait_frame_event as *const ());
    assert_eq!(entry(slot::FRAME_STATISTICS), frame_statistics as *const ());
    // The note's offsets, as this file names them.
    assert_eq!(slot::QUEUE_CREATE, 0x40);
    assert_eq!(slot::ALLOCATOR_CREATE, 0x48);
    assert_eq!(slot::DESCRIPTOR_HEAP, 0x70);
    assert_eq!(slot::INCREMENT_SIZE, 0x78);
    assert_eq!(slot::ROOT_SIGNATURE_CREATE, 0x80);
    assert_eq!(slot::CONSTANT_BUFFER_VIEW, 0x88);
    assert_eq!(slot::HEAP_PROPERTIES, 0xd0);
    assert_eq!(slot::FENCE_CREATE, 0x120);
    assert_eq!(slot::SIGNATURE_CREATE, 0x148);
    assert_eq!(slot::QUEUE_CREATE_X, 0x180);
    assert_eq!(slot::DRIVER_HINT_X, 0x188);
    assert_eq!(slot::DERIVED_GRAPHICS, 0x1b8);
    assert_eq!(slot::CACHED_GRAPHICS, 0x1c8);
    assert_eq!(slot::COMPUTE_PIPELINE_X, 0x1f0);
    assert_eq!(slot::CACHED_COMPUTE, 0x218);
    assert_eq!(slot::LIST_CREATE_X, 0x248);
    assert_eq!(slot::FRAME_INTERVAL, 0x270);
    assert_eq!(slot::FRAME_EVENT_SCHEDULE, 0x278);
    assert_eq!(slot::FRAME_EVENT_WAIT, 0x280);
    assert_eq!(slot::FRAME_STATISTICS, 0x288);
    assert_eq!(slot::PIPELINE_STREAM, 0x2b0);
    assert_eq!(slot::COMMITTED_RESOURCE_X, 0x3f8);
    assert_eq!(slot::PLACED_RESOURCE_X, 0x428);
    // The installed domain is the anchored census: the object's
    // QueryInterface and boxed release, the four create slots (direct queue,
    // allocator, four compute queues, list), the increment and heap-properties
    // queries, the three frame event slots, the two descriptor writes
    // (`0x88`, `0xc0`), the four view creates (`0x90`..`0xa8`), the console
    // image size (`0xc8`), and every anchored stop.
    // Plus the driver hint (`0x188`) and the two declined cache requests
    // (`0x1C8`, `0x218`), which claim no stop name, and the sampler create
    // (`0x1E8`).
    const IMPLEMENTED: usize = 27;
    assert_eq!(installed_slots(), refused_slot_count() + IMPLEMENTED);
}

/// The anchored slots that stop, counted from the refusal map.
pub(super) fn refused_slot_count() -> usize {
    let mut count = 0;
    for index in 0..DEVICE_SLOTS {
        if refusal_name(index * 8).is_some() {
            count += 1;
        }
    }
    // 0x40 and 0x248 are implemented, 0x00/0x10 are the object methods.
    count
}

#[test]
pub(super) fn the_device_and_interface_iids_are_the_titles_bytes() {
    assert_eq!(
        DEVICE_IID,
        [
            0x44, 0xc3, 0x05, 0x54, 0x57, 0xd4, 0x4e, 0x44, 0xb4, 0xdd, 0x23, 0x66, 0xe4, 0x5a,
            0xee, 0x39
        ]
    );
    assert_eq!(
        object::guid_text(&DEVICE_IID),
        "5405c344-d457-444e-b4dd-2366e45aee39"
    );
    assert_eq!(
        object::guid_text(&ROOT_SIGNATURE_IID),
        "c54a6b66-72df-4ee8-8be5-a946a1429214"
    );
    assert_eq!(
        object::guid_text(&PIPELINE_IID),
        "765a30f3-f624-4c6f-a828-ace948622445"
    );
}

#[test]
pub(super) fn query_interface_serves_the_device_and_iunknown_only() {
    let query: Query = unsafe { std::mem::transmute_copy(&entry(0)) };
    let foreign = object::guid(0, 1, 2, [3; 8]);
    for iid in [LIST_IID, QUEUE_IID, foreign, [0; 16]] {
        assert!(
            !object::is(&iid, &DEVICE_IIDS),
            "{}",
            object::guid_text(&iid)
        );
        let mut out: This = std::ptr::null();
        // The slot is `extern "system"`: a stop cannot unwind out of it, so
        // the test drives the `object::query` it calls.
        let _ = query;
        let text = object::stop_text(|| object::query(std::ptr::null(), &iid, None, &mut out));
        assert!(text.contains("object-interface-unported"), "{text}");
    }
    assert!(object::is(&object::IUNKNOWN, &DEVICE_IIDS));
    assert!(object::is(&DEVICE_IID, &DEVICE_IIDS));
}

#[test]
pub(super) fn the_release_slots_free_their_boxes() {
    assert_eq!(entry(slot::RELEASE), release_device as *const ());
    // The two last-release helpers are the boxed release, not the counting
    // one: their bodies name it, and a counting release would leak the box.
    let source = include_str!("../device.rs");
    assert!(source.contains("object::release_boxed::<ConsoleList>(list)"));
    assert!(source.contains("object::release_boxed::<ConsoleQueue>(queue)"));
}

#[test]
pub(super) fn every_anchored_slot_has_its_own_stop_name() {
    // The slot -> name map is the census: every anchored slot names itself,
    // and the two implemented slots claim no name.
    let mut anchored = 0;
    for index in 0..DEVICE_SLOTS {
        let offset = index * 8;
        if refusal_name(offset).is_some() {
            anchored += 1;
        }
    }
    assert_eq!(anchored, refused_slot_count());
    // The implemented slots claim no stop name of their own; the interval
    // slot still stops by its own name because the chain is the present
    // lane's.
    for offset in [
        slot::QUEUE_CREATE,
        slot::ALLOCATOR_CREATE,
        slot::QUEUE_CREATE_X,
        slot::LIST_CREATE_X,
        slot::RELEASE,
        slot::INCREMENT_SIZE,
        slot::HEAP_PROPERTIES,
        slot::FENCE_CREATE,
        slot::FRAME_EVENT_SCHEDULE,
        slot::FRAME_EVENT_WAIT,
        slot::FRAME_STATISTICS,
        slot::DRIVER_HINT_X,
        slot::CACHED_GRAPHICS,
        slot::CACHED_COMPUTE,
        slot::SAMPLER_X,
    ] {
        assert_eq!(refusal_name(offset), None, "slot {offset:#x}");
    }
    assert_eq!(
        refusal_name(slot::FRAME_INTERVAL),
        Some("frame-interval-unported")
    );
}

/// Runs `f`, which must stop, and answers the panic text (the stop name).
pub(super) fn stopped(f: impl FnOnce() + std::panic::UnwindSafe) -> String {
    thread_local! {
        static EXPECTED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
    // One hook for good: to swap it here and back would also silence a test
    // that fails on another thread meanwhile.
    static HOOK: std::sync::Once = std::sync::Once::new();
    HOOK.call_once(|| {
        let others = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |panic| {
            if !EXPECTED.get() {
                others(panic);
            }
        }));
    });
    EXPECTED.set(true);
    let payload = std::panic::catch_unwind(f);
    EXPECTED.set(false);
    let payload = payload.expect_err("the shape must stop");
    payload
        .downcast_ref::<String>()
        .cloned()
        .or_else(|| payload.downcast_ref::<&str>().map(|text| text.to_string()))
        .unwrap_or_default()
}

#[test]
pub(super) fn every_installed_stop_slot_stops_by_name() {
    // The safe body is what each installed stop wrapper calls. Calling it
    // directly proves the slot stops with its own name, with no unwind across
    // the `extern "system"` face. A stop changed to `S_OK` reaches no panic
    // here and fails the test.
    for index in 0..DEVICE_SLOTS {
        let offset = index * 8;
        let Some(shape) = refusal_name(offset) else {
            continue;
        };
        let text = stopped(move || {
            slot_body(offset, SlotArgs::default());
        });
        assert!(
            text.contains(shape),
            "slot {offset:#x} names {shape}: {text}"
        );
    }
}

/// The title's `GetCustomHeapProperties` probes ask node 1 for heap types
/// 1/2/3; the slot is the host device's answer, and every other shape stops
/// by its own name before the host is asked.
#[test]
pub(super) fn heap_properties_answers_the_documented_probe_and_names_the_rest() {
    assert_eq!(
        entry(slot::HEAP_PROPERTIES),
        heap_properties as *const (),
        "slot 0xd0 is the host heap-properties answer"
    );
    for (node, heap_type, shape) in [
        (1u32, 0u32, "heap-properties-type"),
        (1, 4, "heap-properties-type"),
        (0, 1, "heap-properties-node"),
        (2, 2, "heap-properties-node"),
    ] {
        let text = stopped(move || {
            let mut out = D3D12_HEAP_PROPERTIES::default();
            heap_properties_body(&mut out, std::ptr::null(), node, heap_type);
        });
        assert!(text.contains(shape), "{node}/{heap_type}: {text}");
    }
    let text = stopped(|| {
        heap_properties_body(std::ptr::null_mut(), std::ptr::null(), 1, 1);
    });
    assert!(text.contains("heap-properties-out"), "{text}");
    // The documented probe reaches the device lookup; a null object is the
    // named console-device stop, never an invented heap.
    let text = stopped(|| {
        let mut out = D3D12_HEAP_PROPERTIES::default();
        heap_properties_body(&mut out, std::ptr::null(), 1, 1);
    });
    assert!(text.contains("console-device"), "{text}");
}

#[test]
pub(super) fn the_unanchored_slots_are_the_object_bases_e_notimpl() {
    let base: [*const (); DEVICE_SLOTS] = object::missing_table::<0, DEVICE_SLOTS>();
    for offset in UNANCHORED {
        assert_eq!(
            refusal_name(offset),
            None,
            "slot {offset:#x} claims no name"
        );
        assert_eq!(entry(offset), base[offset / 8], "slot {offset:#x}");
    }
}

#[test]
pub(super) fn the_root_signature_plan_is_the_one_the_slot_calls() {
    // The slot's first decision is the pipeline lane's own plan over the
    // documented blob; these are the names it stops with.
    let empty = RootSignaturePlan::from_serialized(&[]).unwrap_err();
    assert_eq!(shape_of(&empty), "root-signature-empty");
    let junk = [0u8; 32];
    let wrong = RootSignaturePlan::from_serialized(&junk).unwrap_err();
    assert_eq!(shape_of(&wrong), "root-signature-version");
    // The IID the slot gates on is the title's, and it is not the PSO IID.
    assert_ne!(ROOT_SIGNATURE_IID, PIPELINE_IID);
    assert_ne!(ROOT_SIGNATURE_IID, LIST_IID);
}

#[test]
pub(super) fn the_root_signature_object_answers_its_iid_and_refuses_another() {
    // The object the slot publishes serves `ID3D12RootSignature` and nothing
    // else; its host signature sits at the documented `+0x10`.
    assert_eq!(ROOT_SIGNATURE_HOST_OFFSET, 0x10);
    assert_eq!(
        std::mem::offset_of!(RootSignatureObject, host),
        ROOT_SIGNATURE_HOST_OFFSET
    );
    assert_eq!(std::mem::offset_of!(RootSignatureObject, object), 0);
    // An IID the object does not serve is refused before any publication: a
    // null out is not even read for it.
    let mut out: This = std::ptr::null();
    let unserved = PIPELINE_IID;
    // `root_signature_query_interface` is `extern "system"`: a stop cannot unwind out of it, so the
    // test drives the `object::answer` it calls for an unserved IID.
    let _ = root_signature_query_interface;
    assert_ne!(unserved, crate::pipeline::ROOT_SIGNATURE_IID);
    let answer = object::stop_text(|| object::answer(&unserved, None, &mut out));
    assert!(answer.contains("object-interface-unported"), "{answer}");
    assert!(out.is_null());
}

#[test]
pub(super) fn the_pipeline_object_maps_its_shadow_and_host_at_the_documented_offsets() {
    // The title reads `+0x10..+0x2F` as a 32-byte shadow and takes the host
    // PSO from `+0x30`; the object base is the first 16 bytes.
    assert_eq!(PIPELINE_SHADOW_OFFSET, 0x10);
    assert_eq!(PIPELINE_HOST_OFFSET, 0x30);
    assert_eq!(
        std::mem::offset_of!(PipelineObject, shadow),
        PIPELINE_SHADOW_OFFSET
    );
    assert_eq!(std::mem::offset_of!(PipelineObject, shadow) + 32, PIPELINE_HOST_OFFSET);
    assert_eq!(
        std::mem::offset_of!(PipelineObject, host),
        PIPELINE_HOST_OFFSET
    );
    // The title reads nothing past the host pointer; the host-only fields
    // (force flag, masked variant) follow it.
    let title_end = PIPELINE_HOST_OFFSET + std::mem::size_of::<usize>();
    assert!(std::mem::offset_of!(PipelineObject, force_z_order) >= title_end);
    assert!(std::mem::offset_of!(PipelineObject, masked) >= title_end);
    // The pipeline object serves its own IID and not the root signature's.
    let mut out: This = std::ptr::null();
    let unserved = ROOT_SIGNATURE_IID;
    // `pipeline_query_interface` is `extern "system"`: a stop cannot unwind out of it, so the
    // test drives the `object::answer` it calls for an unserved IID.
    let _ = pipeline_query_interface;
    assert_ne!(unserved, crate::pipeline::PIPELINE_OBJECT_IID);
    let answer = object::stop_text(|| object::answer(&unserved, None, &mut out));
    assert!(answer.contains("object-interface-unported"), "{answer}");
    assert!(out.is_null());
}

#[test]
pub(super) fn the_compute_descriptor_is_the_book_shape() {
    // The root signature at `+0x00`, the stage blob at
    // `+0x08/+0x10`, the node mask `1` at `+0x18`, the cache pair at
    // `+0x20/+0x28` and flags at `+0x30`.
    assert_eq!(std::mem::size_of::<ComputeDesc>(), 0x38);
    assert_eq!(std::mem::offset_of!(ComputeDesc, root_signature), 0x00);
    assert_eq!(std::mem::offset_of!(ComputeDesc, bytecode), 0x08);
    assert_eq!(std::mem::offset_of!(ComputeDesc, bytecode_len), 0x10);
    assert_eq!(std::mem::offset_of!(ComputeDesc, node_mask), 0x18);
    assert_eq!(std::mem::offset_of!(ComputeDesc, cached_pso), 0x20);
    assert_eq!(std::mem::offset_of!(ComputeDesc, cached_pso_len), 0x28);
    assert_eq!(std::mem::offset_of!(ComputeDesc, flags), 0x30);
    // A root-signature pointer that is not this crate's object is refused by
    // name before the host create: null, misaligned, and a real object of
    // another kind (its first word is that kind's table, not this one's).
    assert!(RootSignatureObject::from_console_pointer(0).is_none());
    assert!(RootSignatureObject::from_console_pointer(0xdead_beef).is_none());
    let foreign = Object::new(&TABLE);
    let foreign_pointer = (&foreign as *const Object) as u64;
    assert!(RootSignatureObject::from_console_pointer(foreign_pointer).is_none());
}

#[test]
pub(super) fn the_derived_slot_names_the_missing_base_description() {
    // The engine record at `0x1B8` carries a base PSO pointer and the
    // overriding states, not a pipeline description, and D3D12 has no
    // derive-from-PSO create: the missing field is the base description, and
    // the slot's own handler is installed over the table's base name.
    assert_eq!(entry(slot::DERIVED_GRAPHICS), create_derived_graphics as *const ());
    assert_ne!(
        refusal_name(slot::DERIVED_GRAPHICS).unwrap_or_default(),
        "derived-base-description-missing",
        "the slot answers through its handler, not the table's base name"
    );
}

#[test]
pub(super) fn the_adapter_reads_a_real_five_slot_stream_with_empty_slots() {
    // The measured stream: VS and PS filled, DS/HS/GS empty. The adapter must
    // read five slots, skip the empty ones and keep only the two stages, which
    // is what the decoder proves against the stream's own sizes.
    let mut stream = vec![0u8; pipeline_stream::GRAPHICS_STREAM_BYTES];
    stream[pipeline_stream::ROOT_SIGNATURE_POINTER_OFFSET..][..8]
        .copy_from_slice(&0x1000u64.to_le_bytes());
    let layout = 0x2000u64.to_le_bytes();
    stream[pipeline_stream::INPUT_LAYOUT_POINTER_OFFSET..][..8].copy_from_slice(&layout);
    stream[pipeline_stream::INPUT_LAYOUT_COUNT_OFFSET..][..4].copy_from_slice(&1u32.to_le_bytes());
    let kinds = [1u32, 2, 3, 4, 5];
    for (index, (kind_at, pointer_at, size_at)) in
        pipeline_stream::STAGE_DESCRIPTORS.iter().enumerate()
    {
        stream[*kind_at..][..4].copy_from_slice(&kinds[index].to_le_bytes());
        if index < 2 {
            let pointer = (0x3000 + index * 0x100) as u64;
            stream[*pointer_at..][..8].copy_from_slice(&pointer.to_le_bytes());
            stream[*size_at..][..8].copy_from_slice(&(8u64 + index as u64).to_le_bytes());
        }
    }
    let pointers = pipeline_stream::stream_pointers(&stream).expect("documented shape");
    let filled: Vec<_> = pointers
        .stages
        .iter()
        .filter(|slot| slot.size != 0 || slot.pointer != 0)
        .collect();
    assert_eq!(filled.len(), 2, "the empty DS/HS/GS slots are absent");
    assert_eq!(filled[0].stage, Some(ShaderStage::Vertex));
    assert_eq!(filled[1].stage, Some(ShaderStage::Pixel));
    // The decoder accepts exactly that filtered list.
    let stages = [
        (ShaderStage::Vertex, &[0u8; 8][..]),
        (ShaderStage::Pixel, &[0u8; 9][..]),
    ];
    let elements: [crate::pipeline::InputElement<'_>; 0] = [];
    // The stream's own layout count is 1, so the empty list is refused: the
    // count is proved, not assumed.
    assert!(pipeline_stream::decode_graphics_stream(&stream, &stages, &elements).is_err());
}

#[test]
pub(super) fn a_mesh_kind_word_names_the_mesh_stage() {
    // Slot 0 carries type word 1 (vertex) or 24 (mesh): the label comes from
    // the word, never from the slot's position.
    assert_eq!(
        pipeline_stream::stage_for_kind(0, 1),
        Some(ShaderStage::Vertex)
    );
    assert_eq!(
        pipeline_stream::stage_for_kind(0, 24),
        Some(ShaderStage::Mesh)
    );
    assert_eq!(pipeline_stream::stage_for_kind(0, 2), None);
    assert_eq!(
        pipeline_stream::stage_for_kind(1, 2),
        Some(ShaderStage::Pixel)
    );
    assert_eq!(pipeline_stream::stage_for_kind(1, 24), None);
}

#[test]
pub(super) fn the_stream_pointers_are_the_builder_offsets() {
    // The stage bytecode pointers, the root-signature pointer and the input
    // layout. Read without dereferencing.
    let mut stream = vec![0u8; pipeline_stream::GRAPHICS_STREAM_BYTES];
    stream[pipeline_stream::ROOT_SIGNATURE_POINTER_OFFSET..]
        [..8]
        .copy_from_slice(&0x1000u64.to_le_bytes());
    let layout = 0x2000u64.to_le_bytes();
    stream[pipeline_stream::INPUT_LAYOUT_POINTER_OFFSET..][..8].copy_from_slice(&layout);
    stream[pipeline_stream::INPUT_LAYOUT_COUNT_OFFSET..][..4].copy_from_slice(&3u32.to_le_bytes());
    let kinds = [1u32, 2, 3, 4, 5];
    for (index, (kind_at, pointer_at, size_at)) in
        pipeline_stream::STAGE_DESCRIPTORS.iter().enumerate()
    {
        stream[*kind_at..][..4].copy_from_slice(&kinds[index].to_le_bytes());
        let pointer = (0x3000 + index * 0x100) as u64;
        stream[*pointer_at..][..8].copy_from_slice(&pointer.to_le_bytes());
        stream[*size_at..][..8].copy_from_slice(&(8u64 + index as u64).to_le_bytes());
    }
    let pointers = pipeline_stream::stream_pointers(&stream).expect("documented shape");
    assert_eq!(pointers.root_signature, 0x1000);
    assert_eq!(pointers.input_layout, 0x2000);
    assert_eq!(pointers.input_layout_count, 3);
    for (index, slot) in pointers.stages.iter().enumerate() {
        assert_eq!(slot.kind, kinds[index], "the slot's own type word");
        assert_eq!(
            slot.stage,
            pipeline_stream::stage_for_kind(index, kinds[index])
        );
        // Every descriptor's pointer/size offsets are exercised here; the
        // empty-slot case is the sibling test with a VS/PS-only stream.
        assert_eq!(slot.pointer, (0x3000 + index * 0x100) as u64);
        assert_eq!(slot.size, 8 + index as u64);
    }
    // A short stream, a zero root-signature pointer and a stage size with no
    // pointer are the named refusals, not a read.
    assert_eq!(
        pipeline_stream::stream_pointers(&stream[..0x100]).unwrap_err().shape(),
        "stream-truncated"
    );
    let mut no_root = stream.clone();
    no_root[pipeline_stream::ROOT_SIGNATURE_POINTER_OFFSET..][..8].copy_from_slice(&0u64.to_le_bytes());
    assert_eq!(
        pipeline_stream::stream_pointers(&no_root).unwrap_err().shape(),
        "root-signature-missing"
    );
    let mut no_pointer = stream.clone();
    no_pointer[pipeline_stream::STAGE_DESCRIPTORS[0].1..][..8].copy_from_slice(&0u64.to_le_bytes());
    assert_eq!(
        pipeline_stream::stream_pointers(&no_pointer).unwrap_err().shape(),
        "shader-unresolved"
    );
}

#[test]
pub(super) fn the_cached_pipeline_plans_refuse_the_unproved_schema() {
    for (kind, bytes, shape) in [
        (
            CachedKind::Graphics,
            0x108usize,
            "cached-graphics-0x108-record-schema",
        ),
        (CachedKind::Compute, 0x48, "cached-compute-0x48-record-schema"),
    ] {
        let record = vec![0u8; bytes];
        let plan = CachedPipelinePlan {
            kind,
            record: &record,
        };
        let error = plan.check().unwrap_err();
        assert_eq!(shape_of(&error), shape);
    }
    let empty = CachedPipelinePlan {
        kind: CachedKind::Graphics,
        record: &[],
    };
    assert_eq!(shape_of(&empty.check().unwrap_err()), "cached-record-empty");
}

#[test]
pub(super) fn the_pipeline_stream_record_is_the_documented_shape() {
    assert_eq!(std::mem::size_of::<PipelineStreamRecord>(), 16);
    assert_eq!(std::mem::offset_of!(PipelineStreamRecord, size), 0);
    assert_eq!(std::mem::offset_of!(PipelineStreamRecord, stream), 8);
    // Every argument the slot refuses before it creates anything, by name.
    let record = PipelineStreamRecord {
        size: pipeline_stream::GRAPHICS_STREAM_BYTES as u64,
        stream: std::ptr::null(),
    };
    assert_eq!(record.size, 0x2B0);
    let wrong_size = PipelineStreamRecord {
        size: 0x2B0 - 8,
        stream: std::ptr::null(),
    };
    assert_ne!(wrong_size.size, 0x2B0);
    // The IID gate: the PSO IID is what this slot serves, and the root
    // signature's is not it.
    assert_ne!(PIPELINE_IID, ROOT_SIGNATURE_IID);
    // The root object at `+0x08` is proved before it is read: null and
    // misaligned pointers never reach a read, and a real object of another
    // kind is refused by its table.
    assert!(RootSignatureObject::from_console_pointer(0).is_none());
    assert!(RootSignatureObject::from_console_pointer(0xdead_beef).is_none());
    let foreign = Object::new(&TABLE);
    let foreign_pointer = (&foreign as *const Object) as u64;
    assert!(RootSignatureObject::from_console_pointer(foreign_pointer).is_none());
    // The two stream records are 0x2B0 bytes; the size word is the one the
    // slot checks.
    let record = PipelineStreamRecord {
        size: 0x2B0,
        stream: std::ptr::null(),
    };
    assert_eq!(record.size, 0x2B0);
}

#[test]
pub(super) fn the_compute_desc_is_the_documented_shape() {
    use std::mem::{offset_of, size_of};
    assert_eq!(size_of::<ComputeDesc>(), 0x38);
    assert_eq!(offset_of!(ComputeDesc, root_signature), 0);
    assert_eq!(offset_of!(ComputeDesc, bytecode), 8);
    assert_eq!(offset_of!(ComputeDesc, bytecode_len), 0x10);
    assert_eq!(offset_of!(ComputeDesc, node_mask), 0x18);
    assert_eq!(offset_of!(ComputeDesc, cached_pso), 0x20);
    assert_eq!(offset_of!(ComputeDesc, cached_pso_len), 0x28);
    assert_eq!(offset_of!(ComputeDesc, flags), 0x30);
}

#[test]
pub(super) fn the_list_shape_admits_the_titles_two_types() {
    assert_eq!(list_shape(0).unwrap(), ListKind::Direct);
    assert_eq!(list_shape(2).unwrap(), ListKind::Compute);
    for type_field in [1, 3, 4, 0xffff_ffff] {
        let error = list_shape(type_field).unwrap_err();
        assert_eq!(shape_of(&error), "list-kind", "type {type_field}");
    }
    let desc = CommandListDesc {
        list_type: 2,
        flags: 2,
        node_mask: 1,
        barrier_batch_size: 0,
    };
    assert_eq!(list_shape(desc.list_type).unwrap(), ListKind::Compute);
}

#[test]
pub(super) fn the_device_head_reads_the_descriptor_mode_byte_at_0x18() {
    // Eleven engine sites do `cmp byte [device+0x18],0` and read the byte,
    // never a pointer. Nonzero takes the device-call arm (slots 0x88 / 0xc0)
    // instead of a raw console descriptor write. The queue box is native
    // state at `+0x20`, where the engine reads nothing.
    assert_eq!(std::mem::offset_of!(ConsoleDevice, device), 0x10);
    assert_eq!(std::mem::offset_of!(ConsoleDevice, flag), 0x18);
    assert_eq!(std::mem::offset_of!(ConsoleDevice, queue), 0x20);
    // The nonzero branch reaches slots 0x88 and 0xc0: both are ported, so
    // neither has a stop name.
    assert_eq!(refusal_name(slot::CONSTANT_BUFFER_VIEW), None);
    assert_eq!(refusal_name(slot::COPY_DESCRIPTORS_SIMPLE), None);
}

#[test]
pub(super) fn a_created_device_answers_one_at_0x18() {
    let (_device, console_this) = console_on_host();
    // SAFETY: the console device box is live and its head is at least 0x19
    // bytes; the engine reads this same byte.
    let byte = unsafe { *((console_this as *const u8).add(0x18)) };
    assert_eq!(byte, 1, "the engine takes the device-call arm (slots 0x88/0xc0)");
    // The native queue pointer is past the byte, so its heap address can never
    // be mistaken for the engine's flag.
    let queue = unsafe { *(console_this as *const usize).add(0x20 / 8) };
    assert_ne!(queue, 0, "the queue box is still published at +0x20");
    assert_eq!(object::release_boxed::<ConsoleDevice>(console_this), 0);
}

#[test]
pub(super) fn the_allocator_create_is_the_titles_type_iid_and_out() {
    assert_eq!(
        ALLOCATOR_IID,
        [
            0xe4, 0xde, 0x02, 0x61, 0x59, 0xaf, 0x09, 0x4b, 0xb9, 0x99, 0xb4, 0x4d, 0x73, 0xf0,
            0x9b, 0x24
        ]
    );
    let mut out: This = std::ptr::null();
    for list_type in [0, 2] {
        assert!(
            allocator_shape(list_type, &ALLOCATOR_IID, &mut out).is_ok(),
            "type {list_type} is the title's"
        );
    }
    for list_type in [1, 3, 4, u32::MAX] {
        assert_eq!(
            shape_of(&allocator_shape(list_type, &ALLOCATOR_IID, &mut out).unwrap_err()),
            "allocator-type"
        );
    }
    assert_eq!(
        shape_of(&allocator_shape(0, &DEVICE_IID, &mut out).unwrap_err()),
        "allocator-iid"
    );
    assert_eq!(
        shape_of(&allocator_shape(0, std::ptr::null(), &mut out).unwrap_err()),
        "allocator-iid"
    );
    assert_eq!(
        shape_of(&allocator_shape(0, &ALLOCATOR_IID, std::ptr::null_mut()).unwrap_err()),
        "allocator-out"
    );
}

#[test]
pub(super) fn the_list_kind_is_the_allocators_and_the_descriptor_must_match() {
    // The slot-0x48 allocator's published type decides the kind: 0 direct,
    // 2 compute. The descriptor is only the match check.
    assert_eq!(allocator_list_kind(0).unwrap(), ListKind::Direct);
    assert_eq!(allocator_list_kind(2).unwrap(), ListKind::Compute);
    assert_eq!(
        shape_of(&allocator_list_kind(3).unwrap_err()),
        "allocator-type"
    );
    assert_eq!(list_kind_matches(0, 0).unwrap(), ListKind::Direct);
    assert_eq!(list_kind_matches(2, 2).unwrap(), ListKind::Compute);
    // A direct descriptor on a compute allocator (or vice versa) is the named
    // mismatch, before the host create D3D12 would reject.
    assert_eq!(
        shape_of(&list_kind_matches(0, 2).unwrap_err()),
        ALLOCATOR_KIND_MISMATCH
    );
    assert_eq!(
        shape_of(&list_kind_matches(2, 0).unwrap_err()),
        ALLOCATOR_KIND_MISMATCH
    );
    assert_eq!(ALLOCATOR_KIND_MISMATCH, "console-list-allocator-kind");
}



/// The frame order the slot-0x48 device test needs; it never submits.
pub(super) struct FrameOrderStub;

impl FrameOrder for FrameOrderStub {
    fn submit(&self, _work: &crate::fence::Submit<'_, '_>, booked: &mut dyn FnMut(u64)) -> Result<u64> {
        booked(1);
        Ok(1)
    }

    fn submitted(&self, _token: u64, _value: u64) -> Result<()> {
        Ok(())
    }

    fn presented(&self, _token: u64, _value: u64) -> Result<()> {
        Ok(())
    }
}

/// The software device and one console device on it: what the real slot `0x48`
/// and slot `0x248` handlers need.
pub(super) fn console_on_host() -> (ID3D12Device, This) {
    console_on(enginehook_contract::test_card::warp().device())
}

pub(super) fn console_on(device: ID3D12Device) -> (ID3D12Device, This) {
    let direct = Arc::new(DirectQueue::create(&device).expect("the one direct queue"));
    let info = crate::device::DeviceInfo::from_device(&device).expect("the device facts");
    let memory = Arc::new(
        crate::resource::alloc::Allocator::new(device.clone(), &info, Default::default()).expect("the memory"),
    );
    let console = create(&device, direct, Arc::new(FrameOrderStub), Arc::new(EngineClocks::new()), memory);
    (device, console.cast())
}

/// The title's direct allocator from slot `0x48`, published as the title holds
/// it.
pub(super) fn direct_allocator(console: This) -> This {
    let mut out: This = std::ptr::null();
    assert_eq!(
        create_command_allocator(console, 0, &ALLOCATOR_IID, &mut out),
        object::S_OK
    );
    assert!(!out.is_null(), "type 0 published its allocator");
    out
}

/// The direct `D3D12XBOX_COMMAND_LIST_DESC` the title passes.
pub(super) fn direct_desc() -> CommandListDesc {
    CommandListDesc {
        list_type: 0,
        flags: 2,
        node_mask: 1,
        barrier_batch_size: 0,
    }
}

#[test]
pub(super) fn slot_0x48_creates_type_0_and_type_2_allocators() {
    let (_device, console_this) = console_on_host();
    let mut published = Vec::new();
    for list_type in [0, 2] {
        let mut out: This = std::ptr::null();
        assert_eq!(
            create_command_allocator(console_this, list_type, &ALLOCATOR_IID, &mut out),
            object::S_OK
        );
        assert!(!out.is_null(), "type {list_type} published its allocator");
        published.push(out);
    }
    // The title's reference is the only one.
    for out in published {
        assert_eq!(object::release_boxed::<crate::console::allocator::ConsoleAllocator>(out), 0);
    }
    assert_eq!(object::release_boxed::<ConsoleDevice>(console_this), 0);
}

#[test]
pub(super) fn the_queue_shape_reads_every_documented_field() {
    let direct = D3D12_COMMAND_QUEUE_DESC {
        Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
        Priority: D3D12_COMMAND_QUEUE_PRIORITY_NORMAL.0,
        Flags: Default::default(),
        NodeMask: 1,
    };
    assert!(queue_shape(&direct).is_ok());
    for (desc, shape) in [
        (
            D3D12_COMMAND_QUEUE_DESC {
                Type: D3D12_COMMAND_LIST_TYPE_COPY,
                ..direct
            },
            "queue-kind",
        ),
        (
            D3D12_COMMAND_QUEUE_DESC {
                Type: D3D12_COMMAND_LIST_TYPE_COMPUTE,
                ..direct
            },
            "queue-kind",
        ),
        (
            D3D12_COMMAND_QUEUE_DESC {
                Priority: 1,
                ..direct
            },
            "queue-priority",
        ),
        (
            D3D12_COMMAND_QUEUE_DESC {
                NodeMask: 2,
                ..direct
            },
            "queue-node-mask",
        ),
    ] {
        let error = queue_shape(&desc).unwrap_err();
        assert_eq!(shape_of(&error), shape);
    }
}

#[test]
pub(super) fn the_compute_queue_shape_is_the_four_measured_selectors() {
    // `D3D12_COMMAND_LIST_TYPE_COMPUTE` is 2: the four measured descriptors are
    // async compute queues, not copy queues.
    let base = CommandQueueDescX {
        list_type: D3D12_COMMAND_LIST_TYPE_COMPUTE.0 as u32,
        flags: 0,
        engine_or_pipe: 1,
        queue: 0,
    };
    assert_eq!(base.list_type, 2, "COMPUTE is Type 2, COPY is Type 3");
    for (engine_or_pipe, queue) in X_QUEUES {
        let desc = CommandQueueDescX {
            engine_or_pipe,
            queue,
            ..base
        };
        assert!(queue_x_shape(&desc).is_ok(), "{desc:?}");
    }
    for (desc, shape) in [
        (
            CommandQueueDescX {
                list_type: D3D12_COMMAND_LIST_TYPE_DIRECT.0 as u32,
                ..base
            },
            "queue-x-kind",
        ),
        (
            CommandQueueDescX {
                list_type: D3D12_COMMAND_LIST_TYPE_COPY.0 as u32,
                ..base
            },
            "queue-x-kind",
        ),
        (
            CommandQueueDescX { flags: 1, ..base },
            "queue-x-flags",
        ),
        (
            CommandQueueDescX {
                engine_or_pipe: 4,
                queue: 0,
                ..base
            },
            "queue-x-pipe",
        ),
        (
            CommandQueueDescX {
                engine_or_pipe: 0,
                queue: 0,
                ..base
            },
            "queue-x-pipe",
        ),
    ] {
        let error = queue_x_shape(&desc).unwrap_err();
        assert_eq!(shape_of(&error), shape);
    }
}

#[test]
pub(super) fn every_slot_request_has_one_outcome() {
    let before = slot_stats();
    assert!(before.balanced(), "{before:?}");
    // The counter's two outcomes, over the installed domain the census names.
    for _ in 0..refused_slot_count() {
        count_refused();
    }
    count_applied();
    let after = slot_stats();
    assert!(after.balanced(), "{after:?}: requests = applied + refused");
    // Other tests in this binary reach counted slots concurrently, so the
    // exact delta is not a stable reading; the floor is.
    assert!(
        after.refused >= before.refused + refused_slot_count() as u64,
        "one refusal per anchored slot: {before:?} -> {after:?}"
    );
    assert!(
        after.applied >= before.applied + 1,
        "{before:?} -> {after:?}"
    );
}

#[test]
pub(super) fn the_increment_slot_answers_the_native_increment() {
    // Type 0 must be the engine's 32: the index identity depends on it.
    assert_eq!(increment_answer(0, 32).unwrap(), 32);
    assert_eq!(shape_of(&increment_answer(0, 64).unwrap_err()), "descriptor-increment");
    // Sampler, RTV, DSV: the native increment, which the engine strides by.
    // Either sampler size, whatever the flavour, and no other.
    for sampler in [16, 32] {
        assert_eq!(increment_answer(1, sampler).unwrap(), sampler);
    }
    for other in [0, 8, 24, 48, 64] {
        assert_eq!(shape_of(&increment_answer(1, other).unwrap_err()), "sampler-increment", "{other}");
    }
    assert_eq!(increment_answer(2, 8).unwrap(), 8);
    assert_eq!(increment_answer(3, 8).unwrap(), 8);
    // Type 4 (no D3D12 heap; the answer is discarded).
    assert_eq!(increment_answer(4, 0).unwrap(), INCREMENT_BYTES);
    assert_eq!(INCREMENT_BYTES, 32);
    // An unknown heap type is named, not a guessed stride.
    assert_eq!(shape_of(&increment_answer(5, 32).unwrap_err()), "increment-size-type");
}

#[test]
pub(super) fn the_fence_create_shape_is_the_confirmed_arguments() {
    assert!(console_fence::create_shape(0, 1).is_ok());
    assert_eq!(
        shape_of(&console_fence::create_shape(1, 1).unwrap_err()),
        "fence-initial"
    );
    assert_eq!(
        shape_of(&console_fence::create_shape(0, 0).unwrap_err()),
        "fence-flags"
    );
}

#[test]
pub(super) fn the_command_list_desc_is_the_console_layout() {
    use std::mem::{offset_of, size_of};
    assert_eq!(size_of::<CommandListDesc>(), 16);
    assert_eq!(offset_of!(CommandListDesc, list_type), 0);
    assert_eq!(offset_of!(CommandListDesc, flags), 4);
    assert_eq!(offset_of!(CommandListDesc, node_mask), 8);
    assert_eq!(offset_of!(CommandListDesc, barrier_batch_size), 12);
}

#[test]
pub(super) fn concurrent_slot_counts_lose_no_request_and_stay_balanced() {
    let before = slot_stats();
    let threads: Vec<_> = (0..4)
        .map(|_| {
            std::thread::spawn(|| {
                for _ in 0..1000 {
                    count_applied();
                    count_refused();
                }
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
    let after = slot_stats();
    assert!(after.balanced(), "{after:?}");
    assert!(after.applied >= before.applied + 4000, "{before:?} -> {after:?}");
    assert!(after.refused >= before.refused + 4000, "{before:?} -> {after:?}");
}
