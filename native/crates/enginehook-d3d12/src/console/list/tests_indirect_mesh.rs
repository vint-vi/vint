//! The one-dimensional mesh record: the signature decision, the execute plan
//! and their named refusals.

use super::*;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_INDIRECT_ARGUMENT_TYPE, D3D12_INDIRECT_ARGUMENT_TYPE_CONSTANT, D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH,
};

fn arg(kind: D3D12_INDIRECT_ARGUMENT_TYPE) -> D3D12_INDIRECT_ARGUMENT_DESC {
    D3D12_INDIRECT_ARGUMENT_DESC { Type: kind, ..Default::default() }
}

#[test]
fn the_title_mesh_signature_is_a_mesh_record() {
    // The fifth create-device signature: `{Type = 10}`, stride 12.
    assert_eq!(mesh_signature(&[arg(D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH_MESH)], 12), Ok(true));
    assert_eq!(mesh_signature(&[arg(D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH)], 12), Ok(false));
}

#[test]
fn a_mesh_argument_beside_others_or_short_stops_by_name() {
    let mixed = [arg(D3D12_INDIRECT_ARGUMENT_TYPE_CONSTANT), arg(D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH_MESH)];
    assert_eq!(mesh_signature(&mixed, 16), Err("command-signature-mesh-shape"));
    assert_eq!(
        mesh_signature(&[arg(D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH_MESH)], 8),
        Err("command-signature-mesh-stride")
    );
}

#[test]
fn the_title_execute_shape_plans_the_first_count() {
    // Both sites: `(signature, 1, args, offset, NULL, 0)`.
    assert_eq!(mesh_plan(1, false, 0x40, Records::Console), Ok(MeshPlan { x_offset: 0x40, records: Records::Console }));
    assert_eq!(mesh_plan(1, false, 0, Records::Console), Ok(MeshPlan { x_offset: 0, records: Records::Console }));
}

#[test]
fn other_execute_shapes_stop_by_name() {
    assert_eq!(mesh_plan(2, false, 0, Records::Console), Err("indirect-mesh-max"));
    assert_eq!(mesh_plan(0, false, 0, Records::Console), Err("indirect-mesh-max"));
    assert_eq!(mesh_plan(1, true, 0, Records::Console), Err("indirect-mesh-count"));
    assert_eq!(mesh_plan(1, false, 6, Records::Console), Err("indirect-mesh-offset"));
}

#[test]
fn a_proven_call_site_plans_the_title_buffer_and_keeps_the_shape_refusals() {
    // The engine's execute: record `i` at `32 * i` of the tessellation record
    // buffer, stored `(x, 1, 1, 0)` by its producer.
    assert_eq!(mesh_plan(1, false, 32 * 7, Records::Host), Ok(MeshPlan { x_offset: 224, records: Records::Host }));
    assert_eq!(mesh_plan(2, false, 0, Records::Host), Err("indirect-mesh-max"));
    assert_eq!(mesh_plan(1, true, 0, Records::Host), Err("indirect-mesh-count"));
    assert_eq!(mesh_plan(1, false, 2, Records::Host), Err("indirect-mesh-offset"));
}

#[test]
fn a_host_record_outside_the_title_buffer_stops_by_name() {
    // The record buffer: 0x8000 elements of 4 bytes, 4096 records of 32.
    let width = 0x8000 * 4;
    assert_eq!(host_record_range(0, width), Ok(()));
    assert_eq!(host_record_range(32 * 4095, width), Ok(()));
    assert_eq!(host_record_range(width - RECORD_BYTES, width), Ok(()));
    assert_eq!(host_record_range(width - 8, width), Err("indirect-mesh-host-range"));
    assert_eq!(host_record_range(32 * 4096, width), Err("indirect-mesh-host-range"));
    assert_eq!(host_record_range(u64::MAX - 4, width), Err("indirect-mesh-host-range"));
}

#[test]
fn the_call_site_decision_holds_only_inside_its_execute() {
    use Records::{Console, Counted, Host};
    assert_eq!(site_records(), Console);
    let inside = with_host_records(|| (site_records(), with_counted_records(site_records), site_records()));
    assert_eq!(inside, (Host, Counted, Host));
    assert_eq!(site_records(), Console);
    // Cleared even when the execute unwinds.
    let unwound = std::panic::catch_unwind(|| with_counted_records(|| panic!("execute")));
    assert!(unwound.is_err());
    assert_eq!(site_records(), Console);
    // Another thread never sees it.
    with_host_records(|| assert_eq!(std::thread::spawn(site_records).join().unwrap(), Console));
}

#[test]
fn the_record_tail_is_one_group_each() {
    assert_eq!(TAIL, [1, 1]);
    assert_eq!(RECORD_BYTES, 4 + 4 * TAIL.len() as u64);
    assert_eq!(RECORD_ALIGN % 4, 0);
}

#[test]
fn a_signature_address_answers_its_latest_kind_and_the_table_is_bounded() {
    // Addresses no other test uses (the table is process-wide).
    let first = 0x7e57_0010;
    assert!(!is_mesh_signature(first));
    assert_eq!(note_signature(first, true), Ok(()));
    assert!(is_mesh_signature(first));
    assert_eq!(note_signature(first, true), Ok(()));
    // Released, and the address reused by a draw signature.
    assert_eq!(note_signature(first, false), Ok(()));
    assert!(!is_mesh_signature(first));
    assert!(!is_mesh_signature(0));

    // More live mesh signatures than the table holds stop by name (one test:
    // the table is process-wide).
    let base = 0x7e57_1000;
    let mut noted = Vec::new();
    let mut full = None;
    for i in 0..=SIGNATURES {
        let raw = base + i * 0x10;
        match note_signature(raw, true) {
            Ok(()) => noted.push(raw),
            Err(shape) => {
                full = Some(shape);
                break;
            }
        }
    }
    assert_eq!(full, Some("indirect-mesh-signatures-full"));
    for raw in noted {
        assert_eq!(note_signature(raw, false), Ok(()));
    }
}
