//! What each kind of the disk tier is kept under, without a device.

use super::*;

/// An earlier build's identity: a hash of the translator and root code.
const EARLIER: &str = "0f1e2d3c4b5a69788796a5b4c3d2e1f0";

fn earlier_folder(root: &Path, version: &str) -> PathBuf {
    let dir = prepare_kind(root, "pipelines", &identity_of(version.into())).unwrap();
    std::fs::write(dir.join("a.psolib"), b"library").unwrap();
    std::fs::write(dir.join("a.walked"), b"").unwrap();
    dir
}

#[test]
fn an_earlier_builds_folder_is_adopted_with_its_driver_cache_generation() {
    let root = tempfile::tempdir().unwrap();
    let dir = earlier_folder(root.path(), EARLIER);
    assert_eq!(library_dir(root.path()).unwrap(), dir);
    assert!(dir.join("a.psolib").exists(), "its files stay");
    let generation = super::super::epoch::begin(&dir, None).unwrap();
    assert_eq!(generation, &EARLIER[..8], "the driver cache keeps its name");
    // Later opens find the current identity.
    assert_eq!(library_dir(root.path()).unwrap(), dir);
    assert!(dir.join("a.psolib").exists());
}

#[test]
fn a_folder_of_another_format_stays_beside_and_is_not_used() {
    for version in ["psolib-0/name-1", "0f1e2d3c", "psolib-1/name-99"] {
        let root = tempfile::tempdir().unwrap();
        let dir = earlier_folder(root.path(), version);
        let own = library_dir(root.path()).unwrap();
        assert_ne!(own, dir, "{version}");
        assert!(dir.join("a.psolib").exists() && !own.join("a.psolib").exists(), "{version}");
        assert_eq!(super::super::epoch::read(&own).unwrap(), None, "{version}: no generation is carried over");
    }
    let mut foreign = identity_of(EARLIER.into());
    foreign.producer = "another".into();
    assert!(!earlier_library(&foreign));
}

#[test]
fn the_walk_key_names_the_translator_and_the_library_identity_does_not() {
    let stages = stage_identity().producer_version;
    assert!(earlier_library(&identity_of(stages.clone())), "the earlier form was such a hash");
    let library = library_identity().producer_version;
    assert_eq!(library, "psolib-1/name-1");
    let key = walk_key();
    assert_eq!(key.len(), 32);
    assert_ne!(key, stages, "the root derivation is part of it");
    assert_eq!(key, walk_key());
}

/// DXGI only: no device is made.
#[test]
fn the_adapters_are_told_apart_before_a_device() {
    let begun = std::time::Instant::now();
    let adapters = AdapterId::present().unwrap();
    println!("{} adapters in {:?}", adapters.len(), begun.elapsed());
    assert!(!adapters.is_empty());
    let root = tempfile::tempdir().unwrap();
    let other = || other_driver(root.path()).unwrap();
    assert!(other().is_empty(), "no file");
    let adapter = adapters[0];
    super::super::marks::note_driver(root.path(), &adapter.stem(), adapter.tag()).unwrap();
    assert!(other().is_empty(), "this driver's");
    let updated = AdapterId { driver: adapter.driver + 1, ..adapter };
    super::super::marks::note_driver(root.path(), &adapter.stem(), updated.tag()).unwrap();
    assert!(other().contains(&adapter), "another driver's");
}
