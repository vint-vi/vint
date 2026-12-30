//! The slot readback rows of the engine's read objects: decode, facts, the
//! state-store stub and the gate's pure decisions.

use enginehook_seam::sitetable::SiteTable;

use super::install::{Form, SLOT_CREATE_SITES, SLOT_WRITE_END_SITES, decode, shape_ok, slot_facts};
use super::slot_readback::{
    CONTEXT_KIND, NOT_ASKED, NO_LIST, SLOT, STORE_SHAPE, current_list, entry_objects, list_offset, not_recorded_ok, read_slot,
    write_end_stub,
};

const ROWS: &str = include_str!("../../sites/texture.toml");

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

#[test]
fn both_objects_of_every_entry_take_the_slot_create() {
    let table = table();
    let forms: Vec<(String, Form)> = table.sites.iter().map(|r| (r.name.clone(), decode(r).unwrap().form)).collect();
    let slot: Vec<&String> =
        forms.iter().filter(|(_, f)| *f == Form::SlotReadbackCreate { callee_rva: 0x2913410 }).map(|(n, _)| n).collect();
    assert_eq!(slot.len(), SLOT_CREATE_SITES);
    let expected: Vec<String> = (0..24).map(|i| format!("gpu_slot_read_create_{i:02}")).collect();
    assert_eq!(slot.iter().map(|n| n.as_str()).collect::<Vec<_>>(), expected);
    assert!(!table.sites.iter().any(|r| r.fields.get("form").and_then(|f| f.as_str()) == Some("create-without-cpu-address")));
    let ends = forms.iter().filter(|(_, f)| matches!(f, Form::SlotWriteEnd { .. })).count();
    assert_eq!(ends, SLOT_WRITE_END_SITES);
}

#[test]
fn the_slot_facts_come_from_the_rows() {
    let table = table();
    let rows: Vec<_> = table.sites.iter().map(|r| decode(r).unwrap()).collect();
    shape_ok(&rows).expect("shape");
    let facts = slot_facts(&rows).expect("facts");
    assert_eq!((facts.create, facts.advance, facts.index), (0x2913410, 0x1fb4f70, 0x7b99a38));
    assert_eq!((facts.slots, facts.read_ahead, facts.state, facts.groups), (3, 1, 0x30, 4));
    assert_eq!(facts.detail, 0x18);
    // Group 0's slot 1 entry: the reader's lea base + 0x238 + 0x40, its detail
    // object the one it reads through entry +0x28.
    assert_eq!(entry_objects(facts.objects[0] + facts.strides[0], facts.detail), [0x7b996f0, 0x7b99708]);
    assert_eq!(facts.objects, [0x7b996b0, 0x7b99770, 0x7b997a8, 0x7b998d8]);
    assert_eq!(facts.strides, [0x40, 0x78, 0x78, 0x40]);
    assert_eq!((facts.context_device, facts.context_list), (0x8, 0x127c8));
    assert_eq!((facts.context_kind, facts.context_list_kind0), (0x12295, 0x12348));
    let gate = rows.iter().find(|r| matches!(r.form, Form::SlotGate { .. })).unwrap();
    assert_eq!(gate.rva, 0x8de463);
}

#[test]
fn a_write_end_whose_state_differs_from_the_gate_refuses_the_table() {
    let mut table = table();
    let row = table.sites.iter_mut().find(|r| r.name == "slot_write_end_140ba1240").unwrap();
    row.fields.insert("state".into(), enginehook_seam::sitetable::Field::Int(0x34));
    let rows: Vec<_> = table.sites.iter().map(|r| decode(r).unwrap()).collect();
    assert!(slot_facts(&rows).is_none());
    assert!(shape_ok(&rows).is_err());
}

#[test]
fn a_write_end_with_no_detail_is_refused() {
    let mut table = table();
    let row = table.sites.iter_mut().find(|r| r.name == "slot_write_end_140ba1240").unwrap();
    row.fields.remove("detail");
    assert!(decode(row).is_err());
}

#[test]
fn a_write_end_whose_detail_differs_from_the_others_refuses_the_table() {
    let mut table = table();
    let row = table.sites.iter_mut().find(|r| r.name == "slot_write_end_140ba1240").unwrap();
    row.fields.insert("detail".into(), enginehook_seam::sitetable::Field::Int(0x20));
    let rows: Vec<_> = table.sites.iter().map(|r| decode(r).unwrap()).collect();
    assert!(slot_facts(&rows).is_none());
    assert!(shape_ok(&rows).is_err());
}

#[test]
fn a_gate_row_with_a_zero_stride_is_refused() {
    let mut table = table();
    let row = table.sites.iter_mut().find(|r| r.name == "slot_readback_gate_call").unwrap();
    row.fields.insert("slot_stride_2".into(), enginehook_seam::sitetable::Field::Int(0));
    assert!(decode(row).is_err());
}

