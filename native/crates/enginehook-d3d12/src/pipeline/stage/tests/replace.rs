//! The native shader replacement table: decode, the interface contract and
//! its named refusals, determinism, and one real `dxc` build of the test-only
//! fixture (`tests/fixtures/shader-replacement`).

use std::sync::Arc;

use crate::dxbc::{FourCC, build};

use super::replace::{
    self, INTERFACE_MISMATCH, INTERFACE_UNREADABLE, SAMPLER_SLOT_TAKEN, SAMPLER_UNKNOWN, TABLE_MALFORMED, Table,
};
use super::replace_interface::{Interface, compare};
use super::stages::{HostStage, ImmediateSlot};
use super::translator;
use super::super::{PixelForm, ShaderStage};
use enginehook_decompiler::engine::Form;

#[path = "../../../../build_replacements.rs"]
mod table;

const KEY: [u8; 32] = [0x11; 32];

/// One PSV0 binding row: (class kind, space, register).
type Row = (u32, u32, u32);

/// A minimal DXIL container: program kind, PSV0 (runtime info with the
/// stage and thread group, the binding rows), SFI0 flags and an output
/// signature of `outputs` (semantic, register).
fn container(kind: u32, threads: u32, bindings: &[Row], flags: u64, outputs: &[(&str, u32)]) -> Vec<u8> {
    let mut psv = Vec::new();
    psv.extend(48u32.to_le_bytes());
    let mut info = [0u8; 48];
    info[24] = kind as u8;
    info[36..40].copy_from_slice(&threads.to_le_bytes());
    info[40..44].copy_from_slice(&1u32.to_le_bytes());
    info[44..48].copy_from_slice(&1u32.to_le_bytes());
    psv.extend(info);
    psv.extend((bindings.len() as u32).to_le_bytes());
    if !bindings.is_empty() {
        psv.extend(24u32.to_le_bytes());
        for &(class, space, register) in bindings {
            for w in [class, space, register, register, 0, 0] {
                psv.extend(w.to_le_bytes());
            }
        }
    }
    let program = ((kind << 16) | 0x66).to_le_bytes();
    let sfi = flags.to_le_bytes();
    let osg = signature(outputs);
    build(&[
        (FourCC::SFI0, &sfi),
        (FourCC::OSG1, &osg),
        (FourCC::PSV0, &psv),
        (FourCC::DXIL, &program),
    ])
}

