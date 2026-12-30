use std::path::Path;
use std::time::Duration;

use super::*;
use crate::manifest::Identity;
use crate::{Cache, Config, WriterConfig};

const KIND: &str = "assets";

fn ident() -> Identity {
    Identity { image_hash: "img".into(), producer: "converter".into(), producer_version: "1".into() }
}

fn key(n: u32) -> Key {
    Key::new(n, u64::from(n) * 64, 64, 1).unwrap()
}

fn bytes(n: u32, len: usize) -> Vec<u8> {
    (0..len).map(|i| (n as usize * 31 + i) as u8).collect()
}

/// Three packs of at most 1000 bytes are worth a merge.
const MERGE: MergeConfig = MergeConfig { min_packs: 3, small_pack: 1000, most_bytes: 1 << 20 };

fn config(merge: MergeConfig) -> Config {
    Config {
        roll_size: 1 << 20,
        writer: WriterConfig { queue_bound: 64, flush_count: 1000, flush_interval: Duration::from_secs(3600) },
        merge,
    }
}

/// One writing run: its own pack holding `entries` (key number, length).
fn run_once(root: &Path, entries: &[(u32, usize)]) {
    let cache = Cache::open(root, KIND, &ident(), config(MergeConfig::OFF)).unwrap();
    for &(n, len) in entries {
        cache.put(key(n), 1, len as u32, bytes(n, len)).unwrap();
    }
    cache.flush().unwrap();
}

/// Four small packs; key 1 is rewritten by the second run, so its first
/// bytes in pack 0 are dead.
fn four_small_packs(root: &Path) -> Vec<(u32, usize)> {
    run_once(root, &[(1, 90), (2, 40), (3, 40)]);
    run_once(root, &[(1, 50), (4, 40)]);
    run_once(root, &[(5, 40), (6, 40)]);
    run_once(root, &[(7, 40)]);
    vec![(1, 50), (2, 40), (3, 40), (4, 40), (5, 40), (6, 40), (7, 40)]
}

fn assert_reads(cache: &Cache, live: &[(u32, usize)]) {
    assert_eq!(cache.len(), live.len());
    let mut out = Vec::new();
    for &(n, len) in live {
        cache.read_stored(key(n), &mut out).unwrap().unwrap_or_else(|| panic!("key {n} is stored"));
        assert_eq!(out, bytes(n, len), "key {n}");
    }
}

fn pack_files(kind: &Path) -> Vec<String> {
    let mut names: Vec<String> =
        std::fs::read_dir(kind.join(PACKS)).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

fn assert_no_leftovers(kind: &Path) {
    assert!(!kind.join(NEW).exists(), "no temp pack folder");
    assert!(!kind.join(OLD).exists(), "no parked pack folder");
    assert!(!kind.join(PACKS).join(INDEX).exists(), "no index inside the packs");
}

#[test]
fn small_packs_are_merged_into_one_at_open() {
    let dir = tempfile::tempdir().unwrap();
    let live = four_small_packs(dir.path());
    let cache = Cache::open(dir.path(), KIND, &ident(), config(MERGE)).unwrap();
    assert_eq!(cache.pack_count(), 1);
    assert!(cache.sealed(0), "the merged pack is sealed like any earlier pack");
    assert_reads(&cache, &live);
    assert_eq!(pack_files(cache.dir()), ["data-000.pak"]);
    assert_no_leftovers(cache.dir());
    // Live entries only: the 90 dead bytes of key 1 are gone.
    let total: usize = live.iter().map(|(_, len)| len).sum();
    assert_eq!(std::fs::metadata(cache.pack_path(0)).unwrap().len(), total as u64);
    // The next append starts this process's pack after the merged one.
    cache.put(key(8), 1, 40, bytes(8, 40)).unwrap();
    cache.flush().unwrap();
    assert_eq!(cache.get(key(8)).unwrap().pack, 1);
    drop(cache);
    // The merged state is what the next open loads.
    let cache = Cache::open(dir.path(), KIND, &ident(), config(MergeConfig::OFF)).unwrap();
    assert_eq!(cache.pack_count(), 2);
    let mut all = live.clone();
    all.push((8, 40));
    assert_reads(&cache, &all);
}

#[test]
fn too_few_small_packs_are_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    run_once(dir.path(), &[(1, 40)]);
    run_once(dir.path(), &[(2, 40)]);
    let cache = Cache::open(dir.path(), KIND, &ident(), config(MERGE)).unwrap();
    assert_eq!(cache.pack_count(), 2);
    assert_reads(&cache, &[(1, 40), (2, 40)]);
    assert_no_leftovers(cache.dir());
}