#[test]
fn the_store_stubs_pass_address_value_and_context() {
    let hook = 0x1122_3344_5566_7788usize;
    let jump = |stub: &[u8]| {
        let mut tail = vec![0xFF, 0x25, 0, 0, 0, 0];
        tail.extend_from_slice(&(hook as u64).to_le_bytes());
        assert_eq!(&stub[stub.len() - 14..], &tail[..]);
    };
    // mov [r13+rbx+0x268], r15d; context rsi.
    let x = write_end_stub(&[0x45, 0x89, 0xbc, 0x1d, 0x68, 0x02, 0, 0], 6, hook).unwrap();
    assert_eq!(&x[..14], &[0x49, 0x8d, 0x8c, 0x1d, 0x68, 0x02, 0, 0, 0x44, 0x89, 0xfa, 0x49, 0x89, 0xf0]);
    jump(&x);
    // mov [r13+rbx+0x490], r12d.
    let z = write_end_stub(&[0x45, 0x89, 0xa4, 0x1d, 0x90, 0x04, 0, 0], 6, hook).unwrap();
    assert_eq!(&z[..11], &[0x49, 0x8d, 0x8c, 0x1d, 0x90, 0x04, 0, 0, 0x44, 0x89, 0xe2]);
    // mov dword [rsi+0x30], 1; context rdi.
    let y = write_end_stub(&[0xc7, 0x46, 0x30, 1, 0, 0, 0], 7, hook).unwrap();
    assert_eq!(&y[..12], &[0x48, 0x8d, 0x4e, 0x30, 0xba, 1, 0, 0, 0, 0x49, 0x89, 0xf8]);
    jump(&y);
    assert!(y.len() <= 48 && x.len() <= 48);
}

#[test]
fn unported_store_shapes_are_named() {
    // 64-bit store, rip-relative operand, register destination, trailing bytes.
    for bad in [
        &[0x49, 0x89, 0xbc, 0x1d, 0x68, 0x02, 0, 0][..],
        &[0x89, 0x05, 0, 0, 0, 0],
        &[0x89, 0xc8, 0x90, 0x90, 0x90],
        &[0x45, 0x89, 0xbc, 0x1d, 0x68, 0x02, 0, 0, 0x90],
        &[0xc7, 0x46, 0x30, 1, 0, 0],
    ] {
        assert_eq!(write_end_stub(bad, 6, 0), Err(STORE_SHAPE), "{bad:02x?}");
    }
    assert_eq!(STORE_SHAPE.name(), "texture-slot-readback-store-shape");
    assert_eq!(NOT_ASKED.name(), "texture-slot-readback-not-asked");
    assert_eq!(NO_LIST.name(), "texture-slot-readback-list");
    assert_eq!(SLOT.name(), "texture-slot-readback-slot");
}

/// The stub loads `rcx` then `edx` then reads the context register: a store
/// of `ecx`, or a context in `rcx` / `rdx`, would hand the hook the address
/// or the value in its place, so the row is refused; `r9d` (REX.R, same low
/// bits as `ecx`) and a context in `r9` / `r10` are whole.
#[test]
fn a_store_or_context_the_stub_would_overwrite_is_refused() {
    // mov [rsi+0x30], ecx
    assert_eq!(write_end_stub(&[0x89, 0x4e, 0x30], 7, 0), Err(STORE_SHAPE));
    // mov [rsi+0x30], r9d
    let r9 = write_end_stub(&[0x44, 0x89, 0x4e, 0x30], 7, 0).unwrap();
    assert_eq!(&r9[..10], &[0x48, 0x8d, 0x4e, 0x30, 0x44, 0x89, 0xca, 0x49, 0x89, 0xf8]);
    // mov [rsi+0x30], edx keeps its value: `mov edx, edx`.
    assert!(write_end_stub(&[0x89, 0x56, 0x30], 7, 0).is_ok());
    let store = [0xc7, 0x46, 0x30, 1, 0, 0, 0];
    for context in [1, 2] {
        assert_eq!(write_end_stub(&store, context, 0), Err(STORE_SHAPE), "context {context}");
    }
    for context in [9, 10] {
        assert!(write_end_stub(&store, context, 0).is_ok(), "context {context}");
    }
}

#[test]
fn the_read_slot_follows_the_frame_index() {
    assert_eq!(read_slot(0, 1, 3), Some(1));
    assert_eq!(read_slot(2, 1, 3), Some(0));
    assert_eq!(read_slot(3, 1, 3), None);
    assert_eq!(read_slot(0, 1, 0), None);
}

