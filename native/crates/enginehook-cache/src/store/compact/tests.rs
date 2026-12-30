use std::sync::atomic::AtomicBool;

use super::*;
use crate::store::DATA;

#[path = "tests_random.rs"]
mod random;

fn ident() -> Identity {
    Identity { image_hash: "img".into(), producer: "p".into(), producer_version: "1".into() }
}

fn key(n: u32) -> Key {
    Key::new(n, u64::from(n) * 64, 64, 1).unwrap()
}

fn old_bytes(n: u32) -> Vec<u8> {
    vec![n as u8; 300 + (n % 7) as usize]
}

fn new_bytes(n: u32) -> Vec<u8> {
    vec![!(n as u8); 40 + (n % 3) as usize]
}

/// A finished store of 200 keys, then a second pass superseding every even
/// key (as a rule change does): the old payloads are dead bytes.
fn superseded_store(root: &Path) {
    {
        let s = AssetStore::open_write(root, "assets", &ident()).unwrap();
        for n in 0..200 {
            s.put_wait(key(n), 1, 900, old_bytes(n)).unwrap();
        }
        s.finish().unwrap();
    }
    let s = AssetStore::open_write(root, "assets", &ident()).unwrap();
    for n in (0..200).step_by(2) {
        s.put_replace_wait(key(n), 2, 900, new_bytes(n)).unwrap();
    }
    s.finish().unwrap();
}

fn expected(n: u32) -> (Vec<u8>, u8) {
    if n % 2 == 0 { (new_bytes(n), 2) } else { (old_bytes(n), 1) }
}

fn live_total() -> u64 {
    (0..200).map(|n| expected(n).0.len() as u64).sum()
}

fn dead_total() -> u64 {
    (0..200).step_by(2).map(|n| old_bytes(n).len() as u64).sum()
}

fn assert_all_live(root: &Path) -> AssetStore {
    let s = AssetStore::open_read(root, "assets", &ident()).unwrap();
    assert_eq!(s.len(), 200);
    let mut out = Vec::new();
    for n in 0..200 {
        let e = s.read_stored(key(n), &mut out).unwrap().unwrap();
        let (bytes, kind) = expected(n);
        assert_eq!((&out, e.kind, e.raw_len), (&bytes, kind, 900), "key {n}");
    }
    assert!(s.get(key(200)).is_none());
    s
}

fn data_files(root: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(root.join("assets"))
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| generation_in(n).is_some())
        .collect();
    names.sort();
    names
}

fn never() -> AtomicBool {
    AtomicBool::new(false)
}

#[test]
fn the_threshold_is_five_percent_or_one_gib() {
    let p = Compaction::default();
    assert!(!p.due(0, 100));
    assert!(!p.due(5, 100), "exactly 5% is not more than 5%");
    assert!(p.due(6, 100));
    assert!(p.due(1 << 30, u64::MAX / 2), "1 GiB is due however large the file");
    assert!(!p.due((1 << 30) - 1, 100 << 30));
    assert!(Dead::Unknown { data_len: 10 }.wants_pass(&p));
    assert!(!Dead::NoStore.wants_pass(&p));
    assert!(!Dead::Known { dead: 0, data_len: 10 }.wants_pass(&p));
}

#[test]
fn the_manifest_counts_dead_bytes_and_the_header_read_finds_them() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(AssetStore::dead(dir.path(), "assets", &ident()), Dead::NoStore);
    superseded_store(dir.path());
    let data_len = live_total() + dead_total();
    assert_eq!(AssetStore::dead(dir.path(), "assets", &ident()), Dead::Known { dead: dead_total(), data_len });
}

fn compact(root: &Path) -> Compacted {
    AssetStore::compact(root, "assets", &ident(), &Compaction::default(), &never(), &|_, _| {}).unwrap()
}

fn data_len(root: &Path) -> u64 {
    fs::metadata(root.join("assets").join(DATA)).unwrap().len()
}

