//! The sets of other builds, in temporary folders and without a device.

use enginehook_cache::set_store::{SetStore, Stored};
use enginehook_cache::{CACHE_IN_USE, CACHE_NO_CURRENT, Cache, Config, Identity, prepare_kind};

use super::*;

const NOW: &str = "aaaaaaaaaaaaaaaa0000000000000000";
const BEFORE: &str = "bbbbbbbbbbbbbbbb0000000000000000";

/// A run of the build whose set is `set`: one stage every build has, one of its
/// own, its mark and what the driver refused in its walk.
fn run(root: &Path, set: u128, walk_key: &str) -> [PathBuf; 2] {
    let folder = stage_store::folder(root);
    let store = SetStore::open(&folder, set).unwrap();
    for (key, bytes) in [([1; 16], vec![7; 9000]), ([2; 16], vec![set as u8; 5000])] {
        store.put(key, Stored { kind: 1, info: vec![5], bytes: bytes.into() });
    }
    store.finish("title").unwrap();
    let dir = prepare_kind(root, "pipelines", &library_identity()).unwrap();
    let mark = marks::Mark::of(&dir, "1002-744c-05061043-c8", 7, walk_key, "");
    mark.finish().unwrap();
    std::fs::write(mark.path().with_extension(marks::REFUSED), vec![2; 300]).unwrap();
    [sets::path_of(&folder, set), mark.path().to_owned()]
}

fn earlier(version: &str) -> Identity {
    super::super::disk::identity_of(version.into())
}

/// A run of a version that had a folder for each set.
fn earlier_run(root: &Path, version: &str) -> PathBuf {
    let shaders = prepare_kind(root, EARLIER, &earlier(version)).unwrap();
    std::fs::write(shaders.join("stages"), vec![1; 6000]).unwrap();
    shaders
}

#[test]
fn only_the_sets_of_other_builds_go() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    let gone = [vec![earlier_run(root, "one"), earlier_run(root, "two")], run(root, 1, BEFORE).to_vec()].concat();
    let own = run(root, 2, NOW);
    let kept = ["assets/store.data", "pieces/store.data", "pso-list/precreate.list", "pipelines.epoch"].map(|f| root.join(f));
    for file in &kept {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, b"kept").unwrap();
    }
    // The driver cache's generation, with its copy beside the folder.
    std::fs::remove_file(&kept[3]).unwrap();
    assert!(super::super::epoch::seed(&root.join("pipelines"), "0a1b2c3d"));
    let sets = sets_of(root, 2, NOW).unwrap();
    assert_eq!(sets.old, 3);
    assert!((17300..18300).contains(&sets.old_bytes), "the common stage is not old: {sets:?}");
    assert!((14300..15300).contains(&sets.current), "{sets:?}");
    assert_eq!(delete_of(root, 2, NOW).unwrap(), sets.old_bytes);
    assert!(own.iter().chain(&kept).all(|p| p.exists()) && gone.iter().all(|p| !p.exists()));
    assert_eq!(sets_of(root, 2, NOW).unwrap(), ShaderSets { old: 0, old_bytes: 0, ..sets });
    let store = SetStore::open(&stage_store::folder(root), 2).unwrap();
    assert!(store.finished("title") && store.get(&[1; 16]).unwrap().is_some());
}

#[test]
fn an_imported_list_goes_with_the_old_sets() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    run(root, 2, NOW);
    let list = root.join("pso-list").join("precreate.list");
    std::fs::create_dir_all(list.parent().unwrap()).unwrap();
    std::fs::write(&list, [1; 500]).unwrap();
    let before = sets_of(root, 2, NOW).unwrap();
    assert!((before.old, before.old_list, before.old_bytes) == (0, false, 0));
    let (writer, _) = enginehook_cache::pipeline_logs::Writer::open(&stage_store::folder(root), None).unwrap();
    writer.mark(super::super::precreate::stored::IMPORTED);
    writer.mark(super::super::used_before::TAKEN);
    drop(writer);
    let sets = sets_of(root, 2, NOW).unwrap();
    assert!((sets.old, sets.old_list, sets.old_bytes) == (0, true, 500));
    assert_eq!(delete_of(root, 2, NOW), Ok(500));
    assert!(!list.exists());
}

#[test]
fn nothing_goes_when_this_builds_set_is_not_there_or_the_store_is_open() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    let files = [vec![earlier_run(root, "one")], run(root, 1, BEFORE).to_vec(), run(root, 2, NOW).to_vec()].concat();
    assert_eq!(delete_of(root, 3, NOW), Err(CACHE_NO_CURRENT));
    let playing = SetStore::open(&stage_store::folder(root), 1).unwrap();
    assert_eq!(delete_of(root, 2, NOW), Err(CACHE_IN_USE));
    drop(playing);
    let playing = Cache::open(root, EARLIER, &earlier("one"), Config::default()).unwrap();
    assert_eq!(delete_of(root, 2, NOW), Err(CACHE_IN_USE), "an earlier version");
    drop(playing);
    assert!(files.iter().all(|p| p.exists()));
    let empty = root.join("not made");
    assert_eq!(delete_of(&empty, 2, NOW), Err(CACHE_NO_CURRENT));
    assert!(!empty.exists());
}

#[test]
fn the_device_is_written_down_per_flavour() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    assert_eq!(noted(root, "amd-ags"), Err(DEVICE_UNKNOWN));
    note(root, "amd-ags", (0x1002, true, 7, false, false)).unwrap();
    note(root, "standard", (0x1002, false, 0, true, true)).unwrap();
    note(root, "amd-ags", (0x1002, true, 3, false, false)).unwrap();
    assert_eq!(noted(root, "amd-ags"), Ok((0x1002, true, 3, false, false)));
    assert_eq!(noted(root, "standard"), Ok((0x1002, false, 0, true, true)));
    std::fs::write(root.join(FILE), b"damaged").unwrap();
    assert_eq!(noted(root, "standard"), Err(DEVICE_UNKNOWN));
}