/// Big packs are not copied: they keep their bytes under a new, contiguous id.
#[test]
fn big_packs_are_kept_and_renumbered() {
    let dir = tempfile::tempdir().unwrap();
    run_once(dir.path(), &[(1, 40)]);
    run_once(dir.path(), &[(2, 300)]);
    run_once(dir.path(), &[(3, 40)]);
    run_once(dir.path(), &[(4, 40)]);
    run_once(dir.path(), &[(5, 300)]);
    let merge = MergeConfig { small_pack: 100, ..MERGE };
    let cache = Cache::open(dir.path(), KIND, &ident(), config(merge)).unwrap();
    assert_eq!(cache.pack_count(), 3);
    assert_eq!(pack_files(cache.dir()), ["data-000.pak", "data-001.pak", "data-002.pak"]);
    assert_reads(&cache, &[(1, 40), (2, 300), (3, 40), (4, 40), (5, 300)]);
    let pack_of = |n| cache.get(key(n)).unwrap().pack;
    assert_eq!((pack_of(1), pack_of(3), pack_of(4)), (0, 0, 0), "the merged pack takes the first merged id");
    assert_eq!((pack_of(2), pack_of(5)), (1, 2));
    assert_no_leftovers(cache.dir());
}

/// One open copies at most `most_bytes`: the rest waits for a later open.
#[test]
fn one_open_copies_no_more_than_its_budget() {
    let dir = tempfile::tempdir().unwrap();
    let live: Vec<(u32, usize)> = (1..=6).map(|n| (n, 40)).collect();
    for entry in &live {
        run_once(dir.path(), &[*entry]);
    }
    let merge = MergeConfig { most_bytes: 120, ..MERGE };
    let cache = Cache::open(dir.path(), KIND, &ident(), config(merge)).unwrap();
    assert_eq!(cache.pack_count(), 4, "three packs became one, three are untouched");
    assert_reads(&cache, &live);
}

/// An entry whose bytes no longer match is left out of the merged set
/// instead of being copied; the others survive.
#[test]
fn a_damaged_entry_is_dropped_by_the_merge() {
    let dir = tempfile::tempdir().unwrap();
    let live = four_small_packs(dir.path());
    let first = dir.path().join(KIND).join(PACKS).join("data-000.pak");
    let mut raw = std::fs::read(&first).unwrap();
    raw[95] ^= 0xFF; // inside key 2 (after the 90 bytes of key 1)
    std::fs::write(&first, raw).unwrap();
    let cache = Cache::open(dir.path(), KIND, &ident(), config(MERGE)).unwrap();
    assert_eq!(cache.get(key(2)), None);
    let rest: Vec<_> = live.into_iter().filter(|(n, _)| *n != 2).collect();
    assert_reads(&cache, &rest);
}