#[test]
fn no_new_copy_is_accepted_only_for_an_unread_or_completed_slot() {
    assert!(not_recorded_ok(0, false), "state 0: the reader does not read it");
    assert!(not_recorded_ok(1, true), "a copy was taken and waited before, on either queue");
    assert!(!not_recorded_ok(1, false), "state 1 with no copy ever taken");
}

/// The context's current list is where its kind's own Dispatch reads it:
/// kinds 1 and 2 at one offset, kind 0 (the context the live stop
/// `texture-slot-readback-list` came from, read at the other kinds' offset)
/// at another; any other kind is refused by name, a null context or device
/// context answers no list.
#[test]
fn the_current_list_is_read_where_the_context_kind_holds_it() {
    let table = table();
    let rows: Vec<_> = table.sites.iter().map(|r| decode(r).unwrap()).collect();
    let facts = slot_facts(&rows).expect("facts");
    assert_eq!(list_offset(&facts, 0), Some(0x12348));
    assert_eq!((list_offset(&facts, 1), list_offset(&facts, 2)), (Some(0x127c8), Some(0x127c8)));
    assert_eq!((list_offset(&facts, 3), list_offset(&facts, 0xff)), (None, None));
    // A device context (8-aligned) with a different list at each offset.
    let mut device = vec![0usize; 0x127d0 / 8];
    device[0x127c8 / 8] = 0xAAAA_0000;
    device[0x12348 / 8] = 0xBBBB_0000;
    let base = device.as_mut_ptr();
    // SAFETY: inside the vector.
    let kind = |kind: u8| unsafe { base.cast::<u8>().add(0x12295).write(kind) };
    let wrapper = [0usize, base as usize];
    let context = wrapper.as_ptr() as usize;
    // SAFETY: the fixture's wrapper and device context, sized past the offsets.
    unsafe {
        kind(0);
        assert_eq!(current_list(&facts, context), Ok(0xBBBB_0000), "kind 0");
        for k in [1, 2] {
            kind(k);
            assert_eq!(current_list(&facts, context), Ok(0xAAAA_0000), "kind {k}");
        }
        kind(3);
        assert_eq!(current_list(&facts, context), Err(CONTEXT_KIND));
        assert_eq!(current_list(&facts, 0), Ok(0));
        let no_device = [0usize, 0];
        assert_eq!(current_list(&facts, no_device.as_ptr() as usize), Ok(0));
    }
    drop(device);
    assert_eq!(CONTEXT_KIND.name(), "texture-slot-readback-context-kind");
}

/// The readiness gate's answer for a slot texture with no copy since its
/// last take: readable as it is with no write open (the child holds its
/// content), `texture-readback-write-unended` with one open, and no child
/// at all is `texture-readback-unregistered`.
#[test]
fn an_unwritten_slot_is_readable_unless_a_write_is_open() {
    use super::readback::{UNREGISTERED, WRITE_UNENDED, unwritten};
    use enginehook_d3d12::texture::readback as host;
    let parent = 0x6B00_0000usize;
    let child = host::Child {
        buffer: 0x6B10_0000usize as *mut _,
        format: 41,
        width: 256,
        height: 256,
        row_pitch: 1024,
        at_write_end: false,
        slot_stride: 0,
        offset: 0,
        mapped: 0,
    };
    assert_eq!(unwritten(parent), Err(UNREGISTERED));
    host::register_produced(parent as *mut _, child).unwrap();
    let (at, _) = host::produced(parent as *mut _).unwrap();
    assert_eq!(unwritten(parent), Ok(()));
    host::writer_opened(parent as *mut _);
    assert_eq!(unwritten(parent), Err(WRITE_UNENDED));
    assert_eq!(WRITE_UNENDED.name(), "texture-readback-write-unended");
    host::recorded(at, 0xF000, 1);
    assert_eq!(unwritten(parent), Ok(()), "the copy closed the write");
    assert!(host::unregister(parent as *mut _));
}

