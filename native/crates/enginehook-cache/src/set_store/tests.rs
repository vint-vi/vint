use super::*;
use crate::refusals::CACHE_NO_CURRENT;

fn stage(bytes: &[u8]) -> Stored {
    Stored { kind: 1, info: vec![7, 8], bytes: bytes.into() }
}

fn key(n: u8) -> RowKey {
    [n; 16]
}

fn packs(root: &Path) -> u64 {
    std::fs::read_dir(root.join("blobs/packs")).unwrap().map(|e| e.unwrap().metadata().unwrap().len()).sum()
}

#[test]
fn a_stage_is_answered_at_once_and_after_the_next_open() {
    let dir = tempfile::tempdir().unwrap();
    let refusal = Stored { kind: 3, info: b"name\0why".to_vec(), bytes: [].into() };
    let store = SetStore::open(dir.path(), 1).unwrap();
    store.put(key(1), stage(b"one"));
    store.put(key(2), refusal.clone());
    let holds = |store: &SetStore| {
        assert_eq!(store.get(&key(1)).unwrap(), Some(stage(b"one")));
        assert_eq!(store.get(&key(2)).unwrap().as_ref(), Some(&refusal));
        assert_eq!(store.get(&key(3)).unwrap(), None);
        assert_eq!((store.kind(&key(1)), store.kind(&key(2)), store.kind(&key(3))), (Some(1), Some(3), None));
        assert_eq!((store.blob(&key(1)), store.blob(&key(2))), (Some((BlobId::of(b"one"), 3)), None));
    };
    holds(&store);
    store.set_note("samplers", b"first");
    store.set_note("samplers", b"table");
    assert_eq!(store.note("samplers").as_deref(), Some(&b"table"[..]), "before it is written too");
    store.finish("stamp").unwrap();
    assert_eq!(store.shared.count.load(Ordering::Relaxed), 0, "nothing stays in memory");
    holds(&store);
    drop(store);
    let store = SetStore::open(dir.path(), 1).unwrap();
    holds(&store);
    assert!(store.finished("stamp") && !store.finished("other"));
    assert_eq!(store.note("samplers").as_deref(), Some(&b"table"[..]));
}

#[test]
fn two_sets_share_their_blobs_and_a_collected_one_leaves_the_other_whole() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let common = vec![5u8; 4000];
    for (set, own) in [(1, [1u8; 3000]), (2, [2u8; 3000])] {
        let store = SetStore::open(root, set).unwrap();
        store.put(key(1), stage(&common));
        store.put(key(2), stage(&common));
        store.put(key(3), stage(&own));
        store.finish("s").unwrap();
    }
    // Each blob has a frame of 24 bytes.
    assert_eq!(packs(root), 4024 + 3024 + 3024, "the common one is there once");

    let file = |set| std::fs::metadata(sets::path_of(root, set)).unwrap().len();
    let weight = sets::Weight { current: 7048 + file(2), old: 1, old_bytes: 3024 + file(1) };
    assert_eq!(sets::weigh(root, 2), Ok(weight));
    assert_eq!((sets::weigh(root, 3), sets::delete_others(root, 3)), (Err(CACHE_NO_CURRENT), Err(CACHE_NO_CURRENT)));
    let playing = SetStore::open(root, 1).unwrap();
    assert_eq!(sets::delete_others(root, 2), Err(CACHE_IN_USE));
    drop(playing);
    assert_eq!(sets::list(root).unwrap().len(), 2, "nothing went");
    assert_eq!(sets::delete_others(root, 2), Ok(weight.old_bytes));
    assert_eq!(sets::weigh(root, 2), Ok(sets::Weight { old: 0, old_bytes: 0, ..weight }));
    let store = SetStore::open(root, 2).unwrap();
    assert!(store.finished("s"));
    assert_eq!(store.get(&key(2)).unwrap(), Some(stage(&common)));
    assert_eq!(store.get(&key(3)).unwrap(), Some(stage(&[2; 3000])));
    // Its blob is made again when it is asked for again.
    drop(store);
    let store = SetStore::open(root, 1).unwrap();
    store.put(key(3), stage(&[1; 3000]));
    store.flush().unwrap();
    assert_eq!(store.get(&key(3)).unwrap(), Some(stage(&[1; 3000])));
}

