//! Device-free tests of the derived host root signature: every title
//! parameter kind keeps its index and lands at the translator's register.

use super::*;
use crate::pipeline::make::root_layout::{Binding, Class, RootLayout, ANY_STAGE};
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::{
    D3D12SerializeVersionedRootSignature, D3D12_DESCRIPTOR_RANGE1, D3D12_DESCRIPTOR_RANGE_FLAG_NONE,
    D3D12_DESCRIPTOR_RANGE_TYPE_SRV, D3D12_ROOT_DESCRIPTOR_FLAG_DATA_STATIC, D3D12_ROOT_DESCRIPTOR_TABLE1,
    D3D12_ROOT_SIGNATURE_FLAGS, D3D12_ROOT_SIGNATURE_FLAG_ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT,
    D3D12_SHADER_VISIBILITY, D3D12_SHADER_VISIBILITY_ALL, D3D12_SHADER_VISIBILITY_PIXEL,
    D3D12_SHADER_VISIBILITY_VERTEX, D3D12_STATIC_SAMPLER_DESC, D3D12_TEXTURE_ADDRESS_MODE_WRAP, D3D12_COMPARISON_FUNC_NEVER,
};

fn serialize(parameters: &[D3D12_ROOT_PARAMETER1], samplers: &[D3D12_STATIC_SAMPLER_DESC], flags: D3D12_ROOT_SIGNATURE_FLAGS) -> Vec<u8> {
    let desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
            Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 {
                NumParameters: parameters.len() as u32,
                pParameters: parameters.as_ptr(),
                NumStaticSamplers: samplers.len() as u32,
                pStaticSamplers: samplers.as_ptr(),
                Flags: flags,
            },
        },
    };
    let mut blob: Option<ID3DBlob> = None;
    // SAFETY: the description and its arrays live for the call.
    unsafe { D3D12SerializeVersionedRootSignature(&desc, &mut blob, None) }.expect("serialize");
    let blob = blob.expect("blob");
    // SAFETY: the blob's buffer of its own size.
    unsafe { std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize()) }.to_vec()
}

fn view(kind: windows::Win32::Graphics::Direct3D12::D3D12_ROOT_PARAMETER_TYPE, register: u32, space: u32) -> D3D12_ROOT_PARAMETER1 {
    D3D12_ROOT_PARAMETER1 {
        ParameterType: kind,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            Descriptor: D3D12_ROOT_DESCRIPTOR1 { ShaderRegister: register, RegisterSpace: space, Flags: D3D12_ROOT_DESCRIPTOR_FLAG_DATA_STATIC },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    }
}

fn constants(register: u32, space: u32, words: u32, visibility: D3D12_SHADER_VISIBILITY) -> D3D12_ROOT_PARAMETER1 {
    D3D12_ROOT_PARAMETER1 {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: register, RegisterSpace: space, Num32BitValues: words },
        },
        ShaderVisibility: visibility,
    }
}

/// A title signature with every parameter kind, title registers anywhere.
fn title(ranges: &[D3D12_DESCRIPTOR_RANGE1]) -> Vec<u8> {
    let table = D3D12_ROOT_PARAMETER1 {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE1 { NumDescriptorRanges: ranges.len() as u32, pDescriptorRanges: ranges.as_ptr() },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
    };
    let sampler = D3D12_STATIC_SAMPLER_DESC {
        AddressU: D3D12_TEXTURE_ADDRESS_MODE_WRAP,
        AddressV: D3D12_TEXTURE_ADDRESS_MODE_WRAP,
        AddressW: D3D12_TEXTURE_ADDRESS_MODE_WRAP,
        ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
        MaxLOD: 1000.0,
        ..Default::default()
    };
    serialize(
        &[
            view(D3D12_ROOT_PARAMETER_TYPE_SRV, 0, 3),
            constants(7, 5, 6, D3D12_SHADER_VISIBILITY_VERTEX),
            table,
            view(D3D12_ROOT_PARAMETER_TYPE_CBV, 2, 0),
            view(D3D12_ROOT_PARAMETER_TYPE_UAV, 9, 4),
        ],
        &[sampler],
        D3D12_ROOT_SIGNATURE_FLAG_ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT,
    )
}

fn srv_range(first: u32) -> D3D12_DESCRIPTOR_RANGE1 {
    D3D12_DESCRIPTOR_RANGE1 {
        RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
        NumDescriptors: 8,
        BaseShaderRegister: first,
        RegisterSpace: 0,
        Flags: D3D12_DESCRIPTOR_RANGE_FLAG_NONE,
        OffsetInDescriptorsFromTableStart: first,
    }
}

