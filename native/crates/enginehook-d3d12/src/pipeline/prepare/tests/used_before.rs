use enginehook_cache::write_sealed;

use super::super::precreate::list::{Mesh, MeshSource, Place};
use super::super::precreate::stored;
use crate::pipeline::stage::translate::with_test_device;
use super::*;
use crate::gpu_build::AMD_VENDOR;

/// A limited variant as the list keeps it: on its programs' source keys.
fn limited(n: u8) -> Record {
    let source = MeshSource { mesh: [n; 32], pixel: None, form: [false, false], mask_early: false, limit: true };
    Record::Mesh(Box::new(Mesh { name: 0, root: 9, ms: [n + 100; 32], ps: None, state: Default::default(), source: Some(source) }))
}

fn listed() -> List {
    let records: Vec<_> = (1..=4).map(limited).collect();
    list::host(List { places: vec![Place::default(); records.len()], records, ..List::default() })
}

fn key(n: u8) -> u128 {
    limited(n).id().key()
}

/// A start on a card that cuts (`cuts`) or not: the recipes its walk takes for used,
/// and those whose names were lost.
fn start(root: &Path, cuts: bool) -> (Vec<u128>, Vec<u128>) {
    with_test_device((AMD_VENDOR, true, u32::MAX, false, cuts), || {
        let (writer, mut opened) = Writer::open(&stage_store::folder(root), None).unwrap();
        let list = listed();
        let sorted = |keys: Vec<u128>| {
            let mut keys = keys;
            keys.sort_unstable();
            keys
        };
        let lost = take_over(root, &writer, &mut opened, &list);
        let used = variants::used_before(&variants::recipes_used(&opened.used), &list);
        let known = list.ids.iter().zip(&list.keys).filter(|(id, _)| used.contains(&id.key())).map(|(_, key)| *key);
        (sorted(known.collect()), sorted(lost.into_iter().collect()))
    })
}

fn id(n: u8, cuts: bool) -> u128 {
    with_test_device((AMD_VENDOR, true, u32::MAX, false, cuts), || listed().ids[usize::from(n) - 1].key())
}

#[test]
fn what_was_drawn_before_the_stage_keys_changed_counts_again() {
    assert_ne!(id(1, false), id(1, true));
    let dir = tempfile::tempdir().unwrap();
    let old = [id(1, false), id(2, true), 77].map(u128::to_le_bytes).concat();
    std::fs::create_dir_all(dir.path().join(LIST_KIND)).unwrap();
    write_sealed(&dir.path().join(LIST_KIND).join(OLD), OLD_TAG, &old).unwrap();
    let (writer, _) = Writer::open(&stage_store::folder(dir.path()), None).unwrap();
    (1..=4).for_each(|n| stored::keep(&writer, limited(n).id(), list::encode(&limited(n))));
    writer.used(id(3, true), Form::Limited as u8);
    drop(writer);

    let sorted = |mut keys: Vec<u128>| {
        keys.sort_unstable();
        keys
    };
    let all = sorted(vec![key(1), key(2), key(3)]);
    assert_eq!(start(dir.path(), true), (all.clone(), vec![key(1)]), "4 was never drawn");
    assert_eq!(start(dir.path(), true), (all.clone(), vec![]), "once");
    // The next change of the card's keys loses nothing.
    assert_eq!(start(dir.path(), false), (all, vec![]));
}
