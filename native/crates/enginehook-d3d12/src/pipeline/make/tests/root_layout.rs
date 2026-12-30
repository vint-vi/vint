//! Device-free tests of the root-layout decode and the binding coverage.

use super::*;
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::{
    D3D12SerializeVersionedRootSignature, D3D12_DESCRIPTOR_RANGE1, D3D12_DESCRIPTOR_RANGE_FLAG_NONE,
    D3D12_DESCRIPTOR_RANGE_TYPE_SRV, D3D12_ROOT_CONSTANTS, D3D12_ROOT_DESCRIPTOR1,
    D3D12_ROOT_DESCRIPTOR_FLAG_NONE, D3D12_ROOT_DESCRIPTOR_TABLE1, D3D12_ROOT_PARAMETER1,
    D3D12_ROOT_PARAMETER1_0, D3D12_ROOT_SIGNATURE_DESC1, D3D12_ROOT_SIGNATURE_FLAGS,
    D3D12_SHADER_VISIBILITY_ALL, D3D12_SHADER_VISIBILITY_PIXEL, D3D12_VERSIONED_ROOT_SIGNATURE_DESC,
    D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0,
};

fn serialize(parameters: &[D3D12_ROOT_PARAMETER1], flags: u32) -> Vec<u8> {
    let desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
            Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 {
                NumParameters: parameters.len() as u32,
                pParameters: parameters.as_ptr(),
                NumStaticSamplers: 0,
                pStaticSamplers: std::ptr::null(),
                Flags: D3D12_ROOT_SIGNATURE_FLAGS(flags as i32),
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

/// The first boot root signature, as the debug layer showed it: one root SRV
/// at `t0 space3` visible to every stage, then the appended quad-mask
/// constant at `b0` in space `0xE000`, pixel only.
fn first_boot_root() -> Vec<u8> {
    let parameters = [
        D3D12_ROOT_PARAMETER1 {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_SRV,
            Anonymous: D3D12_ROOT_PARAMETER1_0 {
                Descriptor: D3D12_ROOT_DESCRIPTOR1 {
                    ShaderRegister: 0,
                    RegisterSpace: 3,
                    Flags: D3D12_ROOT_DESCRIPTOR_FLAG_NONE,
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
        D3D12_ROOT_PARAMETER1 {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
            Anonymous: D3D12_ROOT_PARAMETER1_0 {
                Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 0, RegisterSpace: 0xE000, Num32BitValues: 1 },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
        },
    ];
    serialize(&parameters, 0)
}

#[test]
fn the_first_boot_root_declares_t0_space3_and_not_the_translator_register() {
    let layout = RootLayout::from_blob(&first_boot_root()).expect("layout");
    assert_eq!(layout.flags, 0);
    let srv = |space| Binding { class: Class::Srv, space, register: 0 };
    assert!(layout.covers(srv(3), visibility(crate::pipeline::ShaderStage::Vertex)));
    // The translated vertex stage reads root parameter 0 at `t0 space1`: the
    // binding the device refused with E_INVALIDARG.
    assert!(!layout.covers(srv(1), visibility(crate::pipeline::ShaderStage::Vertex)));
    let mask = Binding { class: Class::Cbv, space: 0xE000, register: 0 };
    assert!(layout.covers(mask, visibility(crate::pipeline::ShaderStage::Pixel)));
    assert!(!layout.covers(mask, visibility(crate::pipeline::ShaderStage::Vertex)), "pixel-only");
    assert!(layout.covers(mask, ANY_STAGE), "compute ignores visibility");
}

#[test]
fn table_ranges_cover_their_registers_and_unbounded_ranges_cover_the_rest() {
    let ranges = [
        D3D12_DESCRIPTOR_RANGE1 {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
            NumDescriptors: 4,
            BaseShaderRegister: 2,
            RegisterSpace: 0,
            Flags: D3D12_DESCRIPTOR_RANGE_FLAG_NONE,
            OffsetInDescriptorsFromTableStart: 0,
        },
        D3D12_DESCRIPTOR_RANGE1 {
            RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
            NumDescriptors: u32::MAX,
            BaseShaderRegister: 0,
            RegisterSpace: 7,
            Flags: D3D12_DESCRIPTOR_RANGE_FLAG_NONE,
            OffsetInDescriptorsFromTableStart: 4,
        },
    ];
    let parameters = [D3D12_ROOT_PARAMETER1 {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE1 {
                NumDescriptorRanges: ranges.len() as u32,
                pDescriptorRanges: ranges.as_ptr(),
            },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    }];
    let layout = RootLayout::from_blob(&serialize(&parameters, FLAG_RESOURCE_HEAP)).expect("layout");
    assert_eq!(layout.flags, FLAG_RESOURCE_HEAP);
    let srv = |space, register| Binding { class: Class::Srv, space, register };
    assert!(!layout.covers(srv(0, 1), 5));
    assert!(layout.covers(srv(0, 2), 5));
    assert!(layout.covers(srv(0, 5), 5));
    assert!(!layout.covers(srv(0, 6), 5));
    assert!(layout.covers(srv(7, 100_000), 5));
    assert!(!layout.covers(Binding { class: Class::Uav, space: 7, register: 0 }, 5));
}

#[test]
fn the_layout_round_trips_through_its_private_data_words() {
    let layout = RootLayout::from_blob(&first_boot_root()).expect("layout");
    assert_eq!(RootLayout::decode(&layout.encode()), Some(layout));
    assert_eq!(RootLayout::decode(&[]), None);
    assert_eq!(RootLayout::decode(&[0, 1]), Some(RootLayout { flags: 0, dwords: 1, declared: Vec::new() }));
    assert_eq!(RootLayout::decode(&[0, 1, 9, 0, 0, 1, 0]), None, "unknown class");
}

#[test]
fn psv0_bindings_and_sfi0_heap_flags_are_read_from_the_emitted_container() {
    // PSV0 as the emitter writes it: 48-byte runtime info, one 24-byte entry
    // (SRV raw, space 1, t0..t0).
    let mut psv = Vec::new();
    psv.extend(48u32.to_le_bytes());
    psv.extend([0u8; 48]);
    psv.extend(1u32.to_le_bytes());
    psv.extend(24u32.to_le_bytes());
    for word in [4u32, 1, 0, 0, 11, 0] {
        psv.extend(word.to_le_bytes());
    }
    let sfi = SFI_RESOURCE_HEAP.to_le_bytes();
    let container = crate::dxbc::build(&[(FourCC::SFI0, &sfi[..]), (FourCC::PSV0, &psv)]);
    let (bindings, flags) = stage_bindings(&container).expect("bindings");
    assert_eq!(bindings, [Binding { class: Class::Srv, space: 1, register: 0 }]);
    assert_eq!(flags, SFI_RESOURCE_HEAP);
    assert!(stage_bindings(&[1, 2, 3]).is_none());
}

#[test]
fn heap_indexing_bits_are_the_dxil_feature_bits_the_emitter_writes() {
    // DXIL `ShaderFeatureInfo_ResourceDescriptorHeapIndexing` /
    // `SamplerDescriptorHeapIndexing`; the emitter's SFI0 word sets these
    // (1196 of 1288 cached boot shaders carry bit 25), never bits 30/31.
    assert_eq!(SFI_RESOURCE_HEAP, 1 << 25);
    assert_eq!(SFI_SAMPLER_HEAP, 1 << 26);
}

#[test]
fn host_owned_bindings_are_named_for_what_is_missing() {
    use enginehook_decompiler::engine::layout::{ROOT_CONSTANT_SPACE, ROOT_VIEW_SPACE, VIEW_WORDS};
    let at = |class, space, register| Binding { class, space, register };
    let layout = RootLayout::default();
    let unbound_shape = |b| unbound_shape(b, &layout);
    assert_eq!(unbound_shape(at(Class::Cbv, 0, 0)), "user-data-host-word-unported");
    assert_eq!(unbound_shape(at(Class::Srv, ROOT_VIEW_SPACE, VIEW_WORDS.index)), "view-words-root-signature-full");
    assert_eq!(unbound_shape(at(Class::Sampler, 0, 3)), "immediate-sampler-unported");
    assert_eq!(unbound_shape(at(Class::Srv, ROOT_VIEW_SPACE, 230)), "host-slot-unported");
    let amd_ext = crate::pipeline::make::derived_root::AMD_EXT_SPACE;
    assert_eq!(unbound_shape(at(Class::Uav, amd_ext, 0)), "amd-ext-root-signature-full");
    // A title parameter read with another kind than the title declared.
    assert_eq!(unbound_shape(at(Class::Srv, ROOT_VIEW_SPACE, 0)), "shader-binding-not-in-root-signature");
    assert_eq!(unbound_shape(at(Class::Cbv, ROOT_CONSTANT_SPACE, 4)), "shader-binding-not-in-root-signature");
}

// VINT, 2026-12-30. Inspect the DXIL the native pipeline will bind, without
// needing the title, a swap chain or a GPU.
#[test]
fn hdr_scene_stages_use_only_the_native_table_and_view_words() {
    use enginehook_decompiler::engine::layout::{TABLE_SPACE, VIEW_WORDS};
    let stages: [(&[u8], u32); 4] = [
        (include_bytes!(concat!(env!("OUT_DIR"), "/hdr_lut.dxil")), 1),
        (include_bytes!(concat!(env!("OUT_DIR"), "/hdr_lut_plain.dxil")), 1),
        (include_bytes!(concat!(env!("OUT_DIR"), "/hdr_output.dxil")), 0),
        (include_bytes!(concat!(env!("OUT_DIR"), "/hdr_calibration.dxil")), 0),
    ];
    for (dxil, register) in stages {
        let (bindings, features) = stage_bindings(dxil).expect("embedded HDR shader");
        assert_eq!(bindings.len(), 2, "{bindings:?}");
        assert!(bindings.contains(&Binding { class: Class::Cbv, space: TABLE_SPACE, register }));
        assert!(bindings.contains(&Binding { class: Class::Srv, space: VIEW_WORDS.space, register: VIEW_WORDS.index }));
        assert_ne!(features & SFI_RESOURCE_HEAP, 0);
        assert_eq!(features & SFI_SAMPLER_HEAP, 0);
    }
}
