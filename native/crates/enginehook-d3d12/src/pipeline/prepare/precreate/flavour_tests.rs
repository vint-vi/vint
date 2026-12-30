//! One list recorded by several build flavours, without a device.

use std::path::Path;

use super::*;
use crate::gpu_build::NVIDIA;
use crate::pipeline::prepare::precreate::list::Compute;
use crate::pipeline::prepare::precreate::merge;
use crate::pipeline::prepare::precreate::record::seen;
use crate::pipeline::make::root_layout::RootLayout;
use crate::pipeline::{append_mask_param, append_mesh_limit_param, derive_root_signature};

const STANDARD: Form = Form { ags: false, nvidia: false };
const AMD: Form = Form { ags: true, ..STANDARD };
const CARD: Form = Form { nvidia: true, ..STANDARD };
const ID: &str = "id";

fn key(blob: &[u8]) -> u128 {
    xxhash_rust::xxh3::xxh3_128(blob)
}

/// The title's signature: a constant block of `words`, a constant view and a
/// table of views, as this build derives it at a create.
fn derived(words: u32) -> Vec<u8> {
    let range = D3D12_DESCRIPTOR_RANGE1 { RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV, NumDescriptors: 4, ..Default::default() };
    let parameter = |kind, body| D3D12_ROOT_PARAMETER1 { ParameterType: kind, Anonymous: body, ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL };
    let params = [
        parameter(
            D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
            D3D12_ROOT_PARAMETER1_0 { Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 0, RegisterSpace: 0, Num32BitValues: words } },
        ),
        parameter(
            D3D12_ROOT_PARAMETER_TYPE_CBV,
            D3D12_ROOT_PARAMETER1_0 {
                Descriptor: D3D12_ROOT_DESCRIPTOR1 { ShaderRegister: 1, RegisterSpace: 0, Flags: D3D12_ROOT_DESCRIPTOR_FLAG_DATA_STATIC },
            },
        ),
        parameter(
            D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            D3D12_ROOT_PARAMETER1_0 { DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE1 { NumDescriptorRanges: 1, pDescriptorRanges: &range } },
        ),
    ];
    let desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
            Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 { NumParameters: params.len() as u32, pParameters: params.as_ptr(), ..Default::default() },
        },
    };
    let title = serialize_versioned_root_signature(&desc).unwrap();
    let (blob, ..) = derive_root_signature(&title).unwrap();
    let (blob, _) = append_mask_param(&blob).unwrap();
    let (blob, _) = append_mesh_limit_param(&blob).unwrap();
    blob
}

/// `blob` as the flavour `want` records it.
fn made(blob: &[u8], want: Form) -> Vec<u8> {
    form(blob, want).expect("known").into_owned()
}

/// A flavour whose list every build can read, and is not this one's.
fn other() -> Form {
    if OWN == AMD { STANDARD } else { AMD }
}

#[test]
fn a_root_signature_goes_to_another_flavour_and_back() {
    for words in [1, 8, 30] {
        let own = derived(words);
        assert!(matches!(form(&own, OWN), Some(Cow::Borrowed(_))), "its own form is not made again");
        if NVIDIA {
            assert!(form(&own, STANDARD).is_none() && form(&own, AMD).is_none(), "the title's promises are gone");
            continue;
        }
        let there = made(&own, other());
        assert_ne!(there, own);
        assert_eq!(made(&there, OWN), own, "the bytes a create of this build makes");
        // The table is one DWORD, wherever the signature came from.
        let dwords = |want| RootLayout::from_blob(&made(&own, want)).unwrap().dwords;
        assert_eq!(dwords(AMD), dwords(STANDARD) + 1);
        // The third flavour's, whichever recorded it.
        assert_eq!(made(&there, CARD), made(&own, CARD));
        assert!(form(&made(&own, CARD), OWN).is_none());
    }
}

/// `blob` as a build before the views by register recorded it: each appended
/// table has its constant views alone.
fn before_registers(blob: &[u8]) -> Vec<u8> {
    let mut out: Option<ID3D12VersionedRootSignatureDeserializer> = None;
    // SAFETY: the blob and the out pointer live for the call.
    unsafe {
        D3D12CreateVersionedRootSignatureDeserializer(
            blob.as_ptr().cast(),
            blob.len(),
            &ID3D12VersionedRootSignatureDeserializer::IID,
            std::ptr::from_mut(&mut out).cast(),
        )
    }
    .unwrap();
    let deserializer = out.unwrap();
    // SAFETY: version 1.1 makes `Desc_1_1` the live arm; it and its arrays
    // live as long as the deserializer.
    let (desc, mut params) = unsafe {
        let desc = (*deserializer.GetRootSignatureDescAtVersion(D3D_ROOT_SIGNATURE_VERSION_1_1).unwrap()).Anonymous.Desc_1_1;
        (desc, std::slice::from_raw_parts(desc.pParameters, desc.NumParameters as usize).to_vec())
    };
    for p in &mut params {
        if p.ParameterType == D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE {
            // The first range is the constant views'; the AGS table has one.
            p.Anonymous.DescriptorTable.NumDescriptorRanges = 1;
        }
    }
    serialize_versioned_root_signature(&D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 { Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 { pParameters: params.as_ptr(), ..desc } },
    })
    .unwrap()
}

