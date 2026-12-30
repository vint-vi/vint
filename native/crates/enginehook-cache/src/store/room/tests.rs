use std::io::Error;

use super::*;
use crate::key::Key;
use crate::manifest::Identity;
use crate::store::{CHECKPOINT, DATA, MANIFEST};

const GIB: u64 = 1 << 30;

fn ident() -> Identity {
    Identity { image_hash: "img".into(), producer: "p".into(), producer_version: "1".into() }
}

fn key(n: u32) -> Key {
    Key::new(n, u64::from(n) * 64, 64, 1).unwrap()
}

fn bytes(n: u32, rule: u8) -> Vec<u8> {
    vec![n as u8 ^ rule; 1000]
}

/// A volume that holds a data file of `capacity` bytes and the manifests.
fn pace(capacity: Option<u64>) -> Pace {
    let manifests = MANIFESTS * 400 * REC as u64;
    Pace { chunk: 3000, checkpoint: 16_000, worth: 4000, range: 600, steps: None, capacity: capacity.map(|c| c + manifests) }
}

/// Fills keys `0..count` under `rule`; every payload of another rule is
/// superseded.
fn fill(root: &Path, count: u32, rule: u8, capacity: Option<u64>) -> Result<(), Refusal> {
    let s = AssetStore::open_write_at(root, "pieces", &ident(), &|_| {}, pace(capacity)).unwrap();
    for n in 0..count {
        match s.get(key(n)) {
            Some(e) if e.kind == rule => {}
            Some(_) => s.put_replace_wait(key(n), rule, 1, bytes(n, rule))?,
            None => s.put_wait(key(n), rule, 1, bytes(n, rule))?,
        }
        if n % 8 == 0 {
            std::thread::sleep(std::time::Duration::from_micros(200));
        }
    }
    s.finish()
}

fn len(root: &Path) -> u64 {
    std::fs::metadata(root.join("pieces").join(DATA)).unwrap().len()
}

/// How many of the keys `0..count` have a payload of `rule`; each payload
/// reads back.
fn of_rule(root: &Path, count: u32, rule: u8) -> usize {
    let s = AssetStore::open_write(root, "pieces", &ident()).unwrap();
    let mut out = Vec::new();
    (0..count)
        .filter(|&n| match s.read_stored(key(n), &mut out).unwrap() {
            Some(e) => {
                assert_eq!(out, bytes(n, e.kind), "key {n}");
                e.kind == rule
            }
            None => false,
        })
        .count()
}

#[test]
fn a_first_conversion_stops_before_the_disk_is_full_and_goes_on_later() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(fill(dir.path(), 400, 1, Some(200_000)), Err(CACHE_DISK_FULL));
    // Half of the entries: a part of the manifests' room is the data's.
    assert!(len(dir.path()) <= 200_000 + MANIFESTS * 400 * REC as u64);
    assert!(dir.path().join("pieces").join(CHECKPOINT).exists());
    let kept = of_rule(dir.path(), 400, 1);
    assert_eq!(kept as u64 * 1000, len(dir.path()), "every byte written is recorded");
    assert!(kept > 180, "{kept}");
    // Still full: nothing is lost by trying.
    assert_eq!(fill(dir.path(), 400, 1, Some(200_000)), Err(CACHE_DISK_FULL));
    assert!(of_rule(dir.path(), 400, 1) >= kept);
    assert_eq!(fill(dir.path(), 400, 1, None), Ok(()));
    assert_eq!(of_rule(dir.path(), 400, 1), 400);
}

/// A session the full disk stopped is closed in order: the next start does
/// not read the whole store to check it.
#[test]
fn a_full_disk_leaves_no_mark_of_a_dead_session() {
    let dir = tempfile::tempdir().unwrap();
    let mark = dir.path().join("pieces").join("store.writing");
    assert_eq!(fill(dir.path(), 400, 1, Some(200_000)), Err(CACHE_DISK_FULL));
    assert!(!mark.exists(), "what the session wrote is synced and named or cut");
    let checks = std::sync::atomic::AtomicUsize::new(0);
    let on = |e: crate::store::Opening| {
        if matches!(e, crate::store::Opening::Recheck(_)) {
            checks.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    };
    drop(AssetStore::open_write_at(dir.path(), "pieces", &ident(), &on, pace(None)).unwrap());
    assert_eq!(checks.load(std::sync::atomic::Ordering::Relaxed), 0, "no check of the store");
    // A new rule on a full volume, with a final manifest there: the same.
    let dir = tempfile::tempdir().unwrap();
    let mark = dir.path().join("pieces").join("store.writing");
    fill(dir.path(), 400, 1, None).unwrap();
    assert_eq!(fill(dir.path(), 400, 2, Some(400_000)), Err(CACHE_DISK_FULL));
    assert!(!mark.exists());
    assert_eq!(of_rule(dir.path(), 400, 1), 400);
}

/// The volume has room for a part of the new payloads only: those that take
/// the place of the dead ones need no more.
#[test]
fn a_new_rule_fits_a_volume_almost_full() {
    let dir = tempfile::tempdir().unwrap();
    fill(dir.path(), 400, 1, None).unwrap();
    assert_eq!(fill(dir.path(), 400, 2, Some(430_000)), Ok(()));
    assert!(len(dir.path()) <= 430_000);
    assert_eq!(of_rule(dir.path(), 400, 2), 400);
}

#[test]
fn a_new_rule_without_any_room_leaves_the_store_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    fill(dir.path(), 400, 1, None).unwrap();
    assert_eq!(fill(dir.path(), 400, 2, Some(400_000)), Err(CACHE_DISK_FULL));
    assert_eq!(len(dir.path()), 400_000);
    assert!(dir.path().join("pieces").join(MANIFEST).exists());
    assert_eq!(of_rule(dir.path(), 400, 1), 400);
}

#[test]
fn a_full_disk_has_its_own_refusal() {
    // ERROR_DISK_FULL, ERROR_HANDLE_DISK_FULL, ERROR_ACCESS_DENIED.
    #[cfg(windows)]
    for (code, refused) in [(112, CACHE_DISK_FULL), (39, CACHE_DISK_FULL), (5, CACHE_IO)] {
        assert_eq!(refusal(&Error::from_raw_os_error(code)), refused, "{code}");
    }
}

#[test]
fn the_room_a_conversion_needs() {
    let manifests = MANIFESTS * 2_000_000 * REC as u64 + SPARE;
    let need = |new, freed| AssetStore::room_for(new * GIB, freed * GIB, 2_000_000) - manifests;
    assert_eq!(need(110, 0), 110 * GIB, "a first conversion needs all of it");
    assert_eq!(need(54, 65), 8 * GIB, "one that replaces as much needs a little");
    assert_eq!(need(3, 65), 3 * GIB);
    assert_eq!(need(54, 10), (54 - 9 + 4) * GIB);
    assert!(manifests < GIB / 2);
}
