//! A walk over a store whose stamp does not count: what is there and fits
//! stays, the rest is computed.

use super::super::facts::tests::{archive as file_with, two};
use super::super::pieces::{KIND_FACTS, facts_key};
use super::*;
use crate::packed_bvh::table;

/// The folder of a store, an archive in it and the pieces of the archive's
/// one resource.
struct Walked {
    dir: tempfile::TempDir,
    archive: Archive,
    pieces: Vec<Located>,
}

impl Walked {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.rpf");
        let (objects, gpu, cuts) = two();
        let pieces = file_with(&path, &objects, &gpu, &cuts);
        Self { dir, archive: Archive { path, relative: "a.rpf".to_owned(), identity: 9 }, pieces }
    }

    fn open(&self) -> AssetStore {
        AssetStore::open_write(self.dir.path(), STORE_KIND, &identity()).unwrap()
    }

    /// What [`look`] finds when the walk finds `packed`.
    fn work(&self, packed: Vec<Vec<Located>>) -> Work {
        let mut work = self.empty_work();
        plan(&mut work, &self.archive, 0, Vec::new(), packed, Vec::new());
        work
    }

    fn empty_work(&self) -> Work {
        let types = FileTypes { offset: 0, cpu: Vec::new(), facts: vec![0x0F] };
        Work {
            cache_root: self.dir.path().to_path_buf(),
            store: self.open(),
            types,
            archives: vec![self.archive.clone()],
            stamp: "a stamp".to_owned(),
            new_rule: true,
            jobs: Vec::new(),
            report: Report::default(),
            new: 0,
            freed: 0,
        }
    }

    /// Does the work; how many times it computed resources of an archive.
    fn convert(&self, work: Work) -> (Report, usize) {
        let computed = AtomicUsize::new(0);
        let progress = |_: &str, _: usize, _: usize, done: u64, total: u64| {
            if done > 0 && done == total {
                computed.fetch_add(1, Ordering::Relaxed);
            }
        };
        let report = convert(work, self.dir.path(), 2, &AtomicBool::new(false), &progress).unwrap();
        assert!(stamp_matches(self.dir.path(), "a stamp"));
        (report, computed.into_inner())
    }

    /// The entry's kind and bytes, and where they are in the data file.
    fn entry(&self) -> (u8, Vec<u8>, PathBuf, u64) {
        let store = self.open();
        let mut bytes = Vec::new();
        let place = store.read_stored(facts_key(9), &mut bytes).unwrap().unwrap();
        (place.kind, bytes, store.data_path(), place.offset)
    }

    /// Puts another entry in its place, whole by its checksum.
    fn replace(&self, kind: u8, entry: Vec<u8>) {
        let store = self.open();
        store.put_replace_wait(facts_key(9), kind, entry.len() as u32, entry).unwrap();
        store.finish().unwrap();
    }
}

#[test]
fn a_walk_computes_nothing_when_the_entry_is_there() {
    let w = Walked::new();
    let packed = || vec![w.pieces.clone(), w.pieces.clone()];
    let first = w.work(packed());
    assert!(!first.is_done(), "no entry");
    let (report, computed) = w.convert(first);
    assert_eq!((report.facts_kept, computed), (0, 1));
    let (kind, bytes, ..) = w.entry();
    assert_eq!(kind, KIND_FACTS);
    // The archive is not there to be read: whatever computed would fail.
    std::fs::remove_file(&w.archive.path).unwrap();
    let again = w.work(packed());
    assert!(again.is_done());
    let (report, computed) = w.convert(again);
    assert_eq!((report.facts_kept, report.facts_resources, report.facts_structures, computed), (1, 2, 2, 0));
    assert_eq!(w.entry().1, bytes);
}

#[test]
fn an_archive_without_resources_keeps_its_empty_entry() {
    let w = Walked::new();
    w.convert(w.work(Vec::new()));
    assert!(w.work(Vec::new()).is_done());
    assert!(!w.work(vec![w.pieces.clone()]).is_done(), "an entry of nothing for an archive that has one");
}

#[test]
fn an_entry_that_does_not_fit_is_computed_again() {
    let w = Walked::new();
    let packed = || vec![w.pieces.clone()];
    w.convert(w.work(packed()));
    let good = w.entry().1;
    let resource = facts::resource(&std::fs::File::open(&w.archive.path).unwrap(), &w.pieces, &mut Decompressor::new()).unwrap();
    let encoded = |mut resources: Vec<table::Resource>| table::encode(&mut resources).unwrap();
    assert_eq!(encoded(vec![resource.clone()]), good);
    let behind = table::Resource { start: resource.start + u64::from(resource.len), ..resource.clone() };
    for (what, kind, entry) in [
        ("a resource missing", KIND_FACTS, encoded(Vec::new())),
        ("a resource too many", KIND_FACTS, encoded(vec![resource.clone(), behind.clone()])),
        ("another place", KIND_FACTS, encoded(vec![behind])),
        ("another length", KIND_FACTS, encoded(vec![table::Resource { len: resource.len - 1, ..resource }])),
        ("cut short", KIND_FACTS, good[..good.len() - 16].to_vec()),
        ("another kind", KIND_RAW, good.clone()),
    ] {
        w.replace(kind, entry);
        let work = w.work(packed());
        assert!(!work.is_done(), "{what}");
        let (report, computed) = w.convert(work);
        assert_eq!((report.facts_kept, computed), (0, 1), "{what}");
        assert_eq!((w.entry().0, w.entry().1), (KIND_FACTS, good.clone()), "{what}");
    }
}