/// The whole pass left the store as it should be: every payload, no more
/// dead bytes than `most`, the file as long as its manifest says.
fn assert_compacted(root: &Path, most: u64) {
    assert_all_live(root);
    let found = AssetStore::dead(root, "assets", &ident());
    assert!(!found.wants_pass(&Compaction::default()));
    let (Dead::Left { dead, data_len: len } | Dead::Known { dead, data_len: len }) = found else { panic!("{found:?}") };
    assert!(dead <= most, "{dead} bytes left");
    assert_eq!((data_len(root), len), (len, live_total() + dead));
    assert_eq!(data_files(root), [DATA]);
    let kind = root.join("assets");
    assert_eq!(fs::read(kind.join(MANIFEST)).unwrap(), fs::read(kind.join(MANIFEST_COPY)).unwrap());
}

/// Bytes the small payloads of [`superseded_store`] may leave in its holes.
const SLIVERS: u64 = 2000;

#[test]
fn compaction_keeps_every_live_entry_and_cuts_the_file() {
    let dir = tempfile::tempdir().unwrap();
    superseded_store(dir.path());
    let seen = std::sync::Mutex::new(Vec::new());
    let r = AssetStore::compact(dir.path(), "assets", &ident(), &Compaction::default(), &never(), &|d, t| seen.lock().unwrap().push((d, t))).unwrap();
    assert_eq!((r.dead, r.data_len, r.entries, r.ran, r.no_room), (dead_total(), live_total() + dead_total(), 200, true, None));
    assert!(r.moved <= r.dead, "no more is moved than is dead");
    assert!(seen.lock().unwrap().contains(&(r.moved, r.moved)));
    assert_eq!(r.reclaimed, r.data_len - data_len(dir.path()));
    assert_compacted(dir.path(), SLIVERS);
    // Nothing more to do: the header says so.
    assert!(!AssetStore::dead(dir.path(), "assets", &ident()).wants_pass(&Compaction { min_permille: 0, min_bytes: 1 }));
}

#[test]
fn a_compacted_store_takes_new_entries_and_compacts_again() {
    let dir = tempfile::tempdir().unwrap();
    superseded_store(dir.path());
    compact(dir.path());
    let before = data_len(dir.path());
    {
        let s = AssetStore::open_write(dir.path(), "assets", &ident()).unwrap();
        for n in (1..200).step_by(2) {
            s.put_replace_wait(key(n), 1, 900, old_bytes(n)).unwrap();
        }
        s.put_wait(key(500), 3, 7, vec![5; 70]).unwrap();
        s.finish().unwrap();
    }
    let grown = data_len(dir.path());
    assert!(grown > before);
    assert!(AssetStore::dead(dir.path(), "assets", &ident()).wants_pass(&Compaction::default()), "the mark went with the change");
    let r = compact(dir.path());
    assert!(r.ran && data_len(dir.path()) < grown);
    let s = AssetStore::open_read(dir.path(), "assets", &ident()).unwrap();
    let mut out = Vec::new();
    assert_eq!(s.read_stored(key(500), &mut out).unwrap().map(|e| e.kind), Some(3));
    assert_eq!(out, vec![5; 70]);
    assert_eq!(s.len(), 201);
    for n in 0..200 {
        s.read_stored(key(n), &mut out).unwrap().unwrap();
        assert_eq!(out, expected(n).0);
    }
}

#[test]
fn a_store_below_the_threshold_is_left_as_it_is() {
    let dir = tempfile::tempdir().unwrap();
    superseded_store(dir.path());
    let manifest = fs::read(dir.path().join("assets").join(MANIFEST)).unwrap();
    let lax = Compaction { min_permille: 1000, min_bytes: u64::MAX };
    let r = AssetStore::compact(dir.path(), "assets", &ident(), &lax, &never(), &|_, _| {}).unwrap();
    assert!(!r.ran && r.dead == dead_total());
    assert_eq!(fs::read(dir.path().join("assets").join(MANIFEST)).unwrap(), manifest);
    assert_eq!(data_files(dir.path()), [DATA]);
}

/// A manifest as written before the count existed: flag bit 1 and the
/// dead/generation words clear.
fn strip_count(path: &Path) {
    let mut b = fs::read(path).unwrap();
    let flags = u32::from_le_bytes(b[12..16].try_into().unwrap()) & !2;
    b[12..16].copy_from_slice(&flags.to_le_bytes());
    b[40..56].fill(0);
    let head = crate::checksum::checksum(&b[..56]);
    b[56..64].copy_from_slice(&head.to_le_bytes());
    fs::write(path, b).unwrap();
}

