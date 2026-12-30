use super::*;
use crate::index::{Entry, Index, encode_record};
use crate::key::Key;

fn k(n: u32) -> Key {
    Key::new(n, u64::from(n) * 100, n + 1, 1).unwrap()
}

fn e(n: u32) -> Entry {
    Entry { pack: 0, offset: u64::from(n) * 9, stored_len: 9, raw_len: 9, kind: 1, checksum: u64::from(n) + 77 }
}

fn records(range: std::ops::Range<u32>) -> Vec<u8> {
    let mut out = Vec::new();
    let mut rec = Vec::new();
    for n in range {
        rec.clear();
        encode_record(k(n), &e(n), &mut rec);
        push_record(&rec, &mut out);
    }
    out
}

#[test]
fn journal_extends_index_bin_and_replays() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("index.bin");
    let base = Index::empty();
    base.insert(k(1), e(1));
    let (sum, _) = base.write(&path).unwrap();
    let mut j = Journal::open(&path_for(&path), sum).unwrap();
    j.append(&records(2..6)).unwrap();
    drop(j);
    let loaded = Index::load(&path).unwrap();
    assert_eq!(loaded.len(), 5);
    assert_eq!(loaded.get(k(4)), Some(e(4)));
    assert_eq!(loaded.get(k(1)), Some(e(1)));
}

#[test]
fn torn_tail_is_cut_and_only_the_tail_is_lost() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("index.bin");
    let jp = path_for(&path);
    let mut j = Journal::open(&jp, 0).unwrap();
    j.append(&records(0..10)).unwrap();
    drop(j);
    let full = std::fs::metadata(&jp).unwrap().len();
    // Cut mid-record: the ninth record is whole, the tenth is torn.
    let f = OpenOptions::new().write(true).open(&jp).unwrap();
    f.set_len(full - 20).unwrap();
    drop(f);
    assert_eq!(Index::load(&path).unwrap().len(), 9);
    // A flipped byte inside a record ends the replay there.
    let mut bytes = std::fs::read(&jp).unwrap();
    bytes[HEADER_LEN + 3 * RECORD + 5] ^= 0xFF;
    std::fs::write(&jp, &bytes).unwrap();
    assert_eq!(Index::load(&path).unwrap().len(), 3);
    // Reopening for append cuts the damaged tail; new records follow cleanly.
    let mut j = Journal::open(&jp, 0).unwrap();
    assert_eq!(j.records(), 3);
    j.append(&records(20..22)).unwrap();
    drop(j);
    let loaded = Index::load(&path).unwrap();
    assert_eq!(loaded.len(), 5);
    assert_eq!(loaded.get(k(21)), Some(e(21)));
}

#[test]
fn a_journal_of_another_index_bin_is_ignored() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("index.bin");
    let jp = path_for(&path);
    let mut j = Journal::open(&jp, 0).unwrap();
    j.append(&records(0..4)).unwrap();
    drop(j);
    // index.bin written after (compaction cut before the journal reset).
    let idx = Index::empty();
    idx.insert(k(100), e(100));
    idx.write(&path).unwrap();
    let loaded = Index::load(&path).unwrap();
    assert_eq!(loaded.len(), 1, "stale journal records are not replayed");
    // Opening it for append starts a fresh one.
    let sum = Index::base_sum(&path).unwrap();
    let j = Journal::open(&jp, sum).unwrap();
    assert_eq!(j.records(), 0);
}

#[test]
fn reset_empties_the_journal_for_the_new_base() {
    let dir = tempfile::tempdir().unwrap();
    let jp = dir.path().join("index.journal");
    let mut j = Journal::open(&jp, 5).unwrap();
    j.append(&records(0..3)).unwrap();
    j.reset(9).unwrap();
    assert_eq!(j.records(), 0);
    j.append(&records(3..4)).unwrap();
    drop(j);
    let bytes = std::fs::read(&jp).unwrap();
    assert!(scan(&bytes, 5, |_| {}).is_none());
    let mut n = 0;
    assert_eq!(scan(&bytes, 9, |_| n += 1), Some(((HEADER_LEN + RECORD) as u64, 1)));
    assert_eq!(n, 1);
}

#[test]
fn damaged_header_is_ignored_not_fatal() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("index.bin");
    std::fs::write(path_for(&path), b"not a journal at all, but long enough to hold a header....").unwrap();
    assert!(Index::load(&path).unwrap().is_empty());
}