fn signature(rows: &[(&str, u32)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend((rows.len() as u32).to_le_bytes());
    out.extend(8u32.to_le_bytes());
    let mut name_at = 8 + 32 * rows.len() as u32;
    let mut names = Vec::new();
    for &(name, register) in rows {
        for w in [0, name_at, 0, 0, 3, register] {
            out.extend(w.to_le_bytes());
        }
        out.extend([0xf, 0, 0, 0]);
        out.extend(0u32.to_le_bytes());
        names.extend(name.as_bytes());
        names.push(0);
        name_at += name.len() as u32 + 1;
    }
    out.extend(names);
    out
}

/// UAV (`PSVResourceType` 6) `u0 space1`, SRV (3) `t0 space1`.
const UAV: Row = (6, 1, 0);
const SRV: Row = (3, 1, 0);
const COMPUTE: u32 = 5;
const PIXEL: u32 = 0;

fn stage(stage: ShaderStage, dxil: Vec<u8>) -> HostStage {
    HostStage { stage, dxil: Arc::from(dxil), samplers: Arc::from([]) }
}

fn one_table(stage_byte: u8, dxil: Vec<u8>) -> Table {
    Table::decode(&table::pack(vec![(KEY, stage_byte, dxil)]).unwrap()).unwrap()
}

#[test]
fn the_product_table_decodes_at_boot() {
    replace::load().expect("the embedded table decodes");
}

#[test]
fn a_packed_table_decodes_and_lists_its_keys() {
    let dxil = container(COMPUTE, 64, &[UAV], 0, &[]);
    let other = [0x22; 32];
    let bytes = table::pack(vec![(other, 6, vec![1, 2, 3]), (KEY, 8, dxil)]).unwrap();
    let decoded = Table::decode(&bytes).unwrap();
    assert_eq!(decoded.len(), 2);
    assert!(decoded.listed(&KEY) && decoded.listed(&other));
    assert!(!decoded.listed(&[0x33; 32]));
}

#[test]
fn a_damaged_table_is_refused_by_name() {
    let good = table::pack(vec![(KEY, 8, vec![1, 2, 3])]).unwrap();
    let mut bad_magic = good.clone();
    bad_magic[0] = b'X';
    let mut trailing = good.clone();
    trailing.push(0);
    let mut bad_stage = good.clone();
    bad_stage[12 + 32] = 9;
    let empty = table::pack(vec![(KEY, 8, Vec::new())]).unwrap();
    for bytes in [&bad_magic, &trailing, &bad_stage, &good[..good.len() - 1].to_vec(), &empty] {
        assert_eq!(Table::decode(bytes).err(), Some(TABLE_MALFORMED));
    }
    // Keys out of order (a table `pack` never writes).
    let mut unsorted = Vec::from(table::MAGIC);
    unsorted.extend(table::VERSION.to_le_bytes());
    unsorted.extend(2u32.to_le_bytes());
    for key in [[0x22u8; 32], KEY] {
        unsorted.extend(key);
        unsorted.push(8);
        unsorted.push(0);
        unsorted.extend(1u32.to_le_bytes());
        unsorted.push(0);
        unsorted.extend(0u32.to_le_bytes());
    }
    assert_eq!(Table::decode(&unsorted).err(), Some(TABLE_MALFORMED));
}

#[test]
fn packing_is_deterministic_and_refuses_a_duplicate_key() {
    let a = (KEY, 8, vec![1]);
    let b = ([0x22; 32], 6, vec![2, 2]);
    assert_eq!(table::pack(vec![a.clone(), b.clone()]), table::pack(vec![b, a.clone()]));
    let error = table::pack(vec![a.clone(), a]).unwrap_err();
    assert!(error.starts_with("shader-replacement-duplicate-key"), "{error}");
}

#[test]
fn source_names_carry_the_whole_key_and_a_stage() {
    let hex = "11".repeat(32);
    assert_eq!(table::parse_name(&format!("{hex}.cs.hlsl")), Ok((KEY, 8)));
    assert_eq!(table::parse_name(&format!("{hex}.ps.hlsl")), Ok((KEY, 6)));
    for bad in [format!("{}.cs.hlsl", &hex[..16]), format!("{hex}.hs.hlsl"), format!("{hex}.cs.txt"), "zz.cs.hlsl".into()] {
        assert!(table::parse_name(&bad).unwrap_err().starts_with("shader-replacement-name"), "{bad}");
    }
}

#[test]
fn an_unlisted_key_answers_the_translated_stage() {
    let table = one_table(8, container(COMPUTE, 64, &[UAV], 0, &[]));
    let translated = stage(ShaderStage::Compute, container(COMPUTE, 64, &[UAV, SRV], 0, &[]));
    assert_eq!(table.resolve(&[0x44; 32], translated.clone()), Ok(translated));
}

#[test]
fn a_matching_interface_answers_the_replacement() {
    let ours = container(COMPUTE, 64, &[UAV], 0, &[]);
    let table = one_table(8, ours.clone());
    // The replacement binds a subset: it reads less than the translation.
    let translated = stage(ShaderStage::Compute, container(COMPUTE, 64, &[UAV, SRV], 0x200_0000, &[]));
    let used = table.resolve(&KEY, translated).unwrap();
    assert_eq!(&*used.dxil, &ours[..]);
    assert_eq!(used.stage, ShaderStage::Compute);
}

#[test]
fn a_binding_outside_the_translated_set_is_a_named_mismatch() {
    let table = one_table(8, container(COMPUTE, 64, &[UAV, SRV], 0, &[]));
    let translated = stage(ShaderStage::Compute, container(COMPUTE, 64, &[UAV], 0, &[]));
    assert_eq!(table.resolve(&KEY, translated.clone()), Err(INTERFACE_MISMATCH));
    // The verdict is kept: the next create of the key stops the same way.
    assert_eq!(table.resolve(&KEY, translated), Err(INTERFACE_MISMATCH));
}

/// The translated stage finds a view of table 1 by its register; the
/// replacement takes the start of that table and the view from the heap. Both
/// are in every signature derived for such a stage. Another table's start and
/// the sampler heap are not vouched for.
#[test]
fn a_replacement_may_take_a_table_the_stage_reads_by_register() {
    const HEAP: u64 = 0x200_0000;
    let start = |table| (2, enginehook_decompiler::engine::layout::TABLE_SPACE, table);
    let by_register: Row = (3, super::super::make::table_cbv_param::table_cbv_space(1), 0);
    let rows = |theirs: &[Row], ours: &[Row], flags| -> Vec<String> {
        let of = |rows, flags| Interface::of(&container(COMPUTE, 64, rows, flags, &[])).unwrap();
        compare(&of(theirs, 0), &of(ours, flags)).into_iter().map(|m| m.field).collect()
    };
    assert!(rows(&[by_register], &[start(1)], HEAP).is_empty());
    assert_eq!(rows(&[by_register], &[start(0)], HEAP), ["binding"]);
    assert_eq!(rows(&[by_register], &[start(1)], 0x400_0000), ["heap-indexing"]);
    assert_eq!(rows(&[UAV], &[start(1)], HEAP), ["binding", "heap-indexing"]);
}

#[test]
fn every_differing_row_is_named() {
    let theirs = Interface::of(&container(PIXEL, 0, &[SRV], 0, &[("SV_Target", 0), ("SV_Target", 1)])).unwrap();
    let ours = Interface::of(&container(PIXEL, 0, &[UAV], 0x400_0000, &[("SV_Target", 0), ("SV_TARGET", 2)])).unwrap();
    let fields: Vec<String> = compare(&theirs, &ours).into_iter().map(|m| m.field).collect();
    assert_eq!(fields, ["binding", "heap-indexing", "output-signature", "output-signature"]);
    // Semantic names compare case-insensitively.
    let lower = Interface::of(&container(PIXEL, 0, &[], 0, &[("sv_target", 0)])).unwrap();
    let upper = Interface::of(&container(PIXEL, 0, &[], 0, &[("SV_Target", 0)])).unwrap();
    assert!(compare(&lower, &upper).is_empty());
}

#[test]
fn another_thread_group_or_stage_is_a_mismatch() {
    let theirs = Interface::of(&container(COMPUTE, 64, &[], 0, &[])).unwrap();
    let ours = Interface::of(&container(COMPUTE, 32, &[], 0, &[])).unwrap();
    let rows = compare(&theirs, &ours);
    assert_eq!(rows.len(), 1);
    assert_eq!((rows[0].field.as_str(), rows[0].translated.as_str(), rows[0].replacement.as_str()), ("threads-x", "64", "32"));
    let table = one_table(6, container(COMPUTE, 64, &[], 0, &[]));
    let translated = stage(ShaderStage::Compute, container(COMPUTE, 64, &[], 0, &[]));
    assert_eq!(table.resolve(&KEY, translated), Err(INTERFACE_MISMATCH), "a pixel replacement for a compute key");
}

#[test]
fn an_unreadable_interface_is_refused_by_name() {
    let table = one_table(8, build(&[(FourCC::DXIL, &[0; 8])]));
    let translated = stage(ShaderStage::Compute, container(COMPUTE, 64, &[], 0, &[]));
    assert_eq!(table.resolve(&KEY, translated), Err(INTERFACE_UNREADABLE));
}

/// The test-only fixture compiled by the build's own `dxc` call: equal bytes
/// on every compile, an interface the reader understands, and a thread-group
/// change caught as a mismatch. Needs the pinned `dxc.exe`.
#[test]
fn the_fixture_compiles_deterministically_and_keeps_its_interface() {
    let Some(dxc) = table::find_dxc() else {
        eprintln!("no pinned dxc (docs/building.md); replacement compile check skipped");
        return;
    };
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/shader-replacement");
    let sources = table::sources(&dir).unwrap();
    assert_eq!(sources.len(), 1);
    let (source, key, stage_byte) = &sources[0];
    assert_eq!((*key, *stage_byte), (KEY, 8));
    let out = tempfile::tempdir().unwrap();
    let first = table::compile(&dxc, source, 8, &out.path().join("a.dxil")).unwrap();
    let second = table::compile(&dxc, source, 8, &out.path().join("b.dxil")).unwrap();
    assert_eq!(first, second, "dxc output is deterministic");
    let theirs = Interface::of(&first).expect("dxc output has an interface");
    assert_eq!(theirs.facts.iter().find(|(n, _)| *n == "threads-x"), Some(&("threads-x", 64)));
    let variant = out.path().join("variant.cs.hlsl");
    let text = std::fs::read_to_string(source).unwrap().replace("numthreads(64, 1, 1)", "numthreads(32, 1, 1)");
    std::fs::write(&variant, text).unwrap();
    let narrow = table::compile(&dxc, &variant, 8, &out.path().join("c.dxil")).unwrap();
    let fields: Vec<String> = compare(&theirs, &Interface::of(&narrow).unwrap()).into_iter().map(|m| m.field).collect();
    assert_eq!(fields, ["threads-x"]);
    // Against itself as the translated stage, the fixture is used.
    let table = Table::decode(&table::pack(vec![(KEY, 8, first.clone())]).unwrap()).unwrap();
    let used = table.resolve(&KEY, stage(ShaderStage::Compute, first.clone())).unwrap();
    assert_eq!(&*used.dxil, &first[..]);
}

#[test]
fn sampler_pins_parse_and_refuse_bad_lines_by_name() {
    let text = "// enginehook-sampler 1023 0\n  // enginehook-sampler 1022 1\nfloat4 x;";
    assert_eq!(table::pins(text), Ok(vec![(1023, 0), (1022, 1)]));
    for bad in [
        "// enginehook-sampler 1024 0",
        "// enginehook-sampler 7",
        "// enginehook-sampler 7 0 1",
        "// enginehook-sampler 7 0\n// enginehook-sampler 7 1",
    ] {
        assert!(table::pins(bad).unwrap_err().starts_with("shader-replacement-sampler-pin"), "{bad}");
    }
}

/// A pinned replacement books its slot with the translated sampler's
/// description and lists it; an unknown index and a slot holding another
/// description stop by name.
#[test]
fn a_sampler_pin_books_the_translated_description() {
    let dxil = container(COMPUTE, 64, &[UAV], 0, &[]);
    // Two descriptions no other test books.
    let [linear, point] = [0x3B1, 0x3B2].map(|bias| crate::descriptor::immediate::slots::tests::sampler(bias).bits());
    assert_ne!(linear, point);
    let translated = HostStage {
        stage: ShaderStage::Compute,
        dxil: Arc::from(dxil.clone()),
        samplers: Arc::from([ImmediateSlot { slot: 900, bits: point }, ImmediateSlot { slot: 901, bits: linear }]),
    };
    let pinned = |pins: Vec<(u16, u8)>| Table::decode(&table::pack_pinned(vec![(KEY, 8, pins, dxil.clone())]).unwrap()).unwrap();
    let used = pinned(vec![(1010, 1)]).resolve(&KEY, translated.clone()).unwrap();
    assert_eq!(used.samplers.len(), 3);
    assert_eq!((used.samplers[2].slot, used.samplers[2].bits), (1010, linear));
    // Booked: the slot keeps that description, another one is refused.
    assert_eq!(pinned(vec![(1010, 0)]).resolve(&KEY, translated.clone()), Err(SAMPLER_SLOT_TAKEN));
    assert_eq!(pinned(vec![(1011, 2)]).resolve(&KEY, translated), Err(SAMPLER_UNKNOWN));
}

/// One file, keyed by the program's source identity, serves the create with
/// AGS on and off: each host's stage key is the entry's source under that
/// host's settings, and
/// the interface check holds against each host's translation (the AGS one
/// declares the driver-extension view as well). The standard flavour has the
/// first host only.
#[test]
fn one_replacement_resolves_with_ags_on_and_off() {
    use super::super::{
        make::derived_root::AMD_EXT_SPACE,
        stage::{stage_key::{source_key, stage_key}, translate::with_test_device},
    };
    let program = b"a console program with a replacement".as_slice();
    let ours = container(COMPUTE, 64, &[UAV], 0, &[]);
    let pack = || Table::decode(&table::pack(vec![(source_key(program, PixelForm::PLAIN), 8, ours.clone())]).unwrap()).unwrap();
    let ags_view: Row = (7, AMD_EXT_SPACE, 0);
    let hosts = [(false, vec![UAV, SRV]), (true, vec![UAV, SRV, ags_view])];
    for (ags, bindings) in hosts.into_iter().take(1 + usize::from(crate::gpu_build::AGS)) {
        let translated = stage(ShaderStage::Compute, container(COMPUTE, 64, &bindings, 0, &[]));
        // The create resolves under the same host facts its key was made with.
        let used = with_test_device((crate::gpu_build::AMD_VENDOR, ags, u32::MAX, false, false), || {
            pack().resolve_stage(&stage_key(program, PixelForm::PLAIN), translated)
        })
            .unwrap_or_else(|e| panic!("AGS {ags}: {e}"));
        assert_eq!(&*used.dxil, &ours[..], "AGS {ags}");
    }
}

/// A source with a second form gives it to a host with exact view starts
/// (RADV), whose translated stage has no view words, and the first to others.
#[test]
fn a_host_with_exact_view_starts_takes_the_second_form() {
    use super::translate::with_test_device;
    let words: Row = (3, 1, 255);
    let (first, second) = (container(COMPUTE, 64, &[UAV, words], 0, &[]), container(COMPUTE, 64, &[UAV], 0, &[]));
    let amd = crate::gpu_build::AMD_VENDOR;
    for (vendor, radv, form, translated) in [(0, false, &first, &first), (amd, false, &first, &first), (amd, true, &second, &second)] {
        let device = (vendor, false, 0, radv, false);
        let pack = |exact| Table::decode(&table::pack_forms(vec![(KEY, 8, Vec::new(), first.clone(), exact)]).unwrap()).unwrap();
        let translated = stage(ShaderStage::Compute, translated.clone());
        let used = with_test_device(device, || pack(Some(second.clone())).resolve(&KEY, translated.clone())).expect("fits");
        assert_eq!(&*used.dxil, &form[..], "{device:?}");
        // Without it, the view words are one binding too many on RADV.
        let one = with_test_device(device, || pack(None).resolve(&KEY, translated));
        assert_eq!(one.err(), radv.then_some(INTERFACE_MISMATCH), "{device:?}");
    }
}

/// A stage key that names no listed source is the translated stage, with
/// no source lookup: a key read back from disk has no source recorded.
#[test]
fn a_stage_key_of_no_listed_source_keeps_the_translation() {
    let table = one_table(8, container(COMPUTE, 64, &[UAV], 0, &[]));
    let translated = stage(ShaderStage::Compute, container(COMPUTE, 64, &[UAV], 0, &[]));
    let used = table.resolve_stage(&[0x5A; 32], translated.clone()).expect("not listed");
    assert_eq!(&*used.dxil, &*translated.dxil);
}

/// Each replacement binds what its program's stage binds as it is translated
/// now, under every host: a translator change that adds or drops a binding
/// stops the game at that create (`shader-replacement-interface-mismatch`),
/// so run this after one. No device is used.
///
/// The programs are title data: `ENGINEHOOK_CONTAINER_DIR` names a folder of
/// containers (any names; the replacement's is found by its source identity).
/// `cargo test -p enginehook-d3d12 --lib every_replacement_fits -- --ignored`
#[test]
#[ignore = "needs the title's shader containers"]
fn every_replacement_fits_the_present_translation() {
    let dir = std::env::var_os("ENGINEHOOK_CONTAINER_DIR").expect("ENGINEHOOK_CONTAINER_DIR: a folder of title containers"); // legacy-check: allow(an ignored test names its input folder, never in the product)
    let amd = crate::gpu_build::AMD_VENDOR;
    let hosts = [(0, false, 0, false, false), (amd, false, 0, false, false), (amd, false, 0, true, false), (amd, true, u32::MAX, false, false)];
    let replacements = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("replacements");
    let mut left: Vec<[u8; 32]> = table::sources(&replacements).unwrap().into_iter().map(|(_, key, _)| key).collect();
    let mut wrong = Vec::new();
    for file in std::fs::read_dir(dir).expect("the folder of containers").flatten() {
        if left.is_empty() {
            break;
        }
        let Ok(bytes) = std::fs::read(file.path()) else { continue };
        let key = super::stage_key::source_key(&bytes, PixelForm::PLAIN);
        if !left.contains(&key) {
            continue;
        }
        left.retain(|k| *k != key);
        for host in hosts {
            let card = translator::card(Some(host));
            let translated = translator::translate_for(card, &bytes, Form::Plain).expect("the program translates");
            // A table of its own: an entry keeps the verdict of its first check.
            let table = Table::decode(replace::table_bytes()).expect("the embedded table");
            // The form of the replacement is the host's too.
            if let Err(shape) = super::translate::with_test_device(host, || table.resolve(&key, translated)) {
                wrong.push(format!("{} host {host:?}: {shape}", hex(&key)));
            }
        }
    }
    assert!(left.is_empty(), "programs not in the folder: {:?}", left.iter().map(hex).collect::<Vec<_>>());
    assert!(wrong.is_empty(), "{wrong:#?}");
}

fn hex(key: &[u8; 32]) -> String {
    key.iter().map(|b| format!("{b:02x}")).collect()
}
