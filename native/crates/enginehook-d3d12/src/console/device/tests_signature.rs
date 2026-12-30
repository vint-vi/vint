//! The console indirect-argument types against the host's: the shared PC
//! types pass field for field, `DISPATCH_L2` without flags is the host
//! dispatch, every other console type stops by name.

use super::*;

fn arg(kind: i32, fields: [u32; 3]) -> ConsoleArgumentDesc {
    ConsoleArgumentDesc { kind, fields }
}

/// The host descriptor's raw 16 bytes as `(type, [union words])`.
fn raw(desc: D3D12_INDIRECT_ARGUMENT_DESC) -> (i32, [u32; 3]) {
    // SAFETY: both records are 16 bytes, `i32` then three `u32`s.
    let back = unsafe { std::mem::transmute::<D3D12_INDIRECT_ARGUMENT_DESC, ConsoleArgumentDesc>(desc) };
    (back.kind, back.fields)
}

#[test]
fn the_shared_types_pass_with_their_fields() {
    for kind in (0..=LAST_SHARED_TYPE).filter(|kind| !carries_gpu_address(*kind)) {
        let fields = [3, 7, 2];
        let host = native_argument(&arg(kind, fields)).expect("a PC type");
        assert_eq!(host.Type.0, kind);
        assert_eq!(raw(host), (kind, fields));
    }
}

/// Records of these types hold a GPU address the title writes into the
/// argument buffer: nothing in the port translates it.
#[test]
fn argument_types_that_hold_a_gpu_address_stop_by_name() {
    for kind in [4, 5, 7, 8, 9] {
        assert_eq!(
            native_argument(&arg(kind, [1, 0, 4])).err(),
            Some("command-signature-arg-gpu-address"),
            "type {kind}"
        );
    }
    for kind in [0, 1, 2, 3, 6, 10] {
        assert!(!carries_gpu_address(kind), "type {kind}");
    }
}

#[test]
fn dispatch_l2_without_flags_is_the_host_dispatch() {
    // The title's create-device signature: `{Type = 0x69, Flags = 0}`, stride 12.
    let host = native_argument(&arg(console_type::DISPATCH_L2, [0; 3])).expect("plain dispatch");
    assert_eq!(raw(host), (D3D12_INDIRECT_ARGUMENT_TYPE_DISPATCH.0, [0; 3]));
    assert_eq!(
        native_argument(&arg(console_type::DISPATCH_L2, [0x20, 0, 0])).err(),
        Some("command-signature-arg-dispatch-l2-flags")
    );
}

#[test]
fn every_other_type_stops_and_shows_its_number() {
    for kind in (-1..=120).chain([i32::MIN, i32::MAX]) {
        if (0..=LAST_SHARED_TYPE).contains(&kind) || kind == console_type::DISPATCH_L2 {
            continue;
        }
        assert_eq!(native_argument(&arg(kind, [0; 3])).err(), Some("command-signature-arg-type"), "type {kind}");
    }
}

#[test]
fn the_title_signatures_decode() {
    // The five create-device signatures: draw/16, draw indexed/20, dispatch
    // L2/12, dispatch/12, dispatch mesh/12.
    for (kind, stride) in [(0, 16), (1, 20), (console_type::DISPATCH_L2, 12), (2, 12), (10, 12)] {
        let args = [arg(kind, [0; 3])];
        let desc = CommandSignatureDesc { byte_stride: stride, arg_count: 1, args: args.as_ptr(), node_mask: 0 };
        let host = command_signature_shape(&desc).expect("a PC signature");
        assert_eq!(host.len(), 1);
    }
    let mixed = [arg(6, [1, 0, 4]), arg(100, [4, 0, 0])];
    let desc = CommandSignatureDesc { byte_stride: 32, arg_count: 2, args: mixed.as_ptr(), node_mask: 0 };
    assert_eq!(command_signature_shape(&desc).err(), Some("command-signature-arg-type"));
    assert_eq!(refused_kind(&desc), Some(100));
}
