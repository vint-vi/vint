use std::cell::RefCell;
use std::fs::OpenOptions;
use std::path::Path;

use super::*;
use crate::manifest::Identity;
use crate::refusals::CACHE_STORE_UNCHECKED;
use crate::store::{AssetStore, DATA, Opening, Pace};

fn ident() -> Identity {
    Identity { image_hash: "img".into(), producer: "p".into(), producer_version: "1".into() }
}

fn key(n: u32) -> Key {
    Key::new(n, u64::from(n) * 64, 64, 1).unwrap()
}

fn bytes(n: u32) -> Vec<u8> {
    vec![(n % 251) as u8 + 1; 100 + (n % 5) as usize]
}

fn fill(store: &AssetStore, range: std::ops::Range<u32>) {
    for n in range {
        store.put_wait(key(n), 2, 200, bytes(n)).unwrap();
    }
}

/// A finished store of 300 payloads.
fn finished(root: &Path) -> std::path::PathBuf {
    let s = AssetStore::open_write(root, "assets", &ident()).unwrap();
    fill(&s, 0..300);
    s.finish().unwrap();
    s.dir().to_path_buf()
}

/// Opens for writing and returns the store with what the check told.
fn open(root: &Path) -> (AssetStore, Vec<Recheck>) {
    let told = RefCell::new(Vec::new());
    let s = AssetStore::open_write_with(root, "assets", &ident(), &|e| {
        if let Opening::Recheck(e) = e {
            told.borrow_mut().push(e);
        }
    })
    .unwrap();
    (s, told.into_inner())
}

/// Writes zeros over payload `n` of the data file in `dir`.
fn damage(dir: &Path, n: u32) {
    use std::io::{Seek, SeekFrom, Write};
    let at: u64 = (0..n).map(|m| bytes(m).len() as u64).sum();
    let mut f = OpenOptions::new().write(true).open(dir.join(DATA)).unwrap();
    f.seek(SeekFrom::Start(at)).unwrap();
    f.write_all(&vec![0; bytes(n).len()]).unwrap();
}

#[test]
fn a_session_that_ends_leaves_no_mark_and_the_next_open_reads_nothing() {
    let root = tempfile::tempdir().unwrap();
    let dir = finished(root.path());
    assert!(!marked(&dir), "finish takes the mark away");
    // Damage without a mark is not looked for: the open stays one read.
    damage(&dir, 7);
    let (s, told) = open(root.path());
    assert_eq!((told, s.damaged(), s.len()), (vec![], 0, 300));
    // Closed in order after writing, without a finish: no mark either.
    fill(&s, 300..310);
    drop(s);
    assert!(!marked(&dir));
}

#[test]
fn the_mark_is_on_the_disk_before_the_first_write_and_stays_when_the_session_dies() {
    let root = tempfile::tempdir().unwrap();
    // The writer ends at its first step, the write of the first chunk.
    let pace = Pace { steps: Some(0), ..Pace::default() };
    let s = AssetStore::open_write_at(root.path(), "assets", &ident(), &|_| {}, pace).unwrap();
    let dir = s.dir().to_path_buf();
    assert!(!marked(&dir), "a session that wrote nothing has no mark");
    s.put_wait(key(0), 2, 200, bytes(0)).unwrap();
    assert!(s.finish().is_err());
    drop(s);
    assert!(marked(&dir), "the mark of the session that died stays");
}

#[test]
fn after_a_dead_session_every_payload_is_read_and_the_damaged_ones_leave_the_store() {
    let root = tempfile::tempdir().unwrap();
    let dir = finished(root.path());
    mark(&dir).unwrap();
    damage(&dir, 7);
    damage(&dir, 299);
    assert!(!AssetStore::finished(root.path(), "assets", &ident()), "the boot converts again");
    assert_eq!(AssetStore::open_read(root.path(), "assets", &ident()).err(), Some(CACHE_STORE_UNCHECKED));

    let total: u64 = (0..300).map(|n| bytes(n).len() as u64).sum();
    let (s, told) = open(root.path());
    assert_eq!(told.first(), Some(&Recheck::Begin { entries: 300, bytes: total }));
    assert!(matches!(told.last(), Some(Recheck::Done { entries: 300, bytes, damaged: 2, .. }) if *bytes == total));
    assert_eq!((s.damaged(), s.len()), (2, 298));
    assert!(!s.contains(key(7)) && !s.contains(key(299)) && s.contains(key(8)));
    // Closed without a final manifest: the manifest on the disk still names
    // the two, so the mark stays and the next open finds them again.
    drop(s);
    assert!(marked(&dir));
    let (s, _) = open(root.path());
    assert_eq!(s.damaged(), 2);

    // The conversion makes them again and finishes: the store is whole.
    s.put_wait(key(7), 2, 200, bytes(7)).unwrap();
    s.put_wait(key(299), 2, 200, bytes(299)).unwrap();
    s.finish().unwrap();
    drop(s);
    assert!(!marked(&dir));
    assert!(AssetStore::finished(root.path(), "assets", &ident()));
    let s = AssetStore::open_read(root.path(), "assets", &ident()).unwrap();
    let mut out = Vec::new();
    for n in 0..300 {
        s.read_stored(key(n), &mut out).unwrap().unwrap();
        assert_eq!(out, bytes(n));
    }
}

#[test]
fn a_dead_session_that_damaged_nothing_costs_one_check() {
    let root = tempfile::tempdir().unwrap();
    let dir = finished(root.path());
    mark(&dir).unwrap();
    let (s, told) = open(root.path());
    assert!(matches!(told.last(), Some(Recheck::Done { entries: 300, damaged: 0, .. })));
    assert_eq!((s.damaged(), s.len()), (0, 300));
    assert!(!marked(&dir), "the mark goes with the check");
    drop(s);
    assert!(AssetStore::finished(root.path(), "assets", &ident()));
    assert_eq!(open(root.path()).1, vec![]);
}
