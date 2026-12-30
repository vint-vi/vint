//! The texture conversion stamp: its stores, version and image, and the
//! install check a play miss invalidates.

use super::*;

#[test]
fn an_earlier_stamp_names_its_stores_only_for_this_version_and_image() {
    let stores = [StoreId { relative: "a\\b.ttpf".into(), identity: 0x12 }, StoreId { relative: "c.ttpf".into(), identity: 0xff }];
    let text = stamp_text("img", &stores);
    assert_eq!(converted_before(&text, "img"), vec![0x12, 0xff]);
    assert!(converted_before(&text, "other").is_empty(), "another image clears the store");
    assert!(converted_before(&text.replace(CONVERTER_VERSION, "old"), "img").is_empty());
    assert!(converted_before(&text.replace(&format!(" {GROUPING}"), ""), "img").is_empty(), "another grouping walks again");
    assert!(converted_before("", "img").is_empty());
}

#[test]
fn the_install_check_needs_the_boot_stamp_on_disk() {
    let dir = std::env::temp_dir().join(format!("eh-stamp-{}", std::process::id()));
    std::fs::create_dir_all(dir.join(STORE_KIND)).unwrap();
    assert!(!stamp_matches(&dir, "s"));
    write(&dir, "s").unwrap();
    assert!(stamp_matches(&dir, "s"));
    write(&dir, &stamp_text("img", &[StoreId { relative: "a.ttpf".into(), identity: 7 }])).unwrap();
    invalidate(&dir);
    assert!(!stamp_matches(&dir, &stamp_text("img", &[StoreId { relative: "a.ttpf".into(), identity: 7 }])), "a miss makes the stamp stale");
    assert_eq!(previous(&dir, "img"), vec![7], "the stale stamp still spares the unchanged stores");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_matching_stamp_counts_only_beside_its_whole_store() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let open = || AssetStore::open_write(root, STORE_KIND, &crate::dstorage::texture_store::stored::identity()).unwrap();
    let put = |store: &AssetStore, n: u8| store.put_wait(enginehook_cache::Key::from_content([n; 16]), 1, 100, vec![n; 100]).unwrap();
    let text = stamp_text("img", &[StoreId { relative: "a.ttpf".into(), identity: 7 }]);
    let convert = || {
        let store = open();
        (1..4).for_each(|n| put(&store, n));
        store.finish().unwrap();
        drop(store);
        write(root, &text).unwrap();
    };
    convert();
    assert!(finished(root, &text) && !finished(root, "another"));
    assert_eq!(std::fs::read_dir(store_dir(root).unwrap()).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().ends_with("tmp")).count(), 0);
    // A conversion stopped after a checkpoint; what it holds is spared.
    let store = open();
    assert_eq!(spared(root, &store, &[7], false), Ok(&[7u64][..]));
    put(&store, 9);
    drop(store);
    assert!(stamp_matches(root, &text) && !finished(root, &text));
    let store = open();
    store.finish().unwrap();
    drop(store);
    assert!(finished(root, &text));
    // The payloads are gone: nothing is spared and the stamp goes, though not
    // for a dry run.
    std::fs::remove_file(store_dir(root).unwrap().join("store.data")).unwrap();
    assert!(!finished(root, &text));
    let store = open();
    assert_eq!(spared(root, &store, &[7], true), Ok(&[][..]));
    assert!(stamp_matches(root, &text));
    assert_eq!(spared(root, &store, &[7], false), Ok(&[][..]));
    assert!(!stamp_matches(root, &text));
    drop(store);
    // Records damaged behind a good header, and the copy too: play's open
    // finds it, and the next start converts.
    convert();
    for name in ["store.manifest", "store.manifest.copy"] {
        let path = store_dir(root).unwrap().join(name);
        let mut image = std::fs::read(&path).unwrap();
        image[100] ^= 0xFF;
        std::fs::write(&path, image).unwrap();
    }
    assert!(finished(root, &text));
    assert_eq!(open_store(root).err(), Some(CACHE_STORE_CORRUPT));
    assert!(!finished(root, &text) && !stamp_matches(root, &text));
}
