use std::io::Write;

use super::*;
use crate::manifest::Identity;

fn ident() -> Identity {
    Identity { image_hash: "img".into(), producer: "p".into(), producer_version: "1".into() }
}

fn key(n: u32) -> Key {
    Key::new(n, u64::from(n) * 64, 64, 1).unwrap()
}

fn bytes(n: u32) -> Vec<u8> {
    vec![n as u8; 100 + (n % 5) as usize]
}

fn fill(store: &AssetStore, range: std::ops::Range<u32>) {
    for n in range {
        store.put_wait(key(n), 2, 200, bytes(n)).unwrap();
    }
}

// VINT, 2026-12-30. Drive the writer directly so that an incidental
// 25 ms queue timeout cannot publish the batch and hide a missed bound.
fn marker_writer(dir: &Path) -> Writer {
    let file = OpenOptions::new().read(true).write(true).create_new(true).open(dir.join(DATA)).unwrap();
    Writer {
        shared: Arc::new(Shared::new(Base::Whole(Table::empty()), 0)),
        file: Arc::new(file),
        dir: dir.to_owned(),
        generation: 0,
        pace: Pace::default(),
        final_len: None,
        spot: Spot::new(0),
        buf: Vec::new(),
        staged: Vec::new(),
        staged_keys: HashSet::new(),
        gone: HashSet::new(),
        since_checkpoint: 0,
        last_checkpoint: Instant::now(),
        dirty: false,
        checkpointed: false,
        marked: false,
        owing: false,
        checkpoint_failing: false,
    }
}

fn marker(n: u32) -> Put {
    Put { key: key(n), kind: 6, raw_len: 4096, stored: vec![1], replace: false }
}

#[test]
fn continuous_tiny_payloads_are_published_in_bounded_batches() {
    let dir = tempfile::tempdir().unwrap();
    let mut writer = marker_writer(dir.path());
    let limit = MAX_STAGED_ENTRIES as u32;
    for n in 0..limit - 1 {
        writer.add(marker(n));
    }
    writer.add(marker(0));
    assert!(writer.shared.fresh.read().is_empty());
    assert_eq!(writer.staged.len(), (limit - 1) as usize);
    writer.add(marker(limit - 1));
    assert!(writer.staged.is_empty() && writer.staged_keys.is_empty());
    assert_eq!(writer.shared.fresh.read().len(), limit as usize);
    assert_eq!(writer.file.metadata().unwrap().len(), u64::from(limit));
    assert!(writer.dirty && !writer.checkpointed);
    writer.add(marker(0));
    assert!(writer.buf.is_empty(), "a published key is still skipped");
    writer.manifest(true).unwrap();
    assert_eq!(load_final(dir.path()).unwrap().unwrap().len(), limit as usize);
}

#[test]
fn elapsed_checkpoint_includes_buffered_markers_without_an_idle_gap() {
    let dir = tempfile::tempdir().unwrap();
    let writer = marker_writer(dir.path());
    let shared = writer.shared.clone();
    let (tx, rx) = mpsc::sync_channel(2);
    tx.send(Msg::Put(marker(7))).unwrap();
    tx.send(Msg::Stop).unwrap();
    writer.run(rx, Duration::ZERO);
    // Count only attempts during the run, excluding the stop checkpoint.
    assert_eq!(shared.checkpoints_tried.load(std::sync::atomic::Ordering::Relaxed), 1);
    let checkpoint = load(&dir.path().join(CHECKPOINT)).unwrap().unwrap();
    assert_eq!(checkpoint.len(), 1);
    let entry = checkpoint.get(key(7)).unwrap();
    assert_eq!((entry.offset, entry.stored_len, entry.raw_len, entry.checksum), (0, 1, 4096, checksum(&[1])));
    assert_eq!(fs::read(dir.path().join(DATA)).unwrap(), [1]);
    assert!(!recheck::marked(dir.path()));
}

