use std::sync::Arc;

use super::*;
use crate::codec::test_codec::Identity as IdentityCodec;

fn ident(v: &str) -> manifest::Identity {
    manifest::Identity { image_hash: "img".into(), producer: "converter".into(), producer_version: v.into() }
}

fn key(n: u32) -> Key {
    Key::new(n, u64::from(n) * 64, 64, IdentityCodec.id()).unwrap()
}

fn small() -> Config {
    Config {
        roll_size: 200,
        writer: WriterConfig { queue_bound: 64, flush_count: 8, flush_interval: std::time::Duration::from_secs(3600) },
        merge: MergeConfig::OFF,
    }
}

#[test]
fn put_flush_get_read_and_codec_decode() {
    let dir = tempfile::tempdir().unwrap();
    let cache = Cache::open(dir.path(), "assets", &ident("1"), small()).unwrap();
    let codec = IdentityCodec;
    let raw = vec![9u8; 100];
    let mut stored = Vec::new();
    codec.compress(&raw, &mut stored).unwrap();
    cache.put(key(1), 3, 100, stored).unwrap();
    cache.flush().unwrap();

    let mut out = Vec::new();
    let e = cache.read_stored(key(1), &mut out).unwrap().unwrap();
    assert_eq!((e.kind, e.raw_len), (3, 100));
    let mut decoded = Vec::new();
    decode(&codec, key(1), &out, e.raw_len as usize, &mut decoded).unwrap();
    assert_eq!(decoded, raw);
    assert_eq!(cache.read_stored(key(2), &mut out).unwrap(), None);
}

#[test]
fn codec_mismatch_is_refused() {
    let wrong = Key::new(1, 0, 1, 77).unwrap();
    assert_eq!(decode(&IdentityCodec, wrong, &[1], 1, &mut Vec::new()), Err(CACHE_CODEC_MISMATCH));
}

#[test]
fn entries_survive_reopen_and_roll_packs() {
    let dir = tempfile::tempdir().unwrap();
    {
        let cache = Cache::open(dir.path(), "assets", &ident("1"), small()).unwrap();
        for n in 0..10u32 {
            cache.put(key(n), 1, 120, vec![n as u8; 120]).unwrap();
        }
        // Dropped without an explicit flush: shutdown flushes.
    }
    let cache = Cache::open(dir.path(), "assets", &ident("1"), small()).unwrap();
    assert_eq!(cache.len(), 10);
    assert!(cache.pack_count() >= 5);
    let mut out = Vec::new();
    for n in 0..10u32 {
        cache.read_stored(key(n), &mut out).unwrap().unwrap();
        assert_eq!(out, vec![n as u8; 120]);
    }
}

#[test]
fn corrupt_entry_is_refused_removed_and_rewritable() {
    let dir = tempfile::tempdir().unwrap();
    let path;
    {
        let cache = Cache::open(dir.path(), "assets", &ident("1"), small()).unwrap();
        cache.put(key(1), 1, 50, vec![5u8; 50]).unwrap();
        cache.put(key(2), 1, 50, vec![6u8; 50]).unwrap();
        cache.flush().unwrap();
        path = cache.dir().join("packs").join("data-000.pak");
    }
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[10] ^= 0xFF; // inside entry 1
    std::fs::write(&path, bytes).unwrap();

    let cache = Cache::open(dir.path(), "assets", &ident("1"), small()).unwrap();
    let mut out = Vec::new();
    assert_eq!(cache.read_stored(key(1), &mut out).unwrap_err(), CACHE_ENTRY_CORRUPT);
    assert!(out.is_empty(), "corrupt bytes are never handed out");
    assert_eq!(cache.get(key(1)), None);
    assert!(cache.read_stored(key(2), &mut out).unwrap().is_some());

    cache.put(key(1), 1, 50, vec![5u8; 50]).unwrap();
    cache.flush().unwrap();
    assert_eq!(cache.read_stored(key(1), &mut out).unwrap().map(|e| e.raw_len), Some(50));
    assert_eq!(out, vec![5u8; 50]);
}