/// A crash after each step: the next open finds the old set with the old
/// index or the new set with the new index, every live entry readable, and
/// nothing temporary left.
#[test]
fn a_crash_at_every_step_leaves_one_consistent_set() {
    let steps = [
        (Step::Copied, 4),
        (Step::Indexed, 4),
        (Step::Parked, 4),
        (Step::Swapped, 1),
        (Step::IndexMoved, 1),
    ];
    for (step, packs_after) in steps {
        let dir = tempfile::tempdir().unwrap();
        let live = four_small_packs(dir.path());
        let kind = dir.path().join(KIND);
        let index = Index::load(&kind.join(INDEX)).unwrap();
        assert!(run(&kind, &index, &MERGE, Some(step)).unwrap().is_none());
        drop(index);
        match step {
            Step::Copied => assert!(kind.join(NEW).join("data-000.pak").exists() && !kind.join(NEW).join(INDEX).exists()),
            Step::Indexed => assert!(kind.join(NEW).join(INDEX).exists() && kind.join(PACKS).exists()),
            Step::Parked => assert!(!kind.join(PACKS).exists() && kind.join(OLD).exists() && kind.join(NEW).exists()),
            Step::Swapped => assert!(kind.join(PACKS).join(INDEX).exists() && kind.join(OLD).exists()),
            Step::IndexMoved => assert!(!kind.join(PACKS).join(INDEX).exists() && kind.join(OLD).exists()),
        }
        {
            // Recovery alone (no new merge): old or new, never a mix.
            let cache = Cache::open(dir.path(), KIND, &ident(), config(MergeConfig::OFF)).unwrap();
            assert_eq!(cache.pack_count(), packs_after, "{step:?}");
            assert_reads(&cache, &live);
            assert_no_leftovers(cache.dir());
            assert_eq!(pack_files(cache.dir()).len(), packs_after, "{step:?}");
        }
        // The next merging open ends in the merged state either way.
        let cache = Cache::open(dir.path(), KIND, &ident(), config(MERGE)).unwrap();
        assert_eq!(cache.pack_count(), 1, "{step:?}");
        assert_reads(&cache, &live);
        assert_no_leftovers(cache.dir());
    }
}

/// The same crash points when the open that follows merges at once
/// (recovery and a fresh merge in one open).
#[test]
fn a_crash_then_a_merging_open() {
    for step in [Step::Copied, Step::Indexed, Step::Parked, Step::Swapped, Step::IndexMoved] {
        let dir = tempfile::tempdir().unwrap();
        let live = four_small_packs(dir.path());
        let kind = dir.path().join(KIND);
        let index = Index::load(&kind.join(INDEX)).unwrap();
        run(&kind, &index, &MERGE, Some(step)).unwrap();
        drop(index);
        let cache = Cache::open(dir.path(), KIND, &ident(), config(MERGE)).unwrap();
        assert_eq!(cache.pack_count(), 1, "{step:?}");
        assert_reads(&cache, &live);
        assert_no_leftovers(cache.dir());
    }
}

/// A temp folder from a merge that never reached the swap, holding junk, is
/// discarded and never read.
#[test]
fn a_leftover_temp_folder_is_discarded_at_open() {
    let dir = tempfile::tempdir().unwrap();
    run_once(dir.path(), &[(1, 40)]);
    let kind = dir.path().join(KIND);
    std::fs::create_dir(kind.join(NEW)).unwrap();
    std::fs::write(kind.join(NEW).join("data-000.pak"), b"half a pack").unwrap();
    std::fs::write(kind.join(NEW).join("index.bin.tmp"), b"half an index").unwrap();
    let cache = Cache::open(dir.path(), KIND, &ident(), config(MERGE)).unwrap();
    assert_reads(&cache, &[(1, 40)]);
    assert_no_leftovers(cache.dir());
}

/// A pack folder that cannot be renamed (a file in it is held without
/// delete sharing, as another program might) abandons the merge: the cache
/// opens on the old set, with nothing temporary left.
#[cfg(windows)]
#[test]
fn a_held_pack_abandons_the_merge() {
    let dir = tempfile::tempdir().unwrap();
    let live = four_small_packs(dir.path());
    let kind = dir.path().join(KIND);
    let held = std::fs::File::open(kind.join(PACKS).join("data-001.pak")).unwrap();
    let cache = Cache::open(dir.path(), KIND, &ident(), config(MERGE)).unwrap();
    assert_eq!(cache.pack_count(), 4);
    assert_reads(&cache, &live);
    assert_no_leftovers(cache.dir());
    drop((held, cache));
    let cache = Cache::open(dir.path(), KIND, &ident(), config(MERGE)).unwrap();
    assert_eq!(cache.pack_count(), 1);
    assert_reads(&cache, &live);
}
