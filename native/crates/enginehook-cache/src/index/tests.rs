use super::*;
use crate::refusals::CACHE_INDEX_CORRUPT;

fn k(n: u32) -> Key {
    Key::new(n, u64::from(n) * 100, n + 1, 1).unwrap()
}

fn e(n: u32) -> Entry {
    Entry { pack: (n % 3) as u16, offset: u64::from(n) * 7, stored_len: n, raw_len: n * 2, kind: 4, checksum: u64::from(n) << 9 }
}

#[test]
fn round_trip_write_load_lookup() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("index.bin");
    let idx = Index::empty();
    for n in 0..1000 {
        idx.insert(k(n), e(n));
    }
    idx.write(&path).unwrap();
    let loaded = Index::load(&path).unwrap();
    assert_eq!(loaded.len(), 1000);
    for n in 0..1000 {
        assert_eq!(loaded.get(k(n)), Some(e(n)));
    }
    assert_eq!(loaded.get(k(5000)), None);
}

#[test]
fn missing_file_is_empty_and_garbage_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("index.bin");
    assert!(Index::load(&path).unwrap().is_empty());
    std::fs::write(&path, b"not an index at all, definitely").unwrap();
    assert_eq!(Index::load(&path).err(), Some(CACHE_INDEX_CORRUPT));
}

#[test]
fn flipped_byte_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("index.bin");
    let idx = Index::empty();
    idx.insert(k(1), e(1));
    idx.write(&path).unwrap();
    let mut bytes = std::fs::read(&path).unwrap();
    let last = bytes.len() - 10;
    bytes[last] ^= 1;
    std::fs::write(&path, bytes).unwrap();
    assert_eq!(Index::load(&path).err(), Some(CACHE_INDEX_CORRUPT));
}

#[test]
fn warm_and_first_use_maps_combine() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("index.bin");
    let idx = Index::empty();
    idx.insert(k(1), e(1));
    idx.write(&path).unwrap();
    let idx = Index::load(&path).unwrap();
    idx.insert(k(2), e(2));
    assert_eq!(idx.get(k(1)), Some(e(1)));
    assert_eq!(idx.get(k(2)), Some(e(2)));
    assert_eq!(idx.len(), 2);
}

#[test]
fn removal_and_rewrite_override_the_immutable_entry() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("index.bin");
    let idx = Index::empty();
    idx.insert(k(1), e(1));
    idx.insert(k(2), e(2));
    idx.write(&path).unwrap();
    let idx = Index::load(&path).unwrap();
    idx.remove(k(1));
    assert_eq!(idx.get(k(1)), None);
    assert_eq!(idx.get(k(2)), Some(e(2)));
    assert_eq!(idx.len(), 1, "a removal hides the warm entry");
    idx.remove(k(7));
    assert_eq!(idx.len(), 1, "removing an unknown key changes nothing");
    idx.insert(k(1), e(9));
    assert_eq!(idx.get(k(1)), Some(e(9)));
    assert_eq!(idx.len(), 2, "a rewrite replaces, it does not add");
    idx.write(&path).unwrap();
    let again = Index::load(&path).unwrap();
    assert_eq!(again.get(k(1)), Some(e(9)));
    assert_eq!(again.len(), 2);
}

#[test]
fn remove_if_keeps_an_entry_rewritten_after_the_read() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("index.bin");
    let idx = Index::empty();
    idx.insert(k(1), e(1));
    idx.write(&path).unwrap();
    let idx = Index::load(&path).unwrap();
    // A reader saw e(1); the writer has since stored e(2) for the same key.
    let seen = idx.get(k(1)).unwrap();
    idx.insert(k(1), e(2));
    assert!(!idx.remove_if(k(1), &seen));
    assert_eq!(idx.get(k(1)), Some(e(2)));
    // The entry still being the one read is removed (warm and fresh alike).
    assert!(idx.remove_if(k(1), &e(2)));
    assert_eq!(idx.get(k(1)), None);
    idx.insert(k(3), e(3));
    assert!(idx.remove_if(k(3), &e(3)));
    assert_eq!(idx.get(k(3)), None);
    assert!(!idx.remove_if(k(3), &e(3)), "nothing left to remove");
}
