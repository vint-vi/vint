use super::*;

// VINT, 2026-12-30. Readiness follows the actual shader payloads.
#[test]
fn inspecting_packs_checks_the_records_without_repairing_them() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let id = BlobId::of(b"abc");
    let check = |len| covers(root, std::iter::once((id, len))).unwrap();
    assert!(!check(3));
    assert_eq!(std::fs::read_dir(root).unwrap().count(), 0);
    let store = Blobs::open(root).unwrap();
    store.put(id, b"abc").unwrap();
    store.flush().unwrap();
    drop(store);
    assert!(check(3));
    assert!(!check(4));
    let packs = root.join(FOLDER).join("packs");
    let pack = std::fs::read_dir(packs).unwrap().next().unwrap().unwrap().path();
    std::fs::write(&pack, b"cut").unwrap();
    assert!(!check(3));
    assert_eq!(std::fs::read(pack).unwrap(), b"cut");
}

#[test]
fn a_blob_is_stored_once_and_another_length_is_a_collision() {
    let dir = tempfile::tempdir().unwrap();
    let blobs = Blobs::open(dir.path()).unwrap();
    let id = BlobId::of(b"abc");
    assert!(!blobs.has(id, 3));
    blobs.put(id, b"abc").unwrap();
    blobs.flush().unwrap();
    assert!(blobs.has(id, 3) && !blobs.has(id, 4));
    blobs.put(id, b"abc").unwrap();
    assert_eq!(blobs.put(id, b"abcd"), Err(BLOB_COLLISION));
    let mut out = Vec::new();
    assert_eq!((blobs.read(id, &mut out), out.as_slice()), (Ok(Some(())), &b"abc"[..]));
    assert_eq!(blobs.read(BlobId::of(b"no"), &mut out), Ok(None));
    assert_eq!((blobs.len(), BlobId::from_key(id.key())), (1, id));
}

#[test]
fn a_pack_goes_only_when_a_third_of_it_is_dead() {
    let dir = tempfile::tempdir().unwrap();
    let fill = |blobs: &[(u8, usize)]| {
        let store = Blobs::open(dir.path()).unwrap();
        for &(n, len) in blobs {
            store.put(BlobId::of(&vec![n; len]), &vec![n; len]).unwrap();
        }
        store.flush().unwrap();
    };
    // With its frame each takes 24 bytes more.
    fill(&[(1, 876), (2, 76)]);
    fill(&[(3, 76), (4, 876)]);
    let id = |n, len| BlobId::of(&vec![n; len]);
    let live = HashSet::from([id(1, 876), id(3, 76)]);
    assert_eq!(collect(dir.path(), &live).unwrap(), 900);
    let store = Blobs::open(dir.path()).unwrap();
    let mut out = Vec::new();
    for (n, len, there) in [(1, 876, true), (2, 76, true), (3, 76, true), (4, 876, false)] {
        assert_eq!(store.read(id(n, len), &mut out).unwrap().is_some(), there, "{n}");
        assert!(!there || out == vec![n; len as usize]);
    }
    assert_eq!(collect(dir.path(), &live), Err(crate::refusals::CACHE_IN_USE));
}

/// Everything the PC that stopped may have left bad, but the bytes.
#[test]
fn the_packs_give_a_damaged_index_and_manifest_back() {
    let dir = tempfile::tempdir().unwrap();
    let blob = |n: u8| vec![n; 100 * usize::from(n)];
    // Two runs, so two packs and an index with its journal.
    for run in [1..5u8, 5..9] {
        let store = Blobs::open(dir.path()).unwrap();
        run.for_each(|n| store.put(BlobId::of(&blob(n)), &blob(n)).unwrap());
        store.flush().unwrap();
        store.0.index.write(&dir.path().join("blobs/index.bin")).unwrap();
    }
    let at = |file: &str| dir.path().join("blobs").join(file);
    let holds = |what: &str| {
        let store = Blobs::open(dir.path()).unwrap();
        let mut out = Vec::new();
        for n in 1..9 {
            assert_eq!(store.read(BlobId::of(&blob(n)), &mut out), Ok(Some(())), "{what}: {n}");
            assert_eq!(out, blob(n), "{what}");
        }
        assert_eq!(store.len(), 8, "{what}");
    };
    holds("whole");
    let index = std::fs::read(at("index.bin")).unwrap();
    for (what, bytes) in [("zeroed", vec![0; index.len()]), ("cut", index[..index.len() - 7].to_vec()), ("empty", Vec::new())] {
        std::fs::write(at("index.bin"), bytes).unwrap();
        holds(what);
    }
    for (what, bytes) in [("manifest zeroed", vec![0; 90]), ("manifest garbage", vec![0xFF; 90])] {
        std::fs::write(at("cache.toml"), bytes).unwrap();
        holds(what);
    }
    std::fs::remove_file(at("cache.toml")).unwrap();
    std::fs::write(at("index.bin"), [1; 50]).unwrap();
    holds("neither");
}

#[test]
fn a_walk_passes_over_what_is_not_whole() {
    let blob = |n: u8| vec![n; 1000 + usize::from(n)];
    let frame = |n: u8| framed(BlobId::of(&blob(n)), blob(n).len() as u32, &blob(n));
    let found = |bytes: &[u8]| {
        let mut found = Vec::new();
        walk(&mut io::Cursor::new(bytes), bytes.len() as u64, |at, id, stored| {
            assert_eq!(&bytes[at as usize..at as usize + stored.len()], stored);
            found.push((1..9).find(|n| BlobId::of(&blob(*n)) == id).unwrap());
        })
        .unwrap();
        found
    };
    let whole = [frame(1), frame(2), frame(3)].concat();
    assert_eq!(found(&whole), [1, 2, 3]);
    // Any byte of the second one, its frame's too.
    for at in (0..frame(2).len()).step_by(7).chain(0..FRAME) {
        let mut bad = whole.clone();
        bad[frame(1).len() + at] ^= 0x40;
        assert_eq!(found(&bad), [1, 3], "{at}");
    }
    // A tail cut anywhere, or of zeros only, or a tag alone.
    for cut in (0..frame(3).len()).step_by(11) {
        assert_eq!(found(&whole[..whole.len() - 1 - cut]), [1, 2]);
    }
    let long = [whole.clone(), vec![0; 3 << 20], TAG.to_vec(), vec![0xFF; 40], frame(4), TAG.to_vec()].concat();
    assert_eq!(found(&long), [1, 2, 3, 4]);
    // A tag over the border of two windows.
    for shift in 0..6 {
        let far = [vec![0; (1 << 20) - 2 + shift], frame(5)].concat();
        assert_eq!(found(&far), [5]);
    }
    assert!(found(&[]).is_empty() && found(&TAG).is_empty());
}

#[test]
fn a_folder_without_blobs_weighs_nothing() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(weigh(dir.path(), &HashSet::new()), Ok(Weight::default()));
    assert_eq!(collect(dir.path(), &HashSet::new()), Ok(0));
}