#[test]
fn finish_writes_one_data_file_and_one_final_manifest_read_by_play() {
    let dir = tempfile::tempdir().unwrap();
    {
        let s = AssetStore::open_write(dir.path(), "assets", &ident()).unwrap();
        fill(&s, 0..300);
        s.finish().unwrap();
        assert!(!s.dir().join(CHECKPOINT).exists(), "the final manifest replaces the checkpoint");
    }
    let kind = dir.path().join("assets");
    let mut names: Vec<_> = std::fs::read_dir(&kind).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    assert_eq!(names, ["cache.toml", "store.data", "store.manifest", "store.manifest.copy"]);
    let s = AssetStore::open_read(dir.path(), "assets", &ident());
    // The writer's lock is released at drop above.
    let s = s.unwrap();
    assert_eq!(s.len(), 300);
    let mut out = Vec::new();
    for n in 0..300 {
        let e = s.read_stored(key(n), &mut out).unwrap().unwrap();
        assert_eq!((out.clone(), e.raw_len), (bytes(n), 200));
    }
    assert!(s.get(key(300)).is_none());
    assert_eq!(std::fs::metadata(s.data_path()).unwrap().len(), (0..300).map(|n| bytes(n).len() as u64).sum::<u64>());
}

#[test]
fn a_data_file_of_the_wrong_length_is_refused_by_name() {
    let dir = tempfile::tempdir().unwrap();
    {
        let s = AssetStore::open_write(dir.path(), "assets", &ident()).unwrap();
        fill(&s, 0..20);
        s.finish().unwrap();
    }
    let data = dir.path().join("assets").join(DATA);
    // A longer one is of an unfinished conversion while a checkpoint is there.
    std::fs::write(dir.path().join("assets").join(CHECKPOINT), b"any").unwrap();
    for grow in [true, false] {
        let f = OpenOptions::new().write(true).append(grow).open(&data).unwrap();
        let len = f.metadata().unwrap().len();
        if grow {
            (&f).write_all(b"tail").unwrap();
        } else {
            f.set_len(len - 5).unwrap();
        }
        drop(f);
        assert_eq!(AssetStore::open_read(dir.path(), "assets", &ident()).err(), Some(CACHE_STORE_LENGTH));
        // Restore for the next case.
        OpenOptions::new().write(true).open(&data).unwrap().set_len(if grow { len } else { len }).unwrap();
        if !grow {
            let mut f = OpenOptions::new().append(true).open(&data).unwrap();
            f.write_all(&[0; 5]).unwrap();
        }
    }
}

#[test]
fn an_interrupted_prewarm_resumes_from_its_checkpoint_with_a_torn_tail() {
    let dir = tempfile::tempdir().unwrap();
    let kind = dir.path().join("assets");
    let snap = tempfile::tempdir().unwrap();
    {
        let s = AssetStore::open_write(dir.path(), "assets", &ident()).unwrap();
        fill(&s, 0..100);
        // Dropping checkpoints what was written (the writer's stop).
    }
    // Simulate the crash after the checkpoint: torn bytes after its length.
    assert!(kind.join(CHECKPOINT).exists() && !kind.join(MANIFEST).exists());
    let torn = OpenOptions::new().append(true).open(kind.join(DATA)).unwrap();
    (&torn).write_all(&[0xEE; 777]).unwrap();
    drop(torn);
    let _ = snap;
    let s = AssetStore::open_write(dir.path(), "assets", &ident()).unwrap();
    assert_eq!(s.len(), 100, "the checkpoint's entries are back");
    assert!((0..100).all(|n| s.contains(key(n))), "converted keys are skipped");
    fill(&s, 50..160);
    s.finish().unwrap();
    drop(s);
    let s = AssetStore::open_read(dir.path(), "assets", &ident()).unwrap();
    assert_eq!(s.len(), 160);
    let mut out = Vec::new();
    for n in 0..160 {
        s.read_stored(key(n), &mut out).unwrap().unwrap();
        assert_eq!(out, bytes(n), "key {n}");
    }
}

#[test]
fn a_data_file_shorter_than_its_checkpoint_restarts_empty() {
    let dir = tempfile::tempdir().unwrap();
    {
        let s = AssetStore::open_write(dir.path(), "assets", &ident()).unwrap();
        fill(&s, 0..10);
    }
    let data = dir.path().join("assets").join(DATA);
    OpenOptions::new().write(true).open(&data).unwrap().set_len(10).unwrap();
    let s = AssetStore::open_write(dir.path(), "assets", &ident()).unwrap();
    assert_eq!(s.len(), 0);
    assert_eq!(std::fs::metadata(&data).unwrap().len(), 0);
}

/// Damages one byte of `path`.
fn damage(path: &Path) {
    let mut bytes = std::fs::read(path).unwrap();
    let at = bytes.len() / 2;
    bytes[at] ^= 0xA5;
    std::fs::write(path, bytes).unwrap();
}