/// A list recorded before the stages found every view of a table by its
/// register names signatures with constant views alone: they are read as the
/// ones a create makes now, whichever flavour recorded them.
#[test]
fn a_signature_of_constant_views_alone_gets_every_class() {
    for words in [1, 8, 30, 55] {
        let own = derived(words);
        let before = before_registers(&own);
        assert_ne!(before, own, "{words} words");
        assert_eq!(form(&before, OWN).as_deref(), Some(&own[..]), "{words} words");
    }
    if !NVIDIA {
        let own = derived(8);
        assert_eq!(made(&before_registers(&made(&own, other())), OWN), own, "another flavour's");
    }
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(list::FILE);
    let (own, before) = (derived(8), before_registers(&derived(8)));
    write(&path, &[root(&before), compute(1, &before, 1), root(&own), compute(2, &own, 1), compute(3, &own, 2)]);
    let read = list::host(list::read(&path, ID).unwrap());
    assert_eq!(names(&read), [1, 3], "each pipeline once");
    assert!(read.records.iter().all(|r| r.root().is_none_or(|root| root == key(&own))));
}

#[test]
fn a_full_root_signature_is_not_guessed() {
    // With so many words the last parameters no longer fit in one flavour.
    for words in 52..=60 {
        let own = derived(words);
        for want in [STANDARD, AMD, CARD] {
            if let Some(there) = form(&own, want)
                && !want.nvidia
                && let Some(back) = form(&there, OWN)
            {
                assert_eq!(back.as_ref(), own, "{words} words to {want:?}");
            }
        }
    }
    // What the runtime does not read stays as it is.
    assert_eq!(form(&[1, 2, 3], other()).as_deref(), Some(&[1u8, 2, 3][..]));
}

/// A signature the derivation never saw shows no flavour: it keeps its bytes,
/// and with them its key.
#[test]
fn a_root_signature_without_a_mark_keeps_its_bytes() {
    let view = D3D12_ROOT_PARAMETER {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_CBV,
        Anonymous: D3D12_ROOT_PARAMETER_0 { Descriptor: D3D12_ROOT_DESCRIPTOR { ShaderRegister: 0, RegisterSpace: 0 } },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    };
    let desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: D3D_ROOT_SIGNATURE_VERSION_1_0,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
            Desc_1_0: D3D12_ROOT_SIGNATURE_DESC { NumParameters: 1, pParameters: &view, ..Default::default() },
        },
    };
    let blob = serialize_versioned_root_signature(&desc).unwrap();
    for want in [STANDARD, AMD, CARD] {
        assert_eq!(form(&blob, want).as_deref(), Some(&blob[..]), "{want:?}");
    }
}

fn root(blob: &[u8]) -> Record {
    Record::Root(Root { key: key(blob), node_mask: 0, blob: blob.to_vec() })
}

fn compute(name: u128, root: &[u8], cs: u8) -> Record {
    Record::Compute(Compute { name, root: key(root), cs: [cs; 32], node_mask: 0, flags: D3D12_PIPELINE_STATE_FLAG_NONE })
}

fn write(path: &Path, records: &[Record]) -> Vec<u8> {
    let mut bytes = list::header(ID);
    records.iter().for_each(|record| bytes.extend_from_slice(&list::frame(&list::encode(record))));
    std::fs::write(path, &bytes).unwrap();
    bytes
}

fn names(list: &List) -> Vec<u128> {
    list.records.iter().filter(|r| r.root().is_some()).map(Record::name).collect()
}

/// A list as two flavours of the version before this one left it: `(path,
/// this build's root blob, the other's)`. Pipelines 1 and 2 are in both forms,
/// 3 in the other's only, 4 in this one's only.
fn mixed(dir: &Path) -> (std::path::PathBuf, Vec<u8>, Vec<u8>) {
    let there = if NVIDIA { made_for_card_from_standard() } else { made(&derived(8), other()) };
    let own = made(&there, OWN);
    let path = dir.join(list::FILE);
    write(
        &path,
        &[
            root(&there),
            compute(11, &there, 1),
            compute(12, &there, 2),
            compute(13, &there, 3),
            root(&own),
            compute(21, &own, 1),
            compute(22, &own, 2),
            compute(24, &own, 4),
        ],
    );
    (path, own, there)
}

