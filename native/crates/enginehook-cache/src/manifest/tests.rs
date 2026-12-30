use super::*;

fn id(v: &str) -> Identity {
    Identity { image_hash: "abc".into(), producer: "converter".into(), producer_version: v.into() }
}

#[test]
fn another_identity_gets_its_own_folder() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    prepare_root(root, &id("1")).unwrap();
    let assets = prepare_kind(root, "assets", &id("1")).unwrap();
    let shaders = prepare_kind(root, "shaders", &id("1")).unwrap();
    std::fs::write(assets.join("keep.bin"), b"x").unwrap();
    std::fs::write(shaders.join("keep.bin"), b"y").unwrap();

    // Same identity: nothing is cleared.
    prepare_kind(root, "assets", &id("1")).unwrap();
    assert!(assets.join("keep.bin").exists());

    // New converter version: an empty folder beside, nothing removed.
    let next = prepare_kind(root, "assets", &id("2")).unwrap();
    assert_ne!(next, assets);
    assert!(next.join("cache.toml").exists() && !next.join("keep.bin").exists());
    assert!(assets.join("keep.bin").exists());
    assert!(assets.join("cache.toml").exists());
    assert!(shaders.join("keep.bin").exists());
}

#[test]
fn unknown_root_layout_is_refused_not_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    prepare_root(root, &id("1")).unwrap();
    let text = std::fs::read_to_string(root.join("cache.toml")).unwrap().replace("layout_version = 1", "layout_version = 99");
    std::fs::write(root.join("cache.toml"), text).unwrap();
    assert_eq!(prepare_root(root, &id("1")), Err(CACHE_LAYOUT_UNKNOWN));
}

#[test]
fn root_records_a_new_image() {
    let dir = tempfile::tempdir().unwrap();
    prepare_root(dir.path(), &id("1")).unwrap();
    prepare_root(dir.path(), &id("2")).unwrap();
    let text = std::fs::read_to_string(dir.path().join("cache.toml")).unwrap();
    assert!(text.contains("producer_version = \"2\""));
}

#[test]
fn unreadable_kind_manifest_clears_the_kind() {
    let dir = tempfile::tempdir().unwrap();
    let kind = prepare_kind(dir.path(), "assets", &id("1")).unwrap();
    std::fs::write(kind.join("cache.toml"), "garbage = [").unwrap();
    std::fs::write(kind.join("old.pak"), b"x").unwrap();
    prepare_kind(dir.path(), "assets", &id("1")).unwrap();
    assert!(!kind.join("old.pak").exists());
}

#[test]
fn adopt_rewrites_an_accepted_identity_and_keeps_the_data() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let kind = prepare_kind(root, "assets", &id("1")).unwrap();
    std::fs::write(kind.join("store.data"), b"payload").unwrap();
    let new = Identity { image_hash: String::new(), ..id("1") };
    let got = adopt_kind(root, "assets", &new, &|old| old.producer == "converter" && old.producer_version == "1").unwrap();
    assert_eq!(got, Adopted::From(id("1")));
    // The next open under the new identity keeps every file.
    prepare_kind(root, "assets", &new).unwrap();
    assert_eq!(std::fs::read(kind.join("store.data")).unwrap(), b"payload");
    assert_eq!(adopt_kind(root, "assets", &new, &|_| false).unwrap(), Adopted::Current);
}

#[test]
fn adopt_leaves_a_refused_identity_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let kind = prepare_kind(root, "assets", &id("1")).unwrap();
    std::fs::write(kind.join("store.data"), b"payload").unwrap();
    let got = adopt_kind(root, "assets", &id("2"), &|old| old.producer_version == "2").unwrap();
    assert_eq!(got, Adopted::Refused(id("1")));
    let text = std::fs::read_to_string(kind.join("cache.toml")).unwrap();
    assert!(text.contains("producer_version = \"1\""), "a refused manifest is not rewritten");
    assert!(kind.join("store.data").exists());
}

#[test]
fn adopt_of_a_missing_or_unreadable_kind_is_absent() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(adopt_kind(dir.path(), "assets", &id("1"), &|_| true).unwrap(), Adopted::Absent);
    let kind = prepare_kind(dir.path(), "assets", &id("1")).unwrap();
    std::fs::write(kind.join("cache.toml"), "garbage = [").unwrap();
    assert_eq!(adopt_kind(dir.path(), "assets", &id("2"), &|_| true).unwrap(), Adopted::Absent);
}

#[test]
fn adopt_never_shadows_the_identitys_own_folder() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    prepare_kind(root, "assets", &id("1")).unwrap();
    let own = prepare_kind(root, "assets", &id("2")).unwrap();
    assert_eq!(adopt_kind(root, "assets", &id("2"), &|_| true).unwrap(), Adopted::Current);
    assert_eq!(prepare_kind(root, "assets", &id("2")).unwrap(), own);
}