/// The clear rows (mode 0's two, the group clear arm) decode to one callee and the device context's
/// kind byte and list offsets (the same as the write-end rows'), the rows' bytes are the call at
/// each site, and a graphics context is kind 1 or 2 only.
#[test]
fn the_mode_zero_clear_rows_name_the_bind_and_clear_call() {
    use super::install::{SLOT_CLEAR_SITES, clear_facts};
    use super::slot_clear::{ClearFacts, graphics_kind, tracked};
    let table = table();
    let mut rows: Vec<_> = table.sites.iter().map(|e| decode(e).unwrap()).collect();
    let clears: Vec<_> = rows.iter().filter(|r| matches!(r.form, Form::SlotClearEnd { .. })).collect();
    assert_eq!(clears.len(), SLOT_CLEAR_SITES);
    assert_eq!(clears.iter().map(|r| r.rva).collect::<Vec<_>>(), vec![0x501065, 0x5010f4, 0x2e79ea1]);
    let expected = ClearFacts { callee: 0x4e96470, context_kind: 0x12295, context_list: 0x127c8, context_tracking: 0x1220c };
    assert_eq!(clear_facts(&rows), Some(expected));
    // The clear's RENDER_TARGET is the engine's contract only with its state
    // tracking on (`[ctx + 0x1220C] == 1`).
    assert!(tracked(1) && !tracked(0) && !tracked(2));
    // The producers: the UAV writer's two calls (one callee) and the group
    // Dispatch call, each `call rel32` to its callee.
    let calls = |want: fn(&Form) -> bool| -> Vec<(usize, Vec<u8>)> {
        rows.iter().filter(|r| want(&r.form)).map(|r| (r.rva, r.bytes.to_vec())).collect()
    };
    assert_eq!(
        calls(|f| matches!(f, Form::WriterEnd { .. })),
        vec![(0x5012bc, vec![0xe8, 0x7f, 0x03, 0x00, 0x00]), (0x2e7a2a3, vec![0xe8, 0x98, 0x73, 0x68, 0xfd])]
    );
    assert_eq!(calls(|f| matches!(f, Form::GroupDispatchEnd { .. })), vec![(0x2e79f37, vec![0xe8, 0xc4, 0xc9, 0xfe, 0xff])]);
    assert_eq!(
        super::install::producer_facts(&rows),
        Some(super::producer::ProducerFacts { writer: 0x501640, group_dispatch: 0x2e66900 })
    );
    assert!(
        rows.iter().filter(|r| r.rva == 0x2a4389).all(|r| matches!(r.form, Form::NonWriterScope { .. })),
        "the first-use resolve is only a diagnostics non-writer scope"
    );
    let facts = slot_facts(&rows).unwrap();
    assert_eq!((facts.context_kind, facts.context_list), (0x12295, 0x127c8), "the write-end rows' offsets");
    assert!(shape_ok(&rows).is_ok());
    // One row less: the table is refused.
    let at = rows.iter().position(|r| r.rva == 0x5010f4).unwrap();
    rows.remove(at);
    assert!(shape_ok(&rows).is_err());
    let mut no_group: Vec<_> = table.sites.iter().map(|e| decode(e).unwrap()).collect();
    no_group.retain(|r| !matches!(r.form, Form::GroupDispatchEnd { .. }));
    assert!(shape_ok(&no_group).is_err(), "the group Dispatch row is required");
    assert!(graphics_kind(1) && graphics_kind(2));
    assert!(!graphics_kind(0) && !graphics_kind(3));
}

/// A producer's view names its texture through `[[view + 8] + 0x20]`; a null
/// record or resource is `texture-producer-view`.
#[test]
fn a_producer_view_names_its_resource_or_stops_by_name() {
    use super::producer::{VIEW, view_resource};
    let resource = 0x6C00_0000usize;
    let mut record = [0usize; 5];
    record[4] = resource;
    let view = [0usize, record.as_ptr() as usize];
    // SAFETY: a fixture view and record.
    assert_eq!(unsafe { view_resource(view.as_ptr() as usize) }, Ok(resource));
    let empty = [0usize; 5];
    let view = [0usize, empty.as_ptr() as usize];
    // SAFETY: a local view and record.
    assert_eq!(unsafe { view_resource(view.as_ptr() as usize) }, Err(VIEW));
    let no_record = [0usize; 2];
    // SAFETY: a local view with a null record.
    assert_eq!(unsafe { view_resource(no_record.as_ptr() as usize) }, Err(VIEW));
    assert_eq!(VIEW.name(), "texture-producer-view");
}

/// The two known non-writer rows of the diagnostics cross-check decode to
/// their scope and callee, and each is required once.
#[test]
fn the_non_writer_rows_name_the_resolve_and_the_section_end() {
    use enginehook_d3d12::texture::readback::NonWriter;
    let table = table();
    let rows: Vec<_> = table.sites.iter().map(|e| decode(e).unwrap()).collect();
    let scopes: Vec<_> = rows
        .iter()
        .filter_map(|r| match r.form {
            Form::NonWriterScope { callee_rva, which } => Some((r.rva, callee_rva, which)),
            _ => None,
        })
        .collect();
    assert_eq!(
        scopes,
        vec![(0x2a4389, 0x2474f80, NonWriter::FirstUseResolve), (0x53d5eb3, 0x7d2150, NonWriter::AsyncSectionEnd)]
    );
    let mut fewer: Vec<_> = table.sites.iter().map(|e| decode(e).unwrap()).collect();
    fewer.retain(|r| !matches!(r.form, Form::NonWriterScope { which: NonWriter::AsyncSectionEnd, .. }));
    assert!(shape_ok(&fewer).is_err());
}