#[test]
fn another_identity_opens_empty_for_this_cache_only() {
    let dir = tempfile::tempdir().unwrap();
    for kind in ["assets", "shaders"] {
        let c = Cache::open(dir.path(), kind, &ident("1"), small()).unwrap();
        c.put(key(1), 1, 8, vec![1; 8]).unwrap();
        c.flush().unwrap();
    }
    let assets = Cache::open(dir.path(), "assets", &ident("2"), small()).unwrap();
    let shaders = Cache::open(dir.path(), "shaders", &ident("1"), small()).unwrap();
    assert!(assets.is_empty());
    assert_eq!(shaders.len(), 1);
}

#[test]
fn damaged_index_rebuilds_the_kind() {
    let dir = tempfile::tempdir().unwrap();
    {
        let c = Cache::open(dir.path(), "assets", &ident("1"), small()).unwrap();
        c.put(key(1), 1, 8, vec![1; 8]).unwrap();
        c.flush().unwrap();
    }
    std::fs::write(dir.path().join("assets").join("index.bin"), b"damaged index file contents!!").unwrap();
    let c = Cache::open(dir.path(), "assets", &ident("1"), small()).unwrap();
    assert!(c.is_empty());
}

#[test]
fn concurrent_hits_while_writing() {
    let dir = tempfile::tempdir().unwrap();
    let cache = Arc::new(Cache::open(dir.path(), "assets", &ident("1"), Config::default()).unwrap());
    for n in 0..32u32 {
        cache.put(key(n), 1, 64, vec![n as u8; 64]).unwrap();
    }
    cache.flush().unwrap();
    let readers: Vec<_> = (0..4)
        .map(|_| {
            let c = cache.clone();
            std::thread::spawn(move || {
                let mut out = Vec::new();
                for i in 0..2000u32 {
                    let n = i % 32;
                    c.read_stored(key(n), &mut out).unwrap().unwrap();
                    assert_eq!(out, vec![n as u8; 64]);
                }
            })
        })
        .collect();
    for n in 32..64u32 {
        cache.put(key(n), 1, 64, vec![n as u8; 64]).unwrap();
    }
    for r in readers {
        r.join().unwrap();
    }
    cache.flush().unwrap();
    assert_eq!(cache.len(), 64);
}

#[test]
fn earlier_packs_are_sealed_and_the_first_append_starts_a_new_pack() {
    let dir = tempfile::tempdir().unwrap();
    {
        let cache = Cache::open(dir.path(), "assets", &ident("1"), Config::default()).unwrap();
        assert!(!cache.sealed(0), "this process writes its first pack");
        cache.put(key(1), 1, 50, vec![1u8; 50]).unwrap();
        cache.flush().unwrap();
    }
    let cache = Cache::open(dir.path(), "assets", &ident("1"), Config::default()).unwrap();
    assert!(cache.sealed(0), "a pack of an earlier process is sealed");
    assert_eq!(cache.pack_count(), 1, "opening writes nothing");
    cache.put(key(2), 1, 50, vec![2u8; 50]).unwrap();
    cache.flush().unwrap();
    assert_eq!(cache.pack_count(), 2, "the first append starts this process's pack");
    assert!(cache.sealed(0));
    assert!(!cache.sealed(1));
    assert_eq!(cache.get(key(2)).unwrap().pack, 1);
    assert_eq!(cache.pack_path(1).file_name().unwrap(), "data-001.pak");
    let mut out = Vec::new();
    cache.read_stored(key(1), &mut out).unwrap().unwrap();
    assert_eq!(out, vec![1u8; 50], "a sealed pack still reads");
}

#[cfg(windows)]
#[test]
fn a_second_open_of_one_kind_is_refused_while_the_first_holds_it() {
    let dir = tempfile::tempdir().unwrap();
    let first = Cache::open(dir.path(), "assets", &ident("1"), small()).unwrap();
    assert_eq!(Cache::open(dir.path(), "assets", &ident("1"), small()).err(), Some(CACHE_IN_USE));
    // Another kind under the same root has its own lock.
    let other = Cache::open(dir.path(), "shaders", &ident("1"), small()).unwrap();
    drop((first, other));
    Cache::open(dir.path(), "assets", &ident("1"), small()).unwrap();
}