/// A standard signature, in the `nvidia` build that cannot derive one: the
/// parameters every flavour derives alike, without a mark.
fn made_for_card_from_standard() -> Vec<u8> {
    let words = D3D12_ROOT_PARAMETER1 {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_SRV,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            Descriptor: D3D12_ROOT_DESCRIPTOR1 {
                ShaderRegister: VIEW_WORDS.index,
                RegisterSpace: ROOT_VIEW_SPACE,
                Flags: D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE,
            },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    };
    let mask = D3D12_ROOT_PARAMETER1 {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 0, RegisterSpace: QUAD_MASK_SPACE, Num32BitValues: 1 },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
    };
    let params = [words, mask];
    let desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
            Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 { NumParameters: 2, pParameters: params.as_ptr(), ..Default::default() },
        },
    };
    serialize_versioned_root_signature(&desc).unwrap()
}

#[test]
fn a_list_two_flavours_wrote_is_read_as_this_builds_own() {
    let dir = tempfile::tempdir().unwrap();
    let (path, own, _) = mixed(dir.path());
    let list = list::host(list::read(&path, ID).unwrap());
    assert_eq!(names(&list), [11, 12, 13, 24], "each pipeline once");
    assert_eq!((list.repeated, list.foreign), (2, 0));
    assert!(list.records.iter().all(|r| r.root().is_none_or(|root| root == key(&own))));
    let roots: Vec<&Root> = list.records.iter().filter_map(|r| if let Record::Root(root) = r { Some(root) } else { None }).collect();
    assert_eq!(roots.len(), 1);
    assert_eq!((roots[0].key, &roots[0].blob), (key(&own), &own));
    // The recipe is the one this build's own create has: what its library was
    // seen to hold stays known.
    let ids: Vec<Id> = list.records.iter().map(Record::id).collect();
    assert_eq!(list.ids, ids);
}

#[test]
fn a_mixed_list_is_healed_once_and_every_flavour_keeps_its_pipelines() {
    let dir = tempfile::tempdir().unwrap();
    let (path, own, there) = mixed(dir.path());
    let before = list::read(&path, ID).unwrap();
    let flavours = [STANDARD, AMD, CARD];
    let seen = |records: &[Record], want: Form| -> HashSet<Id> {
        let roots = Roots::in_form(records, want);
        records.iter().filter(|r| r.root().is_some()).filter_map(|r| { let mut r = r.clone(); roots.apply(&mut r).then(|| r.id()) }).collect()
    };
    let kept = |records: &[Record]| -> Vec<Record> { records.iter().zip(once(records)).filter_map(|(r, stays)| stays.then(|| r.clone())).collect() };
    let after = List { records: kept(&before.records), ..List::default() };
    assert_eq!(names(&after).len(), 4);
    for want in flavours {
        assert_eq!(seen(&before.records, want), seen(&after.records, want), "{want:?}");
    }
    let roots: Vec<u128> = after.records.iter().filter(|r| r.root().is_none()).map(Record::name).collect();
    assert_eq!(roots, [key(&there), key(&own)], "no root signature goes");
    if NVIDIA {
        assert_eq!(names(&after)[0], 11, "the record every flavour can read stays");
    }
    assert_eq!(kept(&after.records).len(), after.records.len(), "once");
}

#[test]
fn a_create_another_flavour_recorded_is_known() {
    let own = derived(8);
    let there = if NVIDIA { made_for_card_from_standard() } else { made(&own, other()) };
    let own = made(&there, OWN);
    let source = [9u8; 32];
    let stage = crate::pipeline::stage::stage_key::host_key(&source);
    let on = |name, root: &[u8], cs| Record::Compute(Compute { name, root: key(root), cs, node_mask: 0, flags: D3D12_PIPELINE_STATE_FLAG_NONE });
    let list = list::host(List { records: vec![root(&there), on(1, &there, source)], places: vec![Default::default(); 2], ..List::default() });
    assert_eq!(names(&list), [1]);
    let seen = seen(&list);
    // The root signature is written in this form too, the pipeline is not.
    assert!(!seen.contains_key(&root(&own).id()) && seen.contains_key(&on(2, &own, stage).id()));
}

#[test]
fn a_pipeline_of_another_machine_and_flavour_is_merged_once() {
    let dir = tempfile::tempdir().unwrap();
    let (_, own, there) = mixed(dir.path());
    let base = vec![root(&own), compute(1, &own, 1)];
    let (all, added) = merge::union(base, vec![root(&there), compute(2, &there, 1), compute(3, &there, 2)]);
    assert_eq!(added, 2, "the root signature and the pipeline the list lacked");
    assert_eq!(all.last().map(Record::name), Some(3));
}
