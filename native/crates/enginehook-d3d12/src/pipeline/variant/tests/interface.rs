//! Which pipelines and listed records are the interface's.

use super::*;
use crate::pipeline::prepare::precreate::list::{Graphics, Root};
use crate::pipeline::serialize_versioned_root_signature;

/// Where [`the_real_list`] reads its files (git-ignored).
const FOLDER: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../target/interface-list");

fn keys(vertices: &[StageKey]) -> Keys {
    vertices.iter().copied().collect()
}

fn record(vs: u8, masked: bool) -> Record {
    let desc = windows::Win32::Graphics::Direct3D12::D3D12_GRAPHICS_PIPELINE_STATE_DESC::default();
    let base = crate::pipeline::prepare::precreate::graphics_fields(vs.into(), 9, &desc, &Default::default()).unwrap();
    Record::Graphics(Box::new(Graphics { vs: Some([vs; 32]), masked, ..base }))
}

fn console(stage: ShaderStage, bytes: &[u8]) -> ShaderBytecode<'_> {
    ShaderBytecode { stage, bytes, container: ShaderContainer::Console }
}

#[test]
fn a_pipeline_is_the_interfaces_by_its_console_vertex_program() {
    let own = keys(&[crate::pipeline::stage::stage_key::stage_key(b"interface", crate::pipeline::PixelForm::PLAIN)]);
    let pixel = console(ShaderStage::Pixel, b"interface");
    assert!(draws_with(&own, &[console(ShaderStage::Vertex, b"interface"), pixel]));
    assert!(!draws_with(&own, &[console(ShaderStage::Vertex, b"scene"), pixel]));
    assert!(!draws_with(&own, &[pixel]), "no vertex program");
    let host = ShaderBytecode { container: ShaderContainer::HostDxil, ..console(ShaderStage::Vertex, b"interface") };
    assert!(!draws_with(&own, &[host]));
}

#[test]
fn only_the_interfaces_masked_records_leave_the_walk() {
    let root = Record::Root(Root { key: 1, blob: vec![0; 4], node_mask: 0 });
    let left = drop_masked(&keys(&[[7; 32]]), vec![root, record(7, false), record(7, true), record(8, false), record(8, true)]);
    let left: Vec<_> = left.iter().map(|r| matches!(r, Record::Graphics(g) if g.masked)).collect();
    assert_eq!(left, [false, false, false, true]);
}

#[test]
fn the_programs_are_read_once_per_title() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("cache");
    let two = || Some(vec![b"a".to_vec(), b"b".to_vec(), b"a".to_vec()]);
    let first = sources(&root, "title 1", two).unwrap();
    assert_eq!(first.len(), 2);
    assert_eq!(sources(&root, "title 1", || unreachable!("kept")).unwrap(), first);
    assert_eq!(sources(&root, "title 2", || Some(vec![b"c".to_vec()])).unwrap(), [crate::pipeline::stage::stage_key::source_key(b"c", crate::pipeline::PixelForm::PLAIN)]);
}

#[test]
fn a_title_without_interface_programs_stops_by_name() {
    let dir = tempfile::tempdir().unwrap();
    for none in [None, Some(Vec::new())] {
        let refusal = sources(dir.path(), "title", || none).unwrap_err();
        assert!(matches!(refusal, Error::Unsupported { shape: NOT_FOUND, .. }));
    }
}

/// The interface's programs of the title's own archive, against the list of a
/// played machine: every interface base is in 102 states and every masked one
/// the walk leaves out is one of theirs. Both are copied by hand into
/// [`FOLDER`]: `shaders.rpf`, and the pipeline list of a cache folder as
/// `pso-list/precreate.list`.
#[test]
#[ignore = "reads the title's archive and a real list"]
fn the_real_list() {
    let folder = Path::new(FOLDER);
    let archive = std::fs::read(folder.join("shaders.rpf")).expect("shaders.rpf in target/interface-list");
    let codes = effect_db::interface_vertices(&archive).expect("interface effects");
    let sources: Vec<StageKey> = codes.iter().map(|c| crate::pipeline::stage::stage_key::source_key(&root_blob::unpack(c).unwrap(), crate::pipeline::PixelForm::PLAIN)).collect();
    let vertices: Keys = sources.iter().map(crate::pipeline::stage::stage_key::host_key).collect();
    let records = crate::pipeline::prepare::precreate::listed_records(folder);
    let all = records.len();
    let bases = records.iter().filter(|r| owns(&vertices, r) && matches!(r, Record::Graphics(g) if !g.masked)).count();
    let left = drop_masked(&vertices, records);
    println!("{} interface vertex programs; {all} records, {bases} interface bases, {} masked left out", codes.len(), all - left.len());
    assert!(bases > 0 && all > left.len());
}

#[allow(dead_code, reason = "each user takes a part")]
#[path = "../../../../../enginehook-game/src/effect_db.rs"]
mod effect_db;
use crate::dxbc::{Container, FourCC};
#[allow(dead_code, reason = "each user takes a part")]
#[path = "../../../../examples/shared/root_blob.rs"]
mod root_blob;