#[test]
fn a_manifest_without_the_count_is_counted_once_and_compacted() {
    let dir = tempfile::tempdir().unwrap();
    superseded_store(dir.path());
    strip_count(&dir.path().join("assets").join(MANIFEST));
    let data_len = live_total() + dead_total();
    assert_eq!(AssetStore::dead(dir.path(), "assets", &ident()), Dead::Unknown { data_len });
    assert_all_live(dir.path());
    // Not due: the pass records the count and copies nothing.
    let lax = Compaction { min_permille: 1000, min_bytes: u64::MAX };
    let r = AssetStore::compact(dir.path(), "assets", &ident(), &lax, &never(), &|_, _| {}).unwrap();
    assert!(!r.ran && r.dead == dead_total());
    assert_eq!(AssetStore::dead(dir.path(), "assets", &ident()), Dead::Known { dead: dead_total(), data_len });
    // Due: compacted from the computed count.
    strip_count(&dir.path().join("assets").join(MANIFEST));
    let r = AssetStore::compact(dir.path(), "assets", &ident(), &Compaction::default(), &never(), &|_, _| {}).unwrap();
    assert!(r.ran && r.reclaimed > dead_total() - SLIVERS);
    assert_all_live(dir.path());
}

/// Where a pass may end, in its order.
const STEPS: [Fail; 6] = [Fail::Moving(0), Fail::Moving(1), Fail::BeforeSync, Fail::BeforeCommit, Fail::BeforeCut, Fail::AfterCut];

#[test]
fn a_crash_after_any_step_leaves_a_valid_store() {
    for step in STEPS {
        for writer in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            superseded_store(dir.path());
            let r = compact_at(dir.path(), "assets", &ident(), &Compaction::default(), &never(), &|_, _| {}, step);
            // One small store is one read: the second stop is never reached.
            assert_eq!(r.is_err(), step != Fail::Moving(1), "{step:?}");
            let full = live_total() + dead_total();
            let committed = matches!(step, Fail::Moving(1) | Fail::BeforeCut | Fail::AfterCut);
            assert_eq!(data_len(dir.path()) < full, matches!(step, Fail::Moving(1) | Fail::AfterCut), "{step:?}");
            if writer {
                // The writer goes on from it too, and cuts what was left.
                let s = AssetStore::open_write(dir.path(), "assets", &ident()).unwrap();
                assert_eq!(s.len(), 200);
                s.finish().unwrap();
            }
            assert_all_live(dir.path());
            assert_eq!(data_len(dir.path()) < full, committed, "{step:?}: the open cut the end");
            compact(dir.path());
            assert_compacted(dir.path(), SLIVERS);
        }
    }
}

/// The bytes of the dead ranges are nobody's before the commit: any value a
/// torn write leaves there changes nothing.
#[test]
fn torn_bytes_in_the_dead_ranges_change_nothing() {
    let dir = tempfile::tempdir().unwrap();
    superseded_store(dir.path());
    let kind = dir.path().join("assets");
    let table = load(&kind.join(MANIFEST)).unwrap().unwrap();
    let mut entries: Vec<_> = table.iter().collect();
    entries.sort_unstable_by_key(|(_, e)| e.offset);
    let file = open_to_write(&kind.join(DATA)).unwrap();
    let mut at = 0;
    for e in extents(&entries) {
        write_all_at(&file, &vec![0xEE; (e.offset - at) as usize], at).unwrap();
        at = e.end();
    }
    drop(file);
    assert_all_live(dir.path());
}

#[test]
fn a_cut_that_fails_is_made_by_the_next_open() {
    let dir = tempfile::tempdir().unwrap();
    superseded_store(dir.path());
    let r = compact_at(dir.path(), "assets", &ident(), &Compaction::default(), &never(), &|_, _| {}, Fail::Cut).unwrap();
    assert!(r.ran && r.reclaimed == 0);
    assert_eq!(data_len(dir.path()), live_total() + dead_total());
    assert_eq!(AssetStore::open_inspect(&dir.path().join("assets")).unwrap().len(), 200, "an inspection reads it as it is");
    assert_eq!(data_len(dir.path()), live_total() + dead_total());
    assert_compacted(dir.path(), SLIVERS);
}