#[test]
fn a_damaged_manifest_is_replaced_from_its_copy_and_nothing_is_lost() {
    let dir = tempfile::tempdir().unwrap();
    {
        let s = AssetStore::open_write(dir.path(), "assets", &ident()).unwrap();
        fill(&s, 0..40);
        s.finish().unwrap();
        // The copy follows the last finish, not the first.
        s.put_replace_wait(key(3), 9, 200, vec![0xCD; 40]).unwrap();
        fill(&s, 40..50);
        s.finish().unwrap();
    }
    let kind = dir.path().join("assets");
    let good = std::fs::read(kind.join(MANIFEST)).unwrap();
    for play in [true, false] {
        damage(&kind.join(MANIFEST));
        let s = if play {
            AssetStore::open_read(dir.path(), "assets", &ident()).unwrap()
        } else {
            AssetStore::open_write(dir.path(), "assets", &ident()).unwrap()
        };
        assert_eq!(s.len(), 50);
        let mut out = Vec::new();
        for n in (0..50).filter(|n| *n != 3) {
            s.read_stored(key(n), &mut out).unwrap().unwrap();
            assert_eq!(out, bytes(n));
        }
        drop(s);
        assert_eq!(std::fs::read(kind.join(MANIFEST)).unwrap(), good);
    }
}

#[test]
fn without_a_usable_copy_play_refuses_by_name_and_a_conversion_starts_empty() {
    let dir = tempfile::tempdir().unwrap();
    {
        let s = AssetStore::open_write(dir.path(), "assets", &ident()).unwrap();
        fill(&s, 0..10);
        s.finish().unwrap();
    }
    let kind = dir.path().join("assets");
    damage(&kind.join(MANIFEST));
    damage(&kind.join(MANIFEST_COPY));
    assert_eq!(AssetStore::open_read(dir.path(), "assets", &ident()).err(), Some(CACHE_STORE_CORRUPT));
    let s = AssetStore::open_write(dir.path(), "assets", &ident()).unwrap();
    assert_eq!(s.len(), 0);
}

#[cfg(windows)]
#[test]
fn a_manifest_that_cannot_be_read_now_cuts_no_payload() {
    use std::os::windows::fs::OpenOptionsExt;
    let dir = tempfile::tempdir().unwrap();
    {
        let s = AssetStore::open_write(dir.path(), "assets", &ident()).unwrap();
        fill(&s, 0..10);
        s.finish().unwrap();
    }
    let kind = dir.path().join("assets");
    let held = OpenOptions::new().read(true).share_mode(0).open(kind.join(MANIFEST)).unwrap();
    assert_eq!(AssetStore::open_write(dir.path(), "assets", &ident()).err(), Some(CACHE_IO));
    drop(held);
    assert_eq!(AssetStore::open_write(dir.path(), "assets", &ident()).unwrap().len(), 10);
}

#[test]
fn a_rerun_adds_to_a_finished_store_and_duplicates_are_skipped() {
    let dir = tempfile::tempdir().unwrap();
    {
        let s = AssetStore::open_write(dir.path(), "assets", &ident()).unwrap();
        fill(&s, 0..30);
        s.finish().unwrap();
    }
    let s = AssetStore::open_write(dir.path(), "assets", &ident()).unwrap();
    assert!(s.contains(key(5)));
    fill(&s, 20..50);
    fill(&s, 40..50);
    s.finish().unwrap();
    assert_eq!(s.len(), 50);
    drop(s);
    let s = AssetStore::open_read(dir.path(), "assets", &ident()).unwrap();
    assert_eq!(s.len(), 50);
    assert_eq!(std::fs::metadata(s.data_path()).unwrap().len(), (0..50).map(|n| bytes(n).len() as u64).sum::<u64>());
}

