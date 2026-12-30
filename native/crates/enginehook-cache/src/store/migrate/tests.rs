use std::cell::RefCell;
use std::path::Path;

use super::*;
use crate::manifest::{Identity, prepare_kind};
use crate::refusals::CACHE_PACK_MISSING;
use crate::store::{DATA, MANIFEST};

fn ident() -> Identity {
    Identity { image_hash: "img".into(), producer: "p".into(), producer_version: "1".into() }
}

fn key(n: u32) -> Key {
    Key::new(n, u64::from(n) * 64, 64, 1).unwrap()
}

fn payload(n: u32) -> Vec<u8> {
    vec![(n % 251) as u8; 50 + (n % 7) as usize * 13]
}

/// An old-layout folder: `index.bin` and two packs, with dead bytes between
/// payloads (a replaced entry's old bytes), as the old writer left them.
fn old_layout(root: &Path, units: u32) -> std::path::PathBuf {
    let dir = prepare_kind(root, "assets", &ident()).unwrap();
    std::fs::create_dir_all(dir.join("packs")).unwrap();
    let index = Index::empty();
    let mut packs = [Vec::new(), Vec::new()];
    for n in 0..units {
        let p = usize::from(n % 3 == 0);
        let bytes = payload(n);
        if n % 5 == 0 {
            packs[p].extend_from_slice(&[0xDD; 9]);
        }
        let entry = Entry { pack: p as u16, offset: packs[p].len() as u64, stored_len: bytes.len() as u32, raw_len: 4000 + n, kind: (n % 3) as u8, checksum: checksum(&bytes) };
        packs[p].extend_from_slice(&bytes);
        index.insert(key(n), entry);
    }
    index.write(&dir.join("index.bin")).unwrap();
    for (id, bytes) in packs.iter().enumerate() {
        std::fs::write(pack_path(&dir.join("packs"), id as u16), bytes).unwrap();
    }
    dir
}

fn check_read(root: &Path, units: u32) {
    let s = AssetStore::open_read(root, "assets", &ident()).unwrap();
    assert_eq!(s.len(), units as usize);
    let mut out = Vec::new();
    for n in 0..units {
        let e = s.read_stored(key(n), &mut out).unwrap().unwrap();
        assert_eq!((out.clone(), e.raw_len, e.kind), (payload(n), 4000 + n, (n % 3) as u8));
    }
}

#[test]
fn the_old_layout_is_copied_verbatim_then_removed_and_play_reads_it() {
    let root = tempfile::tempdir().unwrap();
    let dir = old_layout(root.path(), 400);
    let events = RefCell::new(Vec::new());
    {
        let s = AssetStore::open_write_with(root.path(), "assets", &ident(), &|e| {
            if let crate::Opening::Migrate(e) = e {
                events.borrow_mut().push(e);
            }
        })
        .unwrap();
        assert_eq!(s.len(), 400);
        assert!(!dir.join("index.bin").exists() && !dir.join("packs").exists(), "old files go after the manifest");
        assert!(dir.join(MANIFEST).exists() && dir.join(DATA).exists());
    }
    let events = events.into_inner();
    let total: u64 = (0..400).map(|n| payload(n).len() as u64).sum();
    assert!(matches!(events.first(), Some(Migrate::Begin { units: 400, bytes }) if *bytes == total));
    assert!(matches!(events.last(), Some(Migrate::Done { units: 400, bytes, .. }) if *bytes == total));
    check_read(root.path(), 400);
    assert_eq!(std::fs::metadata(dir.join(DATA)).unwrap().len(), total, "no dead bytes are carried over");
}

#[test]
fn a_migrated_store_skips_what_the_prewarm_finds_present() {
    let root = tempfile::tempdir().unwrap();
    old_layout(root.path(), 50);
    drop(AssetStore::open_write(root.path(), "assets", &ident()).unwrap());
    let s = AssetStore::open_write(root.path(), "assets", &ident()).unwrap();
    assert!((0..50).all(|n| s.contains(key(n))));
    assert_eq!(s.len(), 50);
}

#[test]
fn a_corrupt_payload_is_refused_by_name_and_the_old_files_stay() {
    let root = tempfile::tempdir().unwrap();
    let dir = old_layout(root.path(), 200);
    let pak = pack_path(&dir.join("packs"), 1);
    let mut bytes = std::fs::read(&pak).unwrap();
    let mid = bytes.len() / 2;
    bytes[mid] ^= 0xFF;
    std::fs::write(&pak, &bytes).unwrap();
    assert_eq!(AssetStore::open_write(root.path(), "assets", &ident()).err(), Some(CACHE_ENTRY_CORRUPT));
    assert!(dir.join("index.bin").exists() && dir.join("packs").exists());
    assert!(!dir.join(MANIFEST).exists(), "no final manifest from a refused migration");
    // Repaired, the migration restarts from what the checkpoint holds.
    bytes[mid] ^= 0xFF;
    std::fs::write(&pak, &bytes).unwrap();
    drop(AssetStore::open_write(root.path(), "assets", &ident()).unwrap());
    assert!(!dir.join("index.bin").exists());
    check_read(root.path(), 200);
}

#[test]
fn a_truncated_pack_and_a_missing_pack_are_refused_by_name() {
    let root = tempfile::tempdir().unwrap();
    let dir = old_layout(root.path(), 100);
    let pak = pack_path(&dir.join("packs"), 0);
    let bytes = std::fs::read(&pak).unwrap();
    std::fs::write(&pak, &bytes[..bytes.len() - 10]).unwrap();
    assert_eq!(AssetStore::open_write(root.path(), "assets", &ident()).err(), Some(CACHE_ENTRY_CORRUPT));
    std::fs::remove_file(&pak).unwrap();
    assert_eq!(AssetStore::open_write(root.path(), "assets", &ident()).err(), Some(CACHE_PACK_MISSING));
    assert!(dir.join("index.bin").exists());
}

#[test]
fn another_identity_is_left_alone_not_migrated() {
    let root = tempfile::tempdir().unwrap();
    let dir = old_layout(root.path(), 30);
    let other = Identity { image_hash: "other".into(), ..ident() };
    let s = AssetStore::open_write(root.path(), "assets", &other).unwrap();
    assert!(s.is_empty());
    assert!(dir.join("index.bin").exists() && dir.join("packs").exists());
}