#[test]
fn a_cancel_leaves_a_valid_store() {
    let dir = tempfile::tempdir().unwrap();
    superseded_store(dir.path());
    let manifest = fs::read(dir.path().join("assets").join(MANIFEST)).unwrap();
    let r = AssetStore::compact(dir.path(), "assets", &ident(), &Compaction::default(), &AtomicBool::new(true), &|_, _| {});
    assert_eq!(r, Err(CACHE_COMPACT_CANCELLED));
    assert_eq!(fs::read(dir.path().join("assets").join(MANIFEST)).unwrap(), manifest);
    assert_all_live(dir.path());
    compact(dir.path());
    assert_compacted(dir.path(), SLIVERS);
}

/// The data file an earlier program's compaction wrote, or left beside.
#[test]
fn another_generations_file_is_removed_and_a_later_one_kept() {
    let dir = tempfile::tempdir().unwrap();
    superseded_store(dir.path());
    let kind = dir.path().join("assets");
    fs::write(kind.join("store-1.data"), b"half a copy").unwrap();
    assert_all_live(dir.path());
    assert_eq!(data_files(dir.path()), [DATA]);
    let table = load(&kind.join(MANIFEST)).unwrap().unwrap();
    write_final(&kind, &Table::encode(&table, &mut Vec::new(), table.data_len(), true, 1)).unwrap();
    fs::rename(kind.join(DATA), kind.join("store-1.data")).unwrap();
    assert!(compact(dir.path()).ran);
    assert_eq!(data_files(dir.path()), ["store-1.data"]);
    assert_all_live(dir.path());
}

/// A checkpoint older than the final manifest names bytes the pass takes.
#[test]
fn a_stale_checkpoint_does_not_survive_the_pass() {
    let dir = tempfile::tempdir().unwrap();
    superseded_store(dir.path());
    let kind = dir.path().join("assets");
    let mut stale = fs::read(kind.join(MANIFEST)).unwrap();
    stale[12] &= !1;
    let head = crate::checksum::checksum(&stale[..56]);
    stale[56..64].copy_from_slice(&head.to_le_bytes());
    fs::write(kind.join(CHECKPOINT), stale).unwrap();
    assert!(compact(dir.path()).ran);
    assert!(!kind.join(CHECKPOINT).exists());
    let s = AssetStore::open_write(dir.path(), "assets", &ident()).unwrap();
    assert_eq!(s.len(), 200);
    drop(s);
    assert_compacted(dir.path(), SLIVERS);
}

#[test]
fn an_unfinished_conversion_is_not_compacted() {
    let dir = tempfile::tempdir().unwrap();
    superseded_store(dir.path());
    {
        // Dropped without finish: a checkpoint holding more than the manifest.
        let s = AssetStore::open_write(dir.path(), "assets", &ident()).unwrap();
        s.put_wait(key(700), 1, 1, vec![1; 50]).unwrap();
    }
    assert!(dir.path().join("assets").join(CHECKPOINT).exists());
    let r = AssetStore::compact(dir.path(), "assets", &ident(), &Compaction::default(), &never(), &|_, _| {}).unwrap();
    assert!(!r.ran);
    assert_eq!(data_files(dir.path()), [DATA]);
    // The conversion resumes from its checkpoint, finishes, then compacts.
    {
        let s = AssetStore::open_write(dir.path(), "assets", &ident()).unwrap();
        assert!(s.contains(key(700)));
        s.finish().unwrap();
    }
    let r = AssetStore::compact(dir.path(), "assets", &ident(), &Compaction::default(), &never(), &|_, _| {}).unwrap();
    assert!(r.ran);
    assert_eq!(AssetStore::open_read(dir.path(), "assets", &ident()).unwrap().len(), 201);
}

/// A store of `count` payloads of `len(n)` bytes; then those `dead` picks are
/// dropped and the final manifest written.
fn dropped_store(root: &Path, count: u32, len: impl Fn(u32) -> usize, dead: impl Fn(u32) -> bool) {
    let s = AssetStore::open_write(root, "assets", &ident()).unwrap();
    for n in 0..count {
        s.put_wait(key(n), 1, 1, vec![n as u8 ^ 0x5a; len(n)]).unwrap();
    }
    s.finish().unwrap();
    drop(s);
    let s = AssetStore::open_write(root, "assets", &ident()).unwrap();
    for n in (0..count).filter(|&n| dead(n)) {
        s.drop_wait(key(n)).unwrap();
    }
    s.finish().unwrap();
}