#[test]
fn an_entry_whose_bytes_changed_is_computed_again() {
    use std::os::windows::fs::FileExt;
    let w = Walked::new();
    w.convert(w.work(vec![w.pieces.clone()]));
    let (_, good, data, at) = w.entry();
    // A record's word: the entry would still decode and name the resource.
    let file = std::fs::OpenOptions::new().write(true).open(data).unwrap();
    file.seek_write(&[!good[good.len() - 1]], at + good.len() as u64 - 1).unwrap();
    drop(file);
    let work = w.work(vec![w.pieces.clone()]);
    assert!(!work.is_done());
    assert_eq!(w.convert(work).1, 1);
    assert_eq!(w.entry().1, good);
}

// VINT, 2026-12-30. Exercise actual writer, resume, stamps and playback
// indexes on a synthetic piece without opening a graphics device.
#[test]
fn selective_then_full_then_selective_keeps_existing_payloads() {
    let w = Walked::new();
    let root = w.dir.path();
    let cpu = w.pieces[0];
    let key = piece_key(w.archive.identity, &cpu);
    let make = |compact| {
        let mut work = w.empty_work();
        work.stamp = stamp_text_for("img", &work.types, &work.archives, compact);
        plan(&mut work, &w.archive, 0, vec![cpu], Vec::new(), Vec::new());
        work
    };
    let go = |work| convert(work, root, 1, &AtomicBool::new(false), &|_, _, _, _, _| {}).unwrap();
    let first = make(true);
    let compact = first.stamp.clone();
    let full = stamp_text("img", &first.types, &first.archives);
    assert_eq!(first.new, 1);
    assert!(selective(&compact) && !selective(&full));
    assert!(converted_before(&compact, &first.types).is_empty());
    assert!(converted_before_for(&full, &first.types, true).is_empty());
    assert_eq!(converted_before_for(&compact, &first.types, true), [w.archive.identity]);
    let r = go(first);
    assert_eq!((r.source, r.source_bytes, r.raw + r.lz4), (1, u64::from(cpu.piece.destination), 0));
    assert!(finished(root, &compact) && !finished(root, &full));
    let (store, _) = open_store(root, &compact).unwrap();
    let marker = store.get(key).unwrap();
    assert_eq!((marker.kind, marker.raw_len, marker.stored_len), (KIND_CPU_SOURCE, cpu.piece.destination, 1));
    assert!(store.entries().unwrap().any(|(k, _)| k == key), "selective uses the exact-key table");
    let mut bytes = Vec::new();
    store.read_stored(key, &mut bytes).unwrap();
    assert_eq!(bytes, [1]);
    drop(store);
    let resumed = make(true);
    assert!(resumed.is_done());
    assert_eq!(resumed.report.already, 1);
    drop(resumed);

    // A mode switch stopped before any replacement must not leave the
    // previous policy stamp promising that the next work has finished.
    let switch = make(false);
    assert!(switch.new > 1 && !switch.is_done());
    let stopped = convert(switch, root, 1, &AtomicBool::new(true), &|_, _, _, _, _| {});
    assert_eq!(stopped.err(), Some(CANCELLED));
    assert!(!finished(root, &full) && !finished(root, &compact));
    assert_eq!(w.open().get(key), Some(marker));
    let r = go(make(false));
    assert_eq!((r.source, r.raw + r.lz4, r.superseded), (0, 1, 1));
    assert!(finished(root, &full) && !finished(root, &compact));
    let stored = w.open().get(key).unwrap();
    assert!(fits(Target::Cpu, stored.kind));

    // Full -> Selective only refreshes the rule stamp. Re-encoding or
    // removing an existing LZ4/raw entry would cost time and lose data.
    let again = make(true);
    assert!(again.is_done());
    assert_eq!(again.report.already, 1);
    assert_eq!(go(again).source, 0);
    assert_eq!(w.open().get(key), Some(stored));
    assert!(finished(root, &compact) && !finished(root, &full));
}

#[test]
fn selective_never_issues_a_marker_for_a_damaged_zlib_stream() {
    let w = Walked::new();
    let cpu = w.pieces[0];
    let mut bytes = std::fs::read(&w.archive.path).unwrap();
    bytes[cpu.offset as usize + cpu.piece.source as usize - 1] ^= 1;
    std::fs::write(&w.archive.path, bytes).unwrap();
    let mut work = w.empty_work();
    work.stamp = stamp_text_for("img", &work.types, &work.archives, true);
    plan(&mut work, &w.archive, 0, vec![cpu], Vec::new(), Vec::new());
    let result = convert(work, w.dir.path(), 1, &AtomicBool::new(false), &|_, _, _, _, _| {});
    assert_eq!(result.err(), Some(INFLATE_FAILED));
    assert!(!w.open().contains(piece_key(w.archive.identity, &cpu)));
    assert!(stamp_on_disk(w.dir.path()).is_none());
}