#[test]
fn every_parameter_kind_keeps_its_index_at_the_translator_register() {
    let ranges = [srv_range(0)];
    let (host, words, _) = derive_root_signature(&title(&ranges)).expect("derived");
    assert_eq!(words, 5, "the view words follow the title's five parameters");
    let layout = RootLayout::from_blob(&host).expect("layout");
    let at = |class, space, register| Binding { class, space, register };
    // Root SRV 0, CBV 3, UAV 4 at their index in space 1.
    assert!(layout.covers(at(Class::Srv, ROOT_VIEW_SPACE, 0), ANY_STAGE));
    assert!(layout.covers(at(Class::Cbv, ROOT_VIEW_SPACE, 3), ANY_STAGE));
    assert!(layout.covers(at(Class::Uav, ROOT_VIEW_SPACE, 4), ANY_STAGE));
    // Constants 1 at `b1` in the constants space; table 2 at `b2` in the
    // table space; nothing at the title's own registers.
    assert!(layout.covers(at(Class::Cbv, ROOT_CONSTANT_SPACE, 1), 1));
    assert!(layout.covers(at(Class::Cbv, TABLE_SPACE, 2), 5));
    assert!(!layout.covers(at(Class::Srv, 3, 0), ANY_STAGE));
    assert!(!layout.covers(at(Class::Srv, 0, 0), ANY_STAGE), "the table's range is gone");
    assert!(!layout.covers(at(Class::Sampler, 0, 0), ANY_STAGE), "title static samplers are not kept");
    // The view words: root SRV t255 in space 1.
    assert!(layout.covers(at(Class::Srv, ROOT_VIEW_SPACE, enginehook_decompiler::engine::layout::VIEW_WORDS.index), ANY_STAGE));
    // Heap flags on, the title's own flag kept.
    assert_eq!(layout.flags & 0xC01, 0xC01);
    // The AMD driver-extension UAV, `u0` in its space, for every stage; the
    // standard flavour has none.
    let amd_ext = super::AMD_EXT_SPACE;
    assert_eq!(layout.covers(at(Class::Uav, amd_ext, 0), 5), crate::gpu_build::AGS);
}

#[cfg(feature = "amd")]
#[test]
fn the_amd_ext_table_needs_a_dword_beside_the_mask() {
    let constants = |words| D3D12_ROOT_PARAMETER1 {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 0, RegisterSpace: 2, Num32BitValues: words },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_VERTEX,
    };
    let mut full = vec![constants(63)];
    assert!(!super::append_amd_ext(&mut full));
    assert_eq!(full.len(), 1);
    let mut room = vec![constants(62)];
    assert!(super::append_amd_ext(&mut room));
    assert_eq!(room.len(), 2);
}

#[test]
fn parameter_types_sizes_and_visibility_are_the_titles() {
    let ranges = [srv_range(0), srv_range(8)];
    let (host, _, _) = derive_root_signature(&title(&ranges)).expect("derived");
    let (params, _) = decode(&host);
    let kinds: Vec<_> = params.iter().map(|p| p.ParameterType).collect();
    assert_eq!(
        kinds,
        [
            D3D12_ROOT_PARAMETER_TYPE_SRV,
            D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
            D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
            D3D12_ROOT_PARAMETER_TYPE_CBV,
            D3D12_ROOT_PARAMETER_TYPE_UAV,
            D3D12_ROOT_PARAMETER_TYPE_SRV,
            // The AMD driver-extension UAV (`append_amd_ext`).
            #[cfg(feature = "amd")]
            D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            // The views of the SRV-only table (`table_cbv_param.rs`).
            D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
        ]
    );
    // SAFETY: the types above name the arms read.
    unsafe {
        assert_eq!(params[1].Anonymous.Constants.Num32BitValues, 6);
        assert_eq!(params[2].Anonymous.Constants.Num32BitValues, 1, "a table is one word");
        let kept = if crate::gpu_build::NVIDIA { D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE } else { D3D12_ROOT_DESCRIPTOR_FLAG_DATA_STATIC };
        assert_eq!(params[0].Anonymous.Descriptor.Flags, kept);
    }
    assert_eq!(params[1].ShaderVisibility, D3D12_SHADER_VISIBILITY_VERTEX);
    assert_eq!(params[2].ShaderVisibility, D3D12_SHADER_VISIBILITY_PIXEL);
}

#[test]
fn a_local_root_signature_passes_unchanged() {
    let local = serialize(&[view(D3D12_ROOT_PARAMETER_TYPE_SRV, 0, 3)], &[], D3D12_ROOT_SIGNATURE_FLAG_LOCAL_ROOT_SIGNATURE);
    assert_eq!(derive_root_signature(&local).expect("local"), (local, super::NO_WORDS_PARAM, super::TableCbvParams::EMPTY));
}

#[test]
fn an_unreadable_blob_is_named() {
    match derive_root_signature(&[1, 2, 3]) {
        Err(Error::Unsupported { shape, .. }) => assert_eq!(shape, "root-signature-deserialize-failed"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_full_signature_gets_no_view_words() {
    let constants = |words| D3D12_ROOT_PARAMETER1 {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 0, RegisterSpace: 2, Num32BitValues: words },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_VERTEX,
    };
    let mut full = vec![constants(63)];
    assert_eq!(super::append_words(&mut full), super::NO_WORDS_PARAM);
    assert_eq!(full.len(), 1);
    let mut room = vec![constants(62)];
    assert_eq!(super::append_words(&mut room), 1);
}

/// The parameters of a serialized signature (copied out) and its flags.
fn decode(blob: &[u8]) -> (Vec<D3D12_ROOT_PARAMETER1>, u32) {
    let mut out: Option<ID3D12VersionedRootSignatureDeserializer> = None;
    // SAFETY: as in `derive_root_signature`.
    unsafe {
        D3D12CreateVersionedRootSignatureDeserializer(
            blob.as_ptr().cast(),
            blob.len(),
            &ID3D12VersionedRootSignatureDeserializer::IID,
            std::ptr::from_mut(&mut out).cast(),
        )
    }
    .expect("deserializer");
    let deserializer = out.expect("deserializer");
    // SAFETY: version 1.1 asked for; arrays owned by the deserializer, copied
    // (the descriptor arms hold no pointer; tables are not read here).
    unsafe {
        let desc = &(*deserializer.GetRootSignatureDescAtVersion(D3D_ROOT_SIGNATURE_VERSION_1_1).expect("desc")).Anonymous.Desc_1_1;
        (std::slice::from_raw_parts(desc.pParameters, desc.NumParameters as usize).to_vec(), desc.Flags.0 as u32)
    }
}