fn assert_dropped(root: &Path, count: u32, len: impl Fn(u32) -> usize, dead: impl Fn(u32) -> bool) {
    let s = AssetStore::open_read(root, "assets", &ident()).unwrap();
    let mut out = Vec::new();
    for n in 0..count {
        assert_eq!(s.read_stored(key(n), &mut out).unwrap().is_some(), !dead(n), "key {n}");
        assert!(dead(n) || out == vec![n as u8 ^ 0x5a; len(n)], "key {n}");
    }
}

#[test]
fn large_payloads_and_wide_gaps_move_across_reads() {
    let dir = tempfile::tempdir().unwrap();
    let (len, dead) = (|n: u32| (3 << 20) - n as usize, |n: u32| n % 3 == 0);
    dropped_store(dir.path(), 24, len, dead);
    let r = compact(dir.path());
    assert!(r.ran && r.reclaimed > 23 << 20, "{r:?}");
    assert_dropped(dir.path(), 24, len, dead);
}

/// The last payload fits no dead range: a first round makes the room, a
/// second one moves it. Every step of both may be the last.
#[test]
fn a_payload_larger_than_any_hole_moves_in_the_next_round() {
    let (len, dead) = (|n: u32| if n == 99 { 40_000 } else { 1000 }, |n: u32| n < 98 && n % 2 == 0);
    let make = |root: &Path| {
        let count = 100;
        dropped_store(root, count, len, dead);
        assert_eq!(data_len(root), 139_000);
    };
    let dir = tempfile::tempdir().unwrap();
    make(dir.path());
    let r = compact(dir.path());
    assert_eq!((r.reclaimed, data_len(dir.path())), (49_000, 90_000));
    assert_dropped(dir.path(), 100, len, dead);
    for step in STEPS {
        let dir = tempfile::tempdir().unwrap();
        make(dir.path());
        let _ = compact_at(dir.path(), "assets", &ident(), &Compaction::default(), &never(), &|_, _| {}, step);
        assert_dropped(dir.path(), 100, len, dead);
        // From here the pass meets its own second round, or starts again.
        let _ = compact_at(dir.path(), "assets", &ident(), &Compaction::default(), &never(), &|_, _| {}, step);
        assert_dropped(dir.path(), 100, len, dead);
        compact(dir.path());
        assert_eq!(data_len(dir.path()), 90_000, "{step:?}");
        assert_dropped(dir.path(), 100, len, dead);
    }
}

/// Holes a little smaller than every payload stay: the pass moves nothing,
/// says so once, and is not asked again.
#[test]
fn holes_that_fit_no_payload_stay_and_ask_no_pass() {
    let dir = tempfile::tempdir().unwrap();
    let (len, dead) = (|n: u32| 1000 - usize::from(n % 2 == 0), |n: u32| n % 2 == 0);
    dropped_store(dir.path(), 100, len, dead);
    let r = compact(dir.path());
    assert!(!r.ran && r.reclaimed == 0);
    assert_eq!(AssetStore::dead(dir.path(), "assets", &ident()), Dead::Left { dead: 50 * 999, data_len: data_len(dir.path()) });
    assert_dropped(dir.path(), 100, len, dead);
}

#[test]
fn a_store_all_dead_is_cut_to_nothing() {
    let dir = tempfile::tempdir().unwrap();
    dropped_store(dir.path(), 50, |_| 1000, |_| true);
    let r = compact(dir.path());
    assert_eq!((r.ran, r.moved, r.reclaimed, data_len(dir.path())), (true, 0, 50_000, 0));
    assert_dropped(dir.path(), 50, |_| 1000, |_| true);
}

#[test]
fn a_store_without_dead_bytes_is_left_as_it_is() {
    let dir = tempfile::tempdir().unwrap();
    dropped_store(dir.path(), 50, |_| 1000, |_| false);
    let any = Compaction { min_permille: 0, min_bytes: 0 };
    let r = AssetStore::compact(dir.path(), "assets", &ident(), &any, &never(), &|_, _| {}).unwrap();
    assert_eq!((r.ran, r.dead, data_len(dir.path())), (false, 0, 50_000));
    assert_dropped(dir.path(), 50, |_| 1000, |_| false);
}

