//! Device-free tests of the record's root SRV appended to a derived signature.

use super::*;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_ROOT_CONSTANTS, D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS, D3D12_ROOT_SIGNATURE_FLAGS, D3D12_ROOT_SIGNATURE_FLAG_NONE,
    D3D12_SHADER_VISIBILITY_ALL,
};

/// A serialized signature of one constant parameter of each of `counts` words.
pub(in crate::pipeline) fn words(counts: &[u32], flags: D3D12_ROOT_SIGNATURE_FLAGS) -> Vec<u8> {
    let parameters: Vec<_> = (0..)
        .zip(counts)
        .map(|(register, &count)| D3D12_ROOT_PARAMETER1 {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
            Anonymous: D3D12_ROOT_PARAMETER1_0 {
                Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: register, RegisterSpace: 0, Num32BitValues: count },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        })
        .collect();
    let desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
            Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 {
                NumParameters: parameters.len() as u32,
                pParameters: parameters.as_ptr(),
                NumStaticSamplers: 0,
                pStaticSamplers: std::ptr::null(),
                Flags: flags,
            },
        },
    };
    crate::pipeline::serialize_versioned_root_signature(&desc).expect("serialize")
}

#[test]
fn the_record_srv_follows_the_existing_parameters_and_is_declared() {
    let title = words(&[4, 8], D3D12_ROOT_SIGNATURE_FLAG_NONE);
    assert!(!carried(&title));
    let (host, index) = append_mesh_limit_param(&title).expect("appended");
    assert_eq!(index, 2);
    assert!(carried(&host));
}

#[test]
fn the_record_srv_takes_the_last_two_dwords_and_no_more() {
    let room = words(&[62], D3D12_ROOT_SIGNATURE_FLAG_NONE);
    let (host, index) = append_mesh_limit_param(&room).expect("appended");
    assert_eq!(index, 1);
    assert!(carried(&host));
    let full = words(&[63], D3D12_ROOT_SIGNATURE_FLAG_NONE);
    assert_eq!(append_mesh_limit_param(&full).expect("kept"), (full.clone(), NO_MESH_LIMIT_PARAM));
    assert!(!carried(&full));
}

#[test]
fn a_local_or_mesh_denying_signature_is_left_alone() {
    for flags in [D3D12_ROOT_SIGNATURE_FLAG_LOCAL_ROOT_SIGNATURE, D3D12_ROOT_SIGNATURE_FLAG_DENY_MESH_SHADER_ROOT_ACCESS] {
        let title = words(&[4], flags);
        assert_eq!(append_mesh_limit_param(&title).expect("kept"), (title.clone(), NO_MESH_LIMIT_PARAM));
        assert!(!carried(&title));
    }
}
