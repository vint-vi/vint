use super::*;
use crate::pipeline::NO_MESH_LIMIT_PARAM;
use crate::pipeline::variant::mesh_limit_param::tests::words;
use crate::pipeline::prepare::precreate::list::Compute;
use windows::Win32::Graphics::Direct3D12::{D3D12_PIPELINE_STATE_FLAG_NONE, D3D12_ROOT_SIGNATURE_FLAG_LOCAL_ROOT_SIGNATURE, D3D12_ROOT_SIGNATURE_FLAG_NONE};

fn root(blob: Vec<u8>) -> Root {
    Root { key: xxhash_rust::xxh3::xxh3_128(&blob), blob, node_mask: 0 }
}

fn compute(name: u128, root: u128) -> Record {
    Record::Compute(Compute { name, root, cs: [3; 32], node_mask: 0, flags: D3D12_PIPELINE_STATE_FLAG_NONE })
}

#[test]
fn an_older_list_is_put_on_this_builds_root_signatures() {
    let (open, local) = (
        root(words(&[4], D3D12_ROOT_SIGNATURE_FLAG_NONE)),
        root(words(&[4], D3D12_ROOT_SIGNATURE_FLAG_LOCAL_ROOT_SIGNATURE)),
    );
    let records = vec![compute(1, open.key), compute(2, local.key), Record::Root(open.clone()), Record::Root(local.clone())];
    let now = moved(records);
    let (blob, index) = append_mesh_limit_param(&open.blob).unwrap();
    assert_ne!(index, NO_MESH_LIMIT_PARAM);
    let own = xxhash_rust::xxh3::xxh3_128(&blob);
    let keys = |records: &[Record]| records.iter().map(|r| r.root().unwrap_or_else(|| r.name())).collect::<Vec<_>>();
    assert_eq!(keys(&now), [own, local.key, own, local.key]);
    assert_eq!(keys(&moved(now)), [own, local.key, own, local.key], "once");
}