/// Two keys on one payload, and one inside another: the bytes move once and
/// every key follows them.
#[test]
fn keys_that_share_bytes_move_with_them() {
    let dir = tempfile::tempdir().unwrap();
    dropped_store(dir.path(), 60, |_| 1000, |n| n < 30);
    let kind = dir.path().join("assets");
    let table = load(&kind.join(MANIFEST)).unwrap().unwrap();
    let last = table.get(key(59)).unwrap();
    let inner = Entry { offset: last.offset + 100, stored_len: 300, checksum: crate::checksum::checksum(&vec![59 ^ 0x5a; 300]), ..last };
    let empty = Entry { offset: 60_000, stored_len: 0, checksum: crate::checksum::checksum(&[]), ..last };
    let mut more = vec![(key(100), last), (key(101), inner), (key(102), empty)];
    write_final(&kind, &Table::encode(&table, &mut more, table.data_len(), true, 0)).unwrap();
    let r = compact(dir.path());
    assert_eq!((r.moved, data_len(dir.path())), (30_000, 30_000), "shared bytes once");
    let s = AssetStore::open_read(dir.path(), "assets", &ident()).unwrap();
    assert_eq!(s.get(key(59)).unwrap().offset, s.get(key(100)).unwrap().offset);
    let mut out = Vec::new();
    for (n, len) in [(59, 1000), (100, 1000), (101, 300), (102, 0)] {
        s.read_stored(key(n), &mut out).unwrap().unwrap();
        assert_eq!(out, vec![59 ^ 0x5a; len], "key {n}");
    }
    drop(s);
    assert_dropped(dir.path(), 60, |_| 1000, |n| n < 30);
}

#[test]
fn a_volume_without_room_skips_the_pass_and_keeps_the_store() {
    let dir = tempfile::tempdir().unwrap();
    superseded_store(dir.path());
    let manifest = fs::read(dir.path().join("assets").join(MANIFEST)).unwrap();
    let r = compact_at(dir.path(), "assets", &ident(), &Compaction::default(), &never(), &|_, _| {}, Fail::NoRoom).unwrap();
    assert!(!r.ran && r.dead == dead_total());
    assert_eq!(r.no_room, Some(((HEADER_LEN + 200 * REC) as u64 + MARGIN, 0)), "one manifest, not a copy of the store");
    assert_eq!(fs::read(dir.path().join("assets").join(MANIFEST)).unwrap(), manifest);
    assert_eq!(data_files(dir.path()), [DATA]);
    assert_all_live(dir.path());
}

#[test]
fn a_compacted_store_has_a_copy_of_its_new_manifest() {
    let dir = tempfile::tempdir().unwrap();
    superseded_store(dir.path());
    let r = AssetStore::compact(dir.path(), "assets", &ident(), &Compaction::default(), &never(), &|_, _| {}).unwrap();
    assert!(r.ran);
    let kind = dir.path().join("assets");
    assert_eq!(std::fs::read(kind.join(MANIFEST)).unwrap(), std::fs::read(kind.join(crate::store::MANIFEST_COPY)).unwrap());
    let len = AssetStore::open_read(dir.path(), "assets", &ident()).unwrap().len();
    std::fs::write(kind.join(MANIFEST), b"damaged").unwrap();
    assert_eq!(AssetStore::open_read(dir.path(), "assets", &ident()).unwrap().len(), len);
}

/// Every window read, chunk written and sync of a pass is a watchdog signal.
#[test]
fn a_pass_counts_its_steps() {
    let dir = tempfile::tempdir().unwrap();
    superseded_store(dir.path());
    let count = || enginehook_contract::progress::snapshot().get(Signal::Convert);
    let before = count();
    let policy = Compaction { min_permille: 0, min_bytes: 1 };
    let done = AssetStore::compact(dir.path(), "assets", &ident(), &policy, &never(), &|_, _| {}).unwrap();
    assert!(done.ran);
    assert!(count() >= before + 3, "a read, a write and a sync");
    assert_all_live(dir.path());
}
