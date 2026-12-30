use std::path::Path;
use std::sync::atomic::AtomicBool;

use super::*;
use crate::key::Key;
use crate::manifest::Identity;
use crate::store::{AssetStore, CHECKPOINT, DATA, MANIFEST, MANIFEST_COPY};

const COUNT: u32 = 400;

fn ident() -> Identity {
    Identity { image_hash: "img".into(), producer: "p".into(), producer_version: "1".into() }
}

fn key(n: u32) -> Key {
    Key::new(n, u64::from(n) * 64, 64, 1).unwrap()
}

fn old(n: u32) -> Vec<u8> {
    vec![n as u8; 700 + (n * 37 % 600) as usize]
}

fn new(n: u32) -> Vec<u8> {
    vec![!(n as u8); 500 + (n * 53 % 600) as usize]
}

/// The keys the new rule touches: superseded, or dropped.
fn superseded(n: u32) -> bool {
    n % 5 < 3
}

fn dropped(n: u32) -> bool {
    n % 5 == 3
}

/// A checkpoint about every 20 payloads.
fn pace(steps: Option<usize>) -> Pace {
    Pace { chunk: 3000, checkpoint: 16 << 10, worth: 4 << 10, range: 600, steps, capacity: None }
}

fn first_store(root: &Path) -> u64 {
    let s = AssetStore::open_write(root, "pieces", &ident()).unwrap();
    for n in 0..COUNT {
        s.put_wait(key(n), 1, 1, old(n)).unwrap();
    }
    s.finish().unwrap();
    len(root)
}

fn len(root: &Path) -> u64 {
    std::fs::metadata(root.join("pieces").join(DATA)).unwrap().len()
}

/// Converts what the rule touches and the store does not hold yet, ending
/// the writer at step `steps`; whether it came to its end.
fn convert(root: &Path, steps: Option<usize>) -> bool {
    let s = AssetStore::open_write_at(root, "pieces", &ident(), &|_| {}, pace(steps)).unwrap();
    let all = (|| {
        for n in 0..COUNT {
            match s.get(key(n)) {
                Some(e) if superseded(n) && e.kind == 1 => s.put_replace_wait(key(n), 2, 1, new(n))?,
                Some(_) if dropped(n) => s.drop_wait(key(n))?,
                _ => {}
            }
            if n % 16 == 0 {
                // The writer keeps up: its places do not depend on timing.
                std::thread::sleep(std::time::Duration::from_micros(200));
            }
        }
        s.finish()
    })();
    all.is_ok()
}

/// Every payload the store lists reads back as one of its two contents;
/// nothing the rule left alone is missing.
fn check_partial(root: &Path) {
    let s = AssetStore::open_write_at(root, "pieces", &ident(), &|_| {}, pace(None)).unwrap();
    let mut out = Vec::new();
    for n in 0..COUNT {
        match s.read_stored(key(n), &mut out).unwrap() {
            Some(e) => assert!(out == if e.kind == 1 { old(n) } else { new(n) }, "key {n}"),
            None => assert!(dropped(n), "key {n} is gone"),
        }
    }
}

fn check_done(root: &Path) {
    let s = AssetStore::open_read(root, "pieces", &ident()).unwrap();
    let mut out = Vec::new();
    for n in 0..COUNT {
        let found = s.read_stored(key(n), &mut out).unwrap();
        assert_eq!(found.is_none(), dropped(n), "key {n}");
        assert!(found.is_none() || out == if superseded(n) { new(n) } else { old(n) }, "key {n}");
    }
}

#[test]
fn new_payloads_take_the_place_of_the_dead_ones() {
    let dir = tempfile::tempdir().unwrap();
    let before = first_store(dir.path());
    let written: u64 = (0..COUNT).filter(|&n| superseded(n)).map(|n| new(n).len() as u64).sum();
    assert!(convert(dir.path(), None));
    let grown = len(dir.path()) - before;
    println!("{before} bytes, {written} written, grown by {grown}");
    assert!(grown < written / 2, "grown by {grown} of {written}");
    check_done(dir.path());
    let kind = dir.path().join("pieces");
    assert!(!kind.join(CHECKPOINT).exists());
    assert_eq!(std::fs::read(kind.join(MANIFEST)).unwrap(), std::fs::read(kind.join(MANIFEST_COPY)).unwrap());
    let c = AssetStore::compact(dir.path(), "pieces", &ident(), &Default::default(), &AtomicBool::new(false), &|_, _| {}).unwrap();
    assert!(c.ran);
    check_done(dir.path());
}

/// The writer dies before every step in turn, its last write torn. The next
/// open finds every payload, and the conversion ends as if nothing was.
#[test]
fn a_crash_before_any_step_loses_no_payload() {
    let mut steps = 0;
    let mut without_final = 0;
    loop {
        let dir = tempfile::tempdir().unwrap();
        first_store(dir.path());
        let kind = dir.path().join("pieces");
        let first = std::fs::read(kind.join(MANIFEST)).unwrap();
        let ended = convert(dir.path(), Some(steps));
        if !kind.join(MANIFEST).exists() {
            without_final += 1;
            if steps % 2 == 0 {
                // Its removal was lost with the power.
                std::fs::write(kind.join(MANIFEST), &first).unwrap();
            }
        }
        check_partial(dir.path());
        assert!(convert(dir.path(), None), "step {steps}");
        check_done(dir.path());
        if ended {
            break;
        }
        steps += 1;
    }
    println!("{steps} steps, {without_final} crashes without a final manifest");
    assert!(steps > 20 && without_final > 5);
}

/// Few dead bytes are left to the compaction: the final manifest stays.
#[test]
fn a_conversion_that_supersedes_little_only_appends() {
    let dir = tempfile::tempdir().unwrap();
    let before = first_store(dir.path());
    let lax = Pace { worth: u64::MAX, ..pace(None) };
    let s = AssetStore::open_write_at(dir.path(), "pieces", &ident(), &|_| {}, lax).unwrap();
    for n in 0..100 {
        s.put_replace_wait(key(n), 2, 1, new(n)).unwrap();
    }
    drop(s);
    let kind = dir.path().join("pieces");
    assert!(kind.join(MANIFEST).exists() && kind.join(CHECKPOINT).exists());
    assert_eq!(len(dir.path()), before + (0..100).map(|n| new(n).len() as u64).sum::<u64>());
}

#[test]
fn the_longest_range_comes_first_and_the_end_last() {
    let mut spot = Spot::new(1000);
    assert!(!spot.moves_on(0, 1 << 40), "the end holds anything");
    // Dead: 0..100, 150..450, 500..510, 900..1000.
    spot.set_ranges(vec![(450, 50), (100, 50), (510, 390)], 50);
    assert_eq!(spot.ranges, [(100, 0), (100, 900), (300, 150)]);
    assert!(!spot.moves_on(0, 301) && spot.moves_on(0, 300));
    spot.move_on(200);
    assert_eq!(spot.at, 150);
    spot.wrote(200);
    assert!(!spot.moves_on(60, 40) && spot.moves_on(60, 41));
    spot.move_on(101);
    assert_eq!(spot.at, 1000, "no range holds it");
    spot.wrote(101);
    assert!(spot.moves_on(0, 100));
    spot.move_on(100);
    assert_eq!((spot.at, spot.end), (900, 1101));
    spot.append_only();
    assert_eq!(spot.at, 1101);
}
