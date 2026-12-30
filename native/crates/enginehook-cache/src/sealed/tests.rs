use super::*;

// VINT, 2026-12-30. Status must never mutate a stale or damaged store.
#[test]
fn inspecting_an_invalid_mark_leaves_it_untouched() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("mark");
    write_sealed(&path, 7, b"ok").unwrap();
    assert_eq!(inspect_sealed(&path, 9).unwrap(), Sealed::Stale);
    assert_eq!(read_sealed(&path, 7).unwrap(), Sealed::Payload(b"ok".to_vec()));
    fs::write(&path, b"torn").unwrap();
    assert_eq!(inspect_sealed(&path, 7).unwrap(), Sealed::Corrupt);
    assert_eq!(fs::read(&path).unwrap(), b"torn");
}

#[test]
fn a_written_blob_reads_back_for_its_tag() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.bin");
    assert_eq!(read_sealed(&path, 7).unwrap(), Sealed::Missing);
    write_sealed(&path, 7, b"driver blob").unwrap();
    assert_eq!(read_sealed(&path, 7).unwrap(), Sealed::Payload(b"driver blob".to_vec()));
    // A rewrite replaces the whole blob.
    write_sealed(&path, 7, b"second").unwrap();
    assert_eq!(read_sealed(&path, 7).unwrap(), Sealed::Payload(b"second".to_vec()));
}

#[test]
fn the_tag_is_read_from_the_header_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.bin");
    assert_eq!(sealed_tag(&path).unwrap(), None);
    write_sealed(&path, 7, b"driver blob").unwrap();
    assert_eq!(sealed_tag(&path).unwrap(), Some(7));
    for bad in [&b"short"[..], &[0u8; 64]] {
        std::fs::write(&path, bad).unwrap();
        assert_eq!(sealed_tag(&path).unwrap(), None);
    }
    assert!(path.exists(), "nothing is removed");
}

#[test]
fn another_tag_is_stale_and_the_file_is_removed() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.bin");
    write_sealed(&path, 1, b"old driver").unwrap();
    assert_eq!(read_sealed(&path, 2).unwrap(), Sealed::Stale);
    assert!(!path.exists());
    assert_eq!(read_sealed(&path, 1).unwrap(), Sealed::Missing);
}

#[test]
fn every_damaged_byte_is_corrupt_and_never_served() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.bin");
    write_sealed(&path, 9, b"payload bytes").unwrap();
    let good = std::fs::read(&path).unwrap();
    for at in 0..good.len() {
        // The reserved word is not checked; every other byte is.
        if (12..16).contains(&at) {
            continue;
        }
        let mut bad = good.clone();
        bad[at] ^= 0x5A;
        std::fs::write(&path, &bad).unwrap();
        let got = read_sealed(&path, 9).unwrap();
        assert!(
            matches!(got, Sealed::Corrupt | Sealed::Stale),
            "byte {at}: a damaged blob must not be served, got {got:?}"
        );
        assert!(!path.exists(), "byte {at}: the damaged file is removed");
    }
}

#[test]
fn a_truncated_blob_is_corrupt() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.bin");
    write_sealed(&path, 3, &[1u8; 100]).unwrap();
    let good = std::fs::read(&path).unwrap();
    std::fs::write(&path, &good[..good.len() - 1]).unwrap();
    assert_eq!(read_sealed(&path, 3).unwrap(), Sealed::Corrupt);
    std::fs::write(&path, &good[..10]).unwrap();
    assert_eq!(read_sealed(&path, 3).unwrap(), Sealed::Corrupt);
}
