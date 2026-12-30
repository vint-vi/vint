use super::*;

fn entry(pack: u16, offset: u64, raw: u32, stored: u32, sum: u64) -> Entry {
    Entry { pack, offset, stored_len: stored, raw_len: raw, kind: 1, checksum: sum }
}

#[test]
fn duplicates_group_by_length_and_checksum() {
    let es = [
        entry(0, 0, 100, 40, 7),
        entry(0, 40, 100, 40, 7),
        entry(1, 0, 100, 40, 7),
        entry(1, 40, 100, 40, 8),
        entry(1, 80, 100, 41, 7),
        // the same place twice is one stored copy, not a duplicate
        entry(1, 80, 100, 41, 7),
    ];
    assert_eq!(duplicates(es.into_iter()), (1, 2, 80));
}

#[test]
fn no_duplicates_in_distinct_entries() {
    let es = [entry(0, 0, 1, 1, 1), entry(0, 1, 1, 1, 2)];
    assert_eq!(duplicates(es.into_iter()), (0, 0, 0));
}

#[test]
fn sample_is_deterministic_and_proportional() {
    let k = |i: u64| Key::from_content({
        let mut b = [0u8; 16];
        b[..8].copy_from_slice(&i.to_le_bytes());
        b
    });
    assert_eq!(sampled(k(5), 2), sampled(k(5), 2));
    assert!((0..1000).all(|i| !sampled(k(i), 0)));
    assert!((0..1000).all(|i| sampled(k(i), 100)));
    let n = (0..20000).filter(|i| sampled(k(*i), 10)).count();
    assert!((1500..2500).contains(&n), "{n}");
}

/// A finished store of the current layout (`store.data` + `store.manifest`)
/// is read through the cache crate: units, stored bytes, duplicates and
/// orphans come from its manifest, and nothing in it changes.
#[test]
fn a_synthetic_store_is_cataloged_read_only() {
    use enginehook_cache::{AssetStore, Identity};
    let root = tempfile::tempdir().unwrap();
    let identity = Identity { image_hash: "img".into(), producer: "p".into(), producer_version: "1".into() };
    let key = |n: u8| Key::from_content([n; 16]);
    {
        let store = AssetStore::open_write(root.path(), "assets", &identity).unwrap();
        // Keys 1 and 2 hold identical payloads, key 3 another.
        store.put_wait(key(1), 1, 100, vec![7; 40]).unwrap();
        store.put_wait(key(2), 1, 100, vec![7; 40]).unwrap();
        store.put_wait(key(3), 1, 100, vec![9; 30]).unwrap();
        store.finish().unwrap();
    }
    let assets = root.path().join("assets");
    let before: Vec<_> = ["store.data", "store.manifest"].iter().map(|n| std::fs::read(assets.join(n)).unwrap()).collect();
    let title = tempfile::tempdir().unwrap();
    let opts = Options { threads: 2, percent: 0, dll_dir: PathBuf::new() };
    let out = scan(title.path(), &assets, &opts, &|_, _| {}).unwrap();
    assert!(out.rows.is_empty() && out.stores.is_empty(), "no .ttpf store in the title folder");
    let p = &out.probe;
    assert_eq!((p.index_units, p.index_stored), (3, 110));
    assert_eq!((p.orphan_units, p.orphan_stored), (3, 110), "no walked unit names them");
    assert_eq!((p.dup_groups, p.dup_extra_units, p.dup_saved_bytes), (1, 1, 40));
    let after: Vec<_> = ["store.data", "store.manifest"].iter().map(|n| std::fs::read(assets.join(n)).unwrap()).collect();
    assert_eq!(before, after);
    // The earlier layout is a named refusal, not a silent empty catalog.
    std::fs::write(assets.join("index.bin"), b"old").unwrap();
    assert_eq!(scan(title.path(), &assets, &opts, &|_, _| {}).err().map(|r| r.name()), Some(INDEX.name()));
}