#[test]
fn a_replaced_entry_supersedes_the_loaded_one_and_only_it_is_listed() {
    let dir = tempfile::tempdir().unwrap();
    {
        let s = AssetStore::open_write(dir.path(), "assets", &ident()).unwrap();
        fill(&s, 0..10);
        s.finish().unwrap();
    }
    let s = AssetStore::open_write(dir.path(), "assets", &ident()).unwrap();
    // A plain put of a loaded key is skipped; a replacing put supersedes it.
    s.put_wait(key(3), 7, 300, vec![0xAB; 40]).unwrap();
    s.put_replace_wait(key(4), 7, 300, vec![0xCD; 40]).unwrap();
    s.put_replace_wait(key(4), 9, 300, vec![0xEF; 40]).unwrap();
    s.finish().unwrap();
    assert_eq!((s.get(key(3)).unwrap().kind, s.get(key(4)).unwrap().kind), (2, 7));
    assert_eq!(s.len(), 10);
    drop(s);
    let s = AssetStore::open_read(dir.path(), "assets", &ident()).unwrap();
    assert_eq!(s.len(), 10, "the superseded record is not listed");
    let mut out = Vec::new();
    let e = s.read_stored(key(4), &mut out).unwrap().unwrap();
    assert_eq!((e.kind, &out), (7, &vec![0xCD; 40]));
    assert_eq!(s.read_stored(key(3), &mut out).unwrap().unwrap().kind, 2);
    assert_eq!(s.entries().err(), Some(CACHE_PLAY_ONLY));
    drop(s);
    assert_eq!(AssetStore::open_inspect(&dir.path().join("assets")).unwrap().entries().unwrap().count(), 10);
}

#[test]
fn a_dropped_entry_leaves_the_store_and_its_bytes_are_dead() {
    let dir = tempfile::tempdir().unwrap();
    let write = || AssetStore::open_write(dir.path(), "assets", &ident()).unwrap();
    let s = write();
    fill(&s, 0..10);
    s.finish().unwrap();
    drop(s);
    let s = write();
    let bytes = u64::from(s.get(key(3)).unwrap().stored_len);
    s.drop_wait(key(3)).unwrap();
    s.drop_wait(key(4)).unwrap();
    // One that is not there, and one that is stored again after its removal.
    s.drop_wait(key(99)).unwrap();
    s.put_wait(key(4), 7, 300, vec![0xCD; 40]).unwrap();
    s.finish().unwrap();
    drop(s);
    assert!(matches!(AssetStore::dead(dir.path(), "assets", &ident()), Dead::Known { dead, .. } if dead >= bytes));
    let s = AssetStore::open_read(dir.path(), "assets", &ident()).unwrap();
    assert_eq!((s.len(), s.get(key(3)).is_none(), s.get(key(4)).unwrap().kind), (9, true, 7));
    drop(s);
    let never = std::sync::atomic::AtomicBool::new(false);
    let all = Compaction { min_bytes: 0, min_permille: 0 };
    AssetStore::compact(dir.path(), "assets", &ident(), &all, &never, &|_, _| {}).unwrap();
    let s = AssetStore::open_read(dir.path(), "assets", &ident()).unwrap();
    let mut out = Vec::new();
    assert!(s.get(key(3)).is_none() && s.read_stored(key(5), &mut out).unwrap().is_some());
    assert_eq!(s.read_stored(key(4), &mut out).unwrap().unwrap().kind, 7);
}

#[test]
fn the_old_layout_is_refused_for_play_and_an_unreadable_one_for_the_prewarm() {
    let dir = tempfile::tempdir().unwrap();
    drop(AssetStore::open_read(dir.path(), "assets", &ident()).unwrap());
    let kind = dir.path().join("assets");
    std::fs::create_dir_all(kind.join("packs")).unwrap();
    std::fs::write(kind.join("packs").join("data-000.pak"), b"old").unwrap();
    std::fs::write(kind.join("index.bin"), b"old").unwrap();
    assert_eq!(AssetStore::open_read(dir.path(), "assets", &ident()).err(), Some(CACHE_OLD_LAYOUT));
    // An index that cannot be read is refused by name; nothing is deleted.
    assert_eq!(AssetStore::open_write(dir.path(), "assets", &ident()).err(), Some(crate::CACHE_INDEX_CORRUPT));
    assert!(kind.join("packs").exists() && kind.join("index.bin").exists());
}

#[test]
fn nothing_finished_is_an_empty_store_for_play() {
    let dir = tempfile::tempdir().unwrap();
    let s = AssetStore::open_read(dir.path(), "assets", &ident()).unwrap();
    assert!(s.is_empty() && s.get(key(1)).is_none());
}

