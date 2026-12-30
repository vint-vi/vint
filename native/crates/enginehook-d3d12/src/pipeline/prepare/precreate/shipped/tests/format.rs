//! What goes in comes out, sorted; what may not leave is refused.

use super::*;
use crate::pipeline::prepare::precreate::shipped::{format, roots::Plain};
use crate::pipeline::serialize_versioned_root_signature;

/// A signature with every kind of parameter.
fn every_kind() -> Root {
    let range = |kind, space, offset| D3D12_DESCRIPTOR_RANGE1 {
        RangeType: kind,
        NumDescriptors: u32::MAX,
        BaseShaderRegister: 3,
        RegisterSpace: space,
        Flags: D3D12_DESCRIPTOR_RANGE_FLAG_DESCRIPTORS_VOLATILE,
        OffsetInDescriptorsFromTableStart: offset,
    };
    let ranges = [range(D3D12_DESCRIPTOR_RANGE_TYPE_SRV, 200, 0), range(D3D12_DESCRIPTOR_RANGE_TYPE_CBV, 201, 0)];
    let param = |kind, body, visibility| D3D12_ROOT_PARAMETER1 { ParameterType: kind, Anonymous: body, ShaderVisibility: visibility };
    let view = |register, flags| D3D12_ROOT_PARAMETER1_0 { Descriptor: D3D12_ROOT_DESCRIPTOR1 { ShaderRegister: register, RegisterSpace: 0, Flags: flags } };
    let params = [
        param(
            D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
            D3D12_ROOT_PARAMETER1_0 { Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 0, RegisterSpace: 7, Num32BitValues: 5 } },
            D3D12_SHADER_VISIBILITY_PIXEL,
        ),
        param(D3D12_ROOT_PARAMETER_TYPE_CBV, view(1, D3D12_ROOT_DESCRIPTOR_FLAG_DATA_STATIC), D3D12_SHADER_VISIBILITY_ALL),
        param(D3D12_ROOT_PARAMETER_TYPE_SRV, view(2, D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE), D3D12_SHADER_VISIBILITY_VERTEX),
        param(D3D12_ROOT_PARAMETER_TYPE_UAV, view(3, D3D12_ROOT_DESCRIPTOR_FLAG_NONE), D3D12_SHADER_VISIBILITY_ALL),
        param(
            D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            D3D12_ROOT_PARAMETER1_0 { DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE1 { NumDescriptorRanges: 2, pDescriptorRanges: ranges.as_ptr() } },
            D3D12_SHADER_VISIBILITY_ALL,
        ),
    ];
    let desc = D3D12_ROOT_SIGNATURE_DESC1 { NumParameters: params.len() as u32, pParameters: params.as_ptr(), Flags: D3D12_ROOT_SIGNATURE_FLAG_DENY_HULL_SHADER_ROOT_ACCESS, ..Default::default() };
    serialized(desc)
}

fn serialized(desc: D3D12_ROOT_SIGNATURE_DESC1) -> Root {
    let blob = serialize_versioned_root_signature(&D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 { Desc_1_1: desc },
    })
    .unwrap();
    Root { key: xxhash_rust::xxh3::xxh3_128(&blob), node_mask: 0, blob }
}

#[test]
fn a_list_comes_out_as_it_went_in_whatever_its_order() {
    let (a, b) = (root(4), every_kind());
    let entries = [
        (compute(1, &b), false),
        (graphics(10, &a, b"TEXCOORD", 0), false),
        (graphics(10, &a, b"TEXCOORD", 3), false),
        (mesh(20, &a, true), true),
        (mesh(20, &a, false), false),
    ];
    let file = format::write(&contents(&[&a, &b], &entries)).unwrap();
    let mut turned = entries.to_vec();
    turned.reverse();
    turned.push(entries[0].clone());
    assert_eq!(format::write(&contents(&[&b, &a], &turned)).unwrap(), file, "neither order nor a repeat is in it");

    let read = format::read(&file).unwrap();
    assert_eq!((read.title, format::head(&file).unwrap().title), (TITLE, TITLE));
    let mut roots = read.roots.iter().map(Record::name).collect::<Vec<_>>();
    roots.sort_unstable();
    let mut want = [a.key, b.key];
    want.sort_unstable();
    assert_eq!(roots, want);
    assert_eq!(encoded(read.entries.iter().map(|entry| entry.record.clone())), encoded(entries.iter().map(|(record, _)| nameless(record))));
    let drawn: Vec<Vec<u8>> = read.entries.iter().filter(|entry| entry.drawn).map(|entry| list::encode(&entry.record)).collect();
    assert_eq!(drawn, [list::encode(&nameless(&entries[3].0))]);
}

#[test]
fn a_root_signature_is_the_numbers_of_its_parameters() {
    for root in [root(1), every_kind()] {
        assert_eq!(Plain::of(&root).unwrap().root().unwrap(), root);
    }
}

#[test]
fn what_may_not_leave_is_refused_by_name() {
    let a = root(4);
    let refused = |roots: &[&Root], record| format::write(&contents(roots, &[(record, false)])).err();
    assert_eq!(refused(&[&a], graphics(1, &a, b"SOME_NAME_OF_THE_TITLE", 0)), Some(SEMANTIC_UNKNOWN));
    assert_eq!(refused(&[], compute(1, &a)), Some(ROOT_MISSING));
    let wrap = D3D12_TEXTURE_ADDRESS_MODE_WRAP;
    let sampler = D3D12_STATIC_SAMPLER_DESC { AddressU: wrap, AddressV: wrap, AddressW: wrap, ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER, ..Default::default() };
    let sampled = serialized(D3D12_ROOT_SIGNATURE_DESC1 { NumStaticSamplers: 1, pStaticSamplers: &sampler, ..Default::default() });
    assert_eq!(refused(&[&sampled], compute(1, &sampled)), Some(ROOT_NOT_PLAIN));
    let unread = Root { blob: b"other bytes".to_vec(), ..a.clone() };
    assert_eq!(refused(&[&unread], compute(1, &a)), Some(ROOT_NOT_PLAIN));
}

#[test]
fn a_damaged_file_is_refused_or_says_the_same() {
    let a = root(4);
    let file = format::write(&contents(&[&a], &[(compute(1, &a), false), (mesh(9, &a, false), false)])).unwrap();
    for at in 0..file.len() {
        let mut bad = file.clone();
        bad[at] ^= 0x10;
        match format::read(&bad) {
            Err(refusal) => assert_eq!(refusal, if at < 8 { OTHER_FORM } else { DAMAGED }, "byte {at}"),
            // A bit of the packing that means nothing.
            Ok(read) => assert_eq!(format::write(&read).unwrap(), file, "byte {at}"),
        }
        assert!(format::read(&file[..at]).is_err(), "cut at {at}");
    }
}
