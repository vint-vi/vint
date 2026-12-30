//! The driver cache's generation: what keeps it and what changes it, without
//! a device.

use super::*;

/// The pipelines' folder inside `root` (the second copy lies beside it).
fn folder(root: &tempfile::TempDir) -> PathBuf {
    let dir = root.path().join("pipelines");
    std::fs::create_dir(&dir).unwrap();
    std::fs::write(dir.join("a.psolib"), b"library").unwrap();
    std::fs::write(dir.join("a.walked"), b"key").unwrap();
    dir
}

#[test]
fn the_text_of_both_versions_is_read_and_a_malformed_one_is_none() {
    assert_eq!(decode(&encode("0123abcd")).as_deref(), Some("0123abcd"));
    assert_eq!(decode("aa664d87 299245 152070").as_deref(), Some("aa664d87"));
    for bad in ["", "0123abcd", "0123abcd 7", "0123abcd 7 x", "0123abcd 7 3 1", "0123abc 7 3", "0123abcg 7 3"] {
        assert_eq!(decode(bad), None, "{bad:?}");
    }
}

/// The owner's epoch, one store away from the earlier version's rebuild: the
/// generation and the marks stay, and the counts that called for it go.
#[test]
fn an_outgrown_count_of_the_earlier_version_starts_nothing_afresh() {
    let root = tempfile::tempdir().unwrap();
    let dir = folder(&root);
    write_sealed(&dir.join(FILE), TAG, b"aa664d87 400000 152070").unwrap();
    assert_eq!(begin(&dir, None).unwrap(), "aa664d87");
    assert!(dir.join("a.psolib").exists() && dir.join("a.walked").exists());
    assert_eq!(text(&dir.join(FILE)).unwrap().unwrap(), "aa664d87 0 0");
}

#[test]
fn a_damaged_epoch_or_a_cleared_folder_keeps_the_generation() {
    let root = tempfile::tempdir().unwrap();
    let dir = folder(&root);
    let first = begin(&dir, None).unwrap();
    std::fs::write(dir.join(FILE), b"damaged").unwrap();
    assert_eq!(begin(&dir, None).unwrap(), first);
    std::fs::remove_dir_all(&dir).unwrap();
    std::fs::create_dir(&dir).unwrap();
    assert_eq!(begin(&dir, None).unwrap(), first);
    // And the folder's own file covers a damaged copy.
    std::fs::write(copy_of(&dir), b"damaged").unwrap();
    assert_eq!(begin(&dir, None).unwrap(), first);
    assert_eq!(text(&copy_of(&dir)).unwrap().unwrap(), encode(&first));
}

#[test]
fn another_driver_and_the_user_start_a_new_generation() {
    let root = tempfile::tempdir().unwrap();
    let dir = folder(&root);
    let first = begin(&dir, None).unwrap();
    let second = begin(&dir, Some(Fresh::OtherDriver)).unwrap();
    assert_ne!(second, first);
    assert!(!dir.join("a.walked").exists(), "no mark stands over an empty cache");
    std::fs::write(dir.join("a.walked"), b"key").unwrap();
    std::fs::write(dir.join("cache.toml"), b"manifest").unwrap();
    let third = begin(&dir, Some(Fresh::Asked)).unwrap();
    assert_ne!(third, second);
    assert!(!dir.join("a.walked").exists());
    assert!(dir.join("cache.toml").exists() && dir.join("a.psolib").exists(), "only the marks go");
    assert_eq!(begin(&dir, None).unwrap(), third);
}

#[test]
fn an_earlier_identitys_generation_is_seeded_once() {
    let root = tempfile::tempdir().unwrap();
    let dir = folder(&root);
    assert!(seed(&dir, "89abcdef"));
    assert!(seed(&dir, "00000000"), "a recorded generation stays");
    assert_eq!(read(&dir).unwrap().as_deref(), Some("89abcdef"));
}
