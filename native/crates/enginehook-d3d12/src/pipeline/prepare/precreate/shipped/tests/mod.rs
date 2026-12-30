//! The shipped list, without a device: its bytes, its making from the logs of a
//! cache folder, and the join into a player's.

use std::path::{Path, PathBuf};

use windows::Win32::Graphics::Direct3D12::*;

use super::super::list::{self, Compute, Element, Graphics, Mesh, MeshSource, Record, Root};
use super::*;
use crate::pipeline::make::mesh_stream::MeshState;
use crate::pipeline::stage::translate::{Device, with_test_device};
use crate::pipeline::variant::mesh_limit_param::tests::words;

mod format;
mod make;
mod take;

const TITLE: Title = [0x5A; 32];
/// What the cards of these tests answer.
const DEVICE: Device = (crate::gpu_build::VENDOR, crate::gpu_build::AGS, 0, false, false);

/// A root signature of ours, told apart by `n`.
fn root(n: u32) -> Root {
    let blob = words(&[n], D3D12_ROOT_SIGNATURE_FLAG_ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT);
    Root { key: xxhash_rust::xxh3::xxh3_128(&blob), node_mask: 0, blob }
}

fn compute(n: u8, root: &Root) -> Record {
    Record::Compute(Compute { name: u128::from(n) << 64, root: root.key, cs: [n; 32], node_mask: 0, flags: D3D12_PIPELINE_STATE_FLAG_NONE })
}

fn graphics(n: u8, root: &Root, semantic: &[u8], bias: i32) -> Record {
    let element = Element {
        name: semantic.to_vec(),
        semantic_index: 1,
        format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32G32B32_FLOAT,
        input_slot: 0,
        aligned_byte_offset: 12,
        input_slot_class: D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA,
        instance_data_step_rate: 0,
    };
    let state = MeshState::default();
    Record::Graphics(Box::new(Graphics {
        name: 77,
        root: root.key,
        vs: Some([n; 32]),
        ps: Some([n + 1; 32]),
        gs: None,
        rect_list: false,
        masked: false,
        mask_early: false,
        bounds: false,
        blend: state.blend,
        sample_mask: u32::MAX,
        rasterizer: D3D12_RASTERIZER_DESC { DepthBias: bias, ..state.rasterizer },
        depth: state.depth,
        input_layout: vec![element],
        strip_cut: D3D12_INDEX_BUFFER_STRIP_CUT_VALUE_DISABLED,
        topology: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
        num_render_targets: 1,
        rtv_formats: state.rtv_formats,
        dsv_format: state.dsv_format,
        sample_desc: windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        node_mask: 0,
        flags: D3D12_PIPELINE_STATE_FLAG_NONE,
    }))
}

fn mesh(n: u8, root: &Root, limit: bool) -> Record {
    let source = MeshSource { mesh: [n; 32], pixel: Some([n + 1; 32]), form: [false; 2], mask_early: false, limit };
    Record::Mesh(Box::new(Mesh { name: 78, root: root.key, ms: [n + 2; 32], ps: Some([n + 3; 32]), state: MeshState::default(), source: Some(source) }))
}

fn encoded(records: impl IntoIterator<Item = Record>) -> Vec<Vec<u8>> {
    let mut all: Vec<_> = records.into_iter().map(|record| list::encode(&record)).collect();
    all.sort();
    all
}

/// `record` as the file says it.
fn nameless(record: &Record) -> Record {
    match record.clone() {
        Record::Graphics(mut g) => {
            g.name = 0;
            Record::Graphics(g)
        }
        Record::Compute(c) => Record::Compute(Compute { name: 0, ..c }),
        Record::Mesh(mut m) => {
            m.name = 0;
            Record::Mesh(m)
        }
        root => root,
    }
}

fn contents(roots: &[&Root], entries: &[(Record, bool)]) -> Contents {
    Contents {
        title: TITLE,
        roots: roots.iter().map(|root| Record::Root((*root).clone())).collect(),
        entries: entries.iter().map(|(record, drawn)| Entry { record: nameless(record), drawn: *drawn }).collect(),
    }
}
