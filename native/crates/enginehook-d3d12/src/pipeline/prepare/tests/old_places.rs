//! A cache folder as an earlier version left it, without a device.

use enginehook_cache::pipeline_logs::Writer;

use super::*;

const LISTED: [&str; 4] = ["precreate.before-limit", "precreate.list", "variants-used", "variants-used-recipes"];

fn write(root: &Path, file: &str) {
    let path = root.join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, [7; 100]).unwrap();
}

#[test]
fn the_old_lists_are_offered_after_their_import_alone() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    assert_eq!(lists(root), Ok(Vec::new()), "a new player's folder");
    LISTED.iter().chain(&["cache.toml", "another-pc.pso-list"]).for_each(|name| write(root, &format!("pso-list/{name}")));
    assert_eq!(lists(root), Ok(Vec::new()));
    let (writer, _) = Writer::open(&stage_store::folder(root), None).unwrap();
    writer.mark(IMPORTED);
    writer.mark(TAKEN);
    drop(writer);
    let mut names: Vec<_> = lists(root).unwrap().into_iter().map(|(path, _)| path.file_name().unwrap().to_owned()).collect();
    names.sort();
    assert_eq!(names, LISTED);
}

#[test]
fn a_prepared_log_goes_with_its_driver_cache() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let folder = stage_store::folder(root);
    for name in ["prepared.a.0000000000000001.0a1b2c3d.log", "prepared.a.0000000000000001.ffffffff.log", "prepared.a.0000000000000001.none.log", "recipes.log", "used.log"] {
        write(&folder, name);
    }
    assert_eq!(prepared(root, "ffffffff"), Ok(vec![(folder.join("prepared.a.0000000000000001.0a1b2c3d.log"), 100)]));
}