/// What a PC that stopped can leave: the rows are there, a pack is not whole.
#[test]
fn a_stage_whose_blob_is_damaged_is_a_miss_and_can_be_put_again() {
    let dir = tempfile::tempdir().unwrap();
    let store = SetStore::open(dir.path(), 1).unwrap();
    store.put(key(1), stage(&[9; 500]));
    store.put(key(2), stage(&[8; 500]));
    store.finish("s").unwrap();
    drop(store);
    let pack = dir.path().join("blobs/packs/data-000.pak");
    let mut bytes = std::fs::read(&pack).unwrap();
    bytes[..524].fill(0);
    std::fs::write(&pack, bytes).unwrap();
    let store = SetStore::open(dir.path(), 1).unwrap();
    assert_eq!(store.get(&key(1)).unwrap(), None);
    assert_eq!(store.kind(&key(1)), None);
    assert_eq!(store.get(&key(2)).unwrap(), Some(stage(&[8; 500])));
    store.put(key(1), stage(&[9; 500]));
    store.flush().unwrap();
    drop(store);
    assert_eq!(SetStore::open(dir.path(), 1).unwrap().get(&key(1)).unwrap(), Some(stage(&[9; 500])));
}

#[test]
fn an_index_that_lost_its_journal_costs_no_stage() {
    let dir = tempfile::tempdir().unwrap();
    let store = SetStore::open(dir.path(), 1).unwrap();
    for n in 0..20 {
        store.put(key(n), stage(&[n; 700]));
    }
    store.finish("s").unwrap();
    drop(store);
    // Nothing says that these two are damaged: they are only not there.
    for file in ["index.bin", "index.journal"] {
        let _ = std::fs::remove_file(dir.path().join("blobs").join(file));
    }
    let store = SetStore::open(dir.path(), 1).unwrap();
    assert!(store.finished("s"));
    for n in 0..20 {
        assert_eq!(store.get(&key(n)).unwrap(), Some(stage(&[n; 700])));
    }
}

#[test]
fn rows_whose_blobs_never_reached_the_disk_are_made_again() {
    let dir = tempfile::tempdir().unwrap();
    let store = SetStore::open(dir.path(), 1).unwrap();
    store.put(key(1), stage(b"one"));
    store.finish("s").unwrap();
    drop(store);
    std::fs::remove_dir_all(dir.path().join("blobs")).unwrap();
    let store = SetStore::open(dir.path(), 1).unwrap();
    assert!(!store.finished("s") && store.is_empty());
}

#[test]
fn the_last_of_many_puts_of_a_key_holds() {
    let dir = tempfile::tempdir().unwrap();
    let store = SetStore::open(dir.path(), 1).unwrap();
    std::thread::scope(|scope| {
        for t in 0..4u8 {
            let store = &store;
            scope.spawn(move || {
                for n in 0..200u8 {
                    store.put_wait([t; 16], stage(&[t, n])).unwrap();
                    assert_eq!(store.get(&[t; 16]).unwrap(), Some(stage(&[t, n])));
                }
            });
        }
    });
    store.flush().unwrap();
    assert_eq!(store.len(), 4);
    drop(store);
    let store = SetStore::open(dir.path(), 1).unwrap();
    for t in 0..4 {
        assert_eq!(store.get(&[t; 16]).unwrap(), Some(stage(&[t, 199])));
    }
}

#[test]
fn one_process_has_the_store_and_a_flush_has_an_end() {
    let dir = tempfile::tempdir().unwrap();
    let store = SetStore::open(dir.path(), 1).unwrap();
    assert_eq!(SetStore::open(dir.path(), 2).err(), Some(CACHE_IN_USE));
    store.put(key(1), stage(b"one"));
    store.flush_until(Instant::now() + Duration::from_secs(60)).unwrap();
    store.put(key(2), stage(b"two"));
    assert_eq!(store.flush_until(Instant::now()), Err(CACHE_FLUSH_TIMEOUT));
    drop(store);
    assert_eq!(SetStore::open(dir.path(), 1).unwrap().len(), 2, "the end of the store writes the rest");
}