#[test]
fn an_inspection_reads_a_finished_store_without_a_lock_or_identity() {
    let dir = tempfile::tempdir().unwrap();
    {
        let s = AssetStore::open_write(dir.path(), "assets", &ident()).unwrap();
        fill(&s, 0..20);
        s.finish().unwrap();
    }
    let kind = dir.path().join("assets");
    // A play open holds the kind's lock: the inspection does not need it.
    let _play = AssetStore::open_read(dir.path(), "assets", &ident()).unwrap();
    let s = AssetStore::open_inspect(&kind).unwrap();
    assert_eq!(s.len(), 20);
    assert_eq!(s.entries().unwrap().count(), 20);
    let mut out = Vec::new();
    s.read_stored(key(7), &mut out).unwrap().unwrap();
    assert_eq!(out, bytes(7));
    assert_eq!(AssetStore::open_inspect(&dir.path().join("none")).unwrap().len(), 0);
    std::fs::write(kind.join("index.bin"), b"old").unwrap();
    assert_eq!(AssetStore::open_inspect(&kind).err(), Some(CACHE_OLD_LAYOUT));
}

fn finished(root: &Path) -> bool {
    AssetStore::finished(root, "assets", &ident())
}

fn first_store(root: &Path) -> PathBuf {
    let s = AssetStore::open_write(root, "assets", &ident()).unwrap();
    fill(&s, 0..50);
    s.finish().unwrap();
    root.join("assets")
}

#[test]
fn a_whole_store_is_finished_by_its_header_and_length_alone() {
    let dir = tempfile::tempdir().unwrap();
    let kind = first_store(dir.path());
    assert!(finished(dir.path()));
    // Neither the records nor the payloads are read, no lock is asked.
    let _playing = AssetStore::open_read(dir.path(), "assets", &ident()).unwrap();
    damage(&kind.join(MANIFEST));
    damage(&kind.join(MANIFEST_COPY));
    damage(&kind.join(DATA));
    let before = std::fs::read(kind.join(MANIFEST)).unwrap();
    assert!(finished(dir.path()));
    assert_eq!(std::fs::read(kind.join(MANIFEST)).unwrap(), before);
}

#[test]
fn a_store_that_is_gone_short_or_damaged_at_its_head_is_not_finished() {
    for hurt in 0..5 {
        let dir = tempfile::tempdir().unwrap();
        let kind = first_store(dir.path());
        match hurt {
            0 => std::fs::remove_dir_all(&kind).unwrap(),
            1 => std::fs::remove_file(kind.join(DATA)).unwrap(),
            2 => std::fs::remove_file(kind.join(MANIFEST)).unwrap(),
            3 => {
                let f = OpenOptions::new().write(true).open(kind.join(DATA)).unwrap();
                f.set_len(f.metadata().unwrap().len() - 1).unwrap();
            }
            _ => {
                let mut image = std::fs::read(kind.join(MANIFEST)).unwrap();
                image[24] ^= 1;
                std::fs::write(kind.join(MANIFEST), image).unwrap();
            }
        }
        assert!(!finished(dir.path()), "case {hurt}");
        assert_eq!(kind.exists(), hurt != 0, "asking makes nothing");
    }
}

#[test]
fn a_store_with_an_unfinished_conversion_is_not_finished_until_the_next_one_ends() {
    let dir = tempfile::tempdir().unwrap();
    let kind = first_store(dir.path());
    let s = AssetStore::open_write(dir.path(), "assets", &ident()).unwrap();
    fill(&s, 50..60);
    // Stopped: the final manifest of before stays, beside a checkpoint.
    drop(s);
    assert!(kind.join(MANIFEST).exists() && kind.join(CHECKPOINT).exists());
    assert_eq!(AssetStore::open_read(dir.path(), "assets", &ident()).err(), Some(CACHE_STORE_LENGTH));
    assert!(!finished(dir.path()));
    let s = AssetStore::open_write(dir.path(), "assets", &ident()).unwrap();
    assert_eq!(s.len(), 60);
    s.finish().unwrap();
    drop(s);
    assert!(finished(dir.path()));
    assert_eq!(AssetStore::open_read(dir.path(), "assets", &ident()).unwrap().len(), 60);
}

#[test]
fn a_store_whose_final_manifest_gave_way_to_a_checkpoint_is_not_finished() {
    let dir = tempfile::tempdir().unwrap();
    let kind = first_store(dir.path());
    let pace = Pace { chunk: 500, checkpoint: 1000, worth: 1000, range: 100, steps: None, capacity: None };
    let s = AssetStore::open_write_at(dir.path(), "assets", &ident(), &|_| {}, pace).unwrap();
    for n in 0..40 {
        s.put_replace_wait(key(n), 3, 200, bytes(n + 1)).unwrap();
    }
    drop(s);
    assert!(!kind.join(MANIFEST).exists() && kind.join(CHECKPOINT).exists());
    // Play would take it for an empty store.
    assert!(AssetStore::open_read(dir.path(), "assets", &ident()).unwrap().is_empty());
    assert!(!finished(dir.path()));
    let s = AssetStore::open_write(dir.path(), "assets", &ident()).unwrap();
    assert_eq!(s.len(), 50, "nothing is lost");
    s.finish().unwrap();
    drop(s);
    assert!(finished(dir.path()));
}