/// The stop path end to end: a cache kept in a static is never dropped, so
/// only the registered flush writes what was appended since the last index
/// write. The child registers, stores, runs the stop's flush and aborts; the
/// parent then finds every entry in `index.bin`.
#[test]
fn a_stop_flushes_a_cache_that_is_never_dropped() {
    // The child is told its cache folder as a second test-name filter (it
    // matches no test): the folder that holds the marker file.
    const MARKER: &str = "stop-child";
    const THIS: &str = "tests::a_stop_flushes_a_cache_that_is_never_dropped";
    if let Some(root) = std::env::args().skip(1).find(|a| std::path::Path::new(a).join(MARKER).is_file()) {
        let cache: &'static Cache =
            Box::leak(Box::new(Cache::open(std::path::Path::new(&root), "assets", &ident("1"), small()).unwrap()));
        cache.flush_at_stop("assets");
        for n in 0..5u32 {
            cache.put(key(n), 1, 20, vec![n as u8; 20]).unwrap();
        }
        let report = enginehook_contract::sink::flush_stores(enginehook_contract::sink::STOP_FLUSH_BUDGET);
        eprintln!("stores {report}");
        std::process::abort();
    }
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join(MARKER), b"").unwrap();
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", THIS, "--nocapture"])
        .arg(dir.path())
        .output()
        .unwrap();
    assert!(!out.status.success(), "the child aborted");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("stores assets=done"), "{stderr}");
    // Fewer than `flush_count` entries and an hour's interval: without the
    // flush the index would not exist.
    let cache = Cache::open(dir.path(), "assets", &ident("1"), small()).unwrap();
    assert_eq!(cache.len(), 5);
    let mut out = Vec::new();
    for n in 0..5u32 {
        cache.read_stored(key(n), &mut out).unwrap().unwrap();
        assert_eq!(out, vec![n as u8; 20]);
    }
}

/// A kind written by the previous layout (`index.bin` alone, no journal)
/// opens, serves its entries, and takes new ones into a journal.
#[test]
fn an_old_index_bin_without_a_journal_opens() {
    let dir = tempfile::tempdir().unwrap();
    {
        let cache = Cache::open(dir.path(), "assets", &ident("1"), small()).unwrap();
        for n in 0..4u32 {
            cache.put(key(n), 1, 64, vec![n as u8; 64]).unwrap();
        }
    }
    let kind = dir.path().join("assets");
    let _ = std::fs::remove_file(kind.join("index.journal"));
    let cache = Cache::open(dir.path(), "assets", &ident("1"), small()).unwrap();
    assert_eq!(cache.len(), 4);
    cache.put(key(9), 1, 64, vec![9; 64]).unwrap();
    cache.flush().unwrap();
    assert!(kind.join("index.journal").exists());
    let mut out = Vec::new();
    cache.read_stored(key(9), &mut out).unwrap().unwrap();
    assert_eq!(out, vec![9; 64]);
}

/// After a flush that is never followed by a close (a crash), the next open
/// finds every flushed entry through `index.bin` + journal; the one queued
/// after the flush is lost, never half-present.
#[test]
fn flushed_entries_survive_a_crash_through_the_journal() {
    let dir = tempfile::tempdir().unwrap();
    let kind = dir.path().join("assets");
    let copy = dir.path().join("snapshot");
    {
        let cache = Cache::open(dir.path(), "assets", &ident("1"), small()).unwrap();
        for n in 0..6u32 {
            cache.put(key(n), 1, 64, vec![n as u8; 64]).unwrap();
        }
        cache.flush().unwrap();
        // Disk state at this instant is what a crash would leave.
        std::fs::create_dir_all(&copy).unwrap();
        for entry in walk(&kind) {
            let rel = entry.strip_prefix(&kind).unwrap();
            let to = copy.join(rel);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::copy(&entry, to).unwrap();
        }
    }
    let crashed = tempfile::tempdir().unwrap();
    let target = crashed.path().join("assets");
    for entry in walk(&copy) {
        let to = target.join(entry.strip_prefix(&copy).unwrap());
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::copy(&entry, to).unwrap();
    }
    assert!(!target.join("index.bin").exists(), "no full index was written");
    let cache = Cache::open(crashed.path(), "assets", &ident("1"), small()).unwrap();
    assert_eq!(cache.len(), 6);
    let mut out = Vec::new();
    for n in 0..6u32 {
        cache.read_stored(key(n), &mut out).unwrap().unwrap();
        assert_eq!(out, vec![n as u8; 64]);
    }
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else if p.extension().is_none_or(|x| x != "lock") {
            out.push(p);
        }
    }
    out
}