/// The manifest `name` as a program without the mark writes it.
fn by_an_older_program(kind: &Path, name: &str) {
    let path = kind.join(name);
    let mut image = std::fs::read(&path).unwrap();
    image[12] &= !8;
    let head = checksum(&image[..56]);
    image[56..64].copy_from_slice(&head.to_le_bytes());
    std::fs::write(path, image).unwrap();
}

#[test]
fn a_manifest_says_whether_its_writer_keeps_stamps_true() {
    let dir = tempfile::tempdir().unwrap();
    let stamped = || AssetStore::finished_stamped(dir.path(), "assets", &ident());
    let open = || AssetStore::open_write(dir.path(), "assets", &ident()).unwrap();
    assert!(!stamped(), "no store");
    let kind = first_store(dir.path());
    assert!(finished(dir.path()) && stamped() && open().stamped());
    // Another program wrote it last: whole, but no stamp speaks of it.
    for name in [MANIFEST, MANIFEST_COPY] {
        by_an_older_program(&kind, name);
    }
    assert!(finished(dir.path()) && !stamped() && !open().stamped());
    // A session of ours that writes nothing changes nothing.
    drop(open());
    assert!(!stamped());
    // One stopped after a checkpoint and one that ends both say it again.
    let store = open();
    store.put_wait(key(9000), 2, 200, bytes(9000)).unwrap();
    drop(store);
    assert!(!finished(dir.path()) && !stamped());
    let store = open();
    assert!(store.stamped());
    store.finish().unwrap();
    drop(store);
    assert!(stamped());
}

#[test]
fn a_compaction_keeps_the_mark_as_it_was() {
    for ours in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let kind = first_store(dir.path());
        let store = AssetStore::open_write(dir.path(), "assets", &ident()).unwrap();
        store.put_replace_wait(key(0), 3, 200, vec![7; 90]).unwrap();
        store.finish().unwrap();
        drop(store);
        if !ours {
            by_an_older_program(&kind, MANIFEST);
            by_an_older_program(&kind, MANIFEST_COPY);
        }
        let policy = Compaction { min_permille: 0, min_bytes: 1 };
        AssetStore::compact(dir.path(), "assets", &ident(), &policy, &std::sync::atomic::AtomicBool::new(false), &|_, _| {}).unwrap();
        assert!(finished(dir.path()));
        assert_eq!(AssetStore::finished_stamped(dir.path(), "assets", &ident()), ours);
    }
}

/// A checkpoint that cannot be written (its place is taken) is tried again at
/// the next interval, not at every payload, and the conversion ends whole once
/// the place is free.
#[test]
fn a_checkpoint_that_fails_is_tried_again_at_the_next_interval_only() {
    let dir = tempfile::tempdir().unwrap();
    let pace = Pace { chunk: 3000, checkpoint: 16_000, ..Pace::default() };
    let s = AssetStore::open_write_at(dir.path(), "assets", &ident(), &|_| {}, pace).unwrap();
    let taken = s.dir().join(CHECKPOINT);
    std::fs::create_dir(&taken).unwrap();
    let payload = |n: u32| vec![n as u8; 1000];
    for n in 0..400 {
        s.put_wait(key(n), 2, 1000, payload(n)).unwrap();
    }
    // Every payload is written before the place is given back.
    let mut out = Vec::new();
    while s.read_stored(key(399), &mut out).unwrap().is_none() {
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let tried = s.shared.checkpoints_tried.load(std::sync::atomic::Ordering::Relaxed);
    assert!(s.failed().is_none(), "a checkpoint that fails does not end the conversion");
    assert!((2..=400_000 / 16_000 + 2).contains(&tried), "one try per interval of 16 KB, not one per payload: {tried}");
    std::fs::remove_dir(&taken).unwrap();
    s.finish().unwrap();
    drop(s);
    let s = AssetStore::open_read(dir.path(), "assets", &ident()).unwrap();
    assert_eq!(s.len(), 400);
    for n in 0..400 {
        assert!(s.read_stored(key(n), &mut out).unwrap().is_some());
        assert_eq!(out, payload(n));
    }
}
