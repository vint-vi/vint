//! Generations side by side, their order of use, their removal, and a store
//! written before generations existed.

use super::*;
use crate::{AssetStore, Cache, Config, Key, prepare_kind};

fn id(version: &str) -> Identity {
    Identity { image_hash: "content-keyed".into(), producer: "translator".into(), producer_version: version.into() }
}

fn key(n: u8) -> Key {
    Key::from_content([n; 16])
}

fn open(root: &Path, version: &str) -> Cache {
    Cache::open(root, "shaders", &id(version), Config::default()).unwrap()
}

/// Opens `version`, stores `bytes` under `key(n)` and closes.
fn fill(root: &Path, version: &str, n: u8, bytes: usize) {
    let cache = open(root, version);
    cache.put(key(n), 1, bytes as u32, vec![n; bytes]).unwrap();
    cache.flush().unwrap();
}

fn folders(root: &Path) -> Vec<String> {
    by_use(root, "shaders").unwrap()
}

fn holds(root: &Path, version: &str, n: u8) -> bool {
    let mut out = Vec::new();
    open(root, version).read_stored(key(n), &mut out).unwrap().is_some() && out.iter().all(|&b| b == n)
}

/// Every file under `dir` with its bytes.
fn snapshot(dir: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    let mut out = std::collections::BTreeMap::new();
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            out.extend(snapshot(&path));
        } else {
            out.insert(path.clone(), fs::read(&path).unwrap());
        }
    }
    out
}

#[test]
fn a_then_b_then_a_stays_warm() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    fill(root, "a", 1, 100);
    let a = kind_dir(root, "shaders", &id("a")).unwrap();
    fs::write(a.join("precompiled.toml"), "stamp = image").unwrap();
    let before = snapshot(&a);

    let b = open(root, "b");
    assert!(b.is_empty(), "nothing of another translator is served");
    assert_eq!(b.read_stored(key(1), &mut Vec::new()).unwrap(), None);
    assert!(!b.dir().join("precompiled.toml").exists());
    b.put(key(1), 1, 3, vec![9; 3]).unwrap();
    b.flush().unwrap();
    drop(b);
    assert_eq!(snapshot(&a), before, "the other build's folder is untouched");

    assert!(holds(root, "a", 1));
    assert!(a.join("precompiled.toml").exists(), "its stamp too: nothing is translated again");
    assert_eq!(open(root, "b").len(), 1, "and b is warm as well");
}

/// The layout of every build before generations: `<root>/<kind>` with its
/// manifest, packs and journal, and no order file.
#[test]
fn the_earlier_layout_is_used_in_place() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    fill(root, "a", 1, 100);
    fs::remove_file(order_path(root, "shaders")).unwrap();
    assert_eq!(fs::read_to_string(root.join("shaders/cache.toml")).unwrap(), toml::to_string(&id("a")).unwrap());

    assert!(holds(root, "a", 1), "opened as it is, by the build that wrote it");
    assert_eq!(folders(root), ["shaders"]);

    // The same when another build comes first.
    fs::remove_file(order_path(root, "shaders")).unwrap();
    fill(root, "b", 2, 100);
    assert_eq!(folders(root), [side_name("shaders", &id("b")), "shaders".into()]);
    assert!(holds(root, "a", 1));
}

#[test]
fn an_asset_store_of_another_converter_stays_beside() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    for (version, n) in [("a", 1u8), ("b", 2)] {
        let store = AssetStore::open_write(root, "assets", &id(version)).unwrap();
        assert!(store.is_empty());
        store.put_wait(key(n), 1, 4, vec![n; 4]).unwrap();
        store.finish().unwrap();
    }
    for (version, n) in [("a", 1u8), ("b", 2)] {
        let store = AssetStore::open_read(root, "assets", &id(version)).unwrap();
        assert_eq!(store.len(), 1);
        assert!(store.contains(key(n)));
    }
}

/// A build killed while it filled its own generation: what it flushed is
/// there, a torn tail is not, and the other generation is whole.
#[test]
fn a_cut_write_loses_nothing_of_either_build() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    fill(root, "a", 1, 100);
    let journal;
    {
        let b = open(root, "b");
        b.put(key(2), 1, 50, vec![2; 50]).unwrap();
        b.flush().unwrap();
        journal = (b.dir().join("index.journal"), fs::read(b.dir().join("index.journal")).unwrap());
        // Its close folds the journal into `index.bin`: undone below.
    }
    let b = kind_dir(root, "shaders", &id("b")).unwrap();
    fs::remove_file(b.join("index.bin")).unwrap();
    let mut torn = journal.1;
    torn.extend_from_slice(&[0xAB; 30]);
    fs::write(&journal.0, torn).unwrap();
    assert!(holds(root, "a", 1));
    assert!(holds(root, "b", 2));
}

/// A kill between a new generation's folder and its manifest.
#[test]
fn a_folder_cut_before_its_manifest_is_started_again() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    fill(root, "a", 1, 100);
    let side = root.join(side_name("shaders", &id("b")));
    fs::create_dir(&side).unwrap();
    fs::write(side.join("cache.toml.tmp"), "image_").unwrap();
    fill(root, "b", 2, 10);
    assert!(side.join("cache.toml").exists());
    assert!(holds(root, "a", 1));
}

#[test]
fn a_damaged_index_rebuilds_its_own_generation_only() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    fill(root, "a", 1, 100);
    fill(root, "b", 2, 100);
    let b = kind_dir(root, "shaders", &id("b")).unwrap();
    fs::write(b.join("index.bin"), b"damaged index file contents!!").unwrap();
    assert!(open(root, "b").is_empty());
    assert!(holds(root, "a", 1));
}

#[test]
fn a_repeated_open_does_not_rewrite_the_order() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    prepare_kind(root, "shaders", &id("a")).unwrap();
    // A rewrite would drop the line that names no folder.
    write_sealed(&order_path(root, "shaders"), TAG, b"shaders\nmark").unwrap();
    prepare_kind(root, "shaders", &id("a")).unwrap();
    assert_eq!(read_sealed(&order_path(root, "shaders"), TAG).unwrap(), Sealed::Payload(b"shaders\nmark".to_vec()));
}

#[test]
fn eviction_keeps_the_one_in_use_and_the_one_before_whatever_their_size() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    fill(root, "a", 1, 50_000);
    fill(root, "b", 2, 50_000);
    fill(root, "c", 3, 10);
    assert_eq!(evict(root, "shaders", &id("c"), 0).unwrap().generations, 1, "a, used before b");
    assert!(holds(root, "b", 2));
    assert!(holds(root, "c", 3));
    assert!(open(root, "a").is_empty(), "a was removed");
}

#[test]
fn eviction_takes_the_oldest_past_the_room_and_only_when_asked() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    // The plain folder is not special: a is used again last.
    for (version, n) in [("a", 1), ("b", 2), ("c", 3), ("d", 4), ("a", 5)] {
        fill(root, version, n, 50_000);
    }
    assert_eq!(folders(root).len(), 4, "opens and fills remove nothing");
    // a holds twice the bytes of b, c and d: the three fit in 200%.
    assert_eq!(evict(root, "shaders", &id("a"), 200).unwrap(), Evicted::default());
    let gone = evict(root, "shaders", &id("a"), 105).unwrap();
    assert_eq!(gone.generations, 1);
    assert!(gone.bytes >= 50_000);
    assert!(!root.join(side_name("shaders", &id("b"))).exists(), "the oldest went");
    assert!(holds(root, "c", 3) && holds(root, "d", 4) && holds(root, "a", 1) && holds(root, "a", 5));
}

#[test]
fn a_cut_removal_is_finished_by_the_next_and_never_opened() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    fill(root, "a", 1, 100);
    fs::rename(root.join("shaders"), root.join("shaders.evicted")).unwrap();
    assert!(open(root, "a").is_empty());
    evict(root, "shaders", &id("a"), 100).unwrap();
    assert!(!root.join("shaders.evicted").exists());
}

#[test]
fn a_lost_order_file_falls_back_to_the_folders_write_times() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    fill(root, "a", 1, 100);
    std::thread::sleep(std::time::Duration::from_millis(30));
    fill(root, "b", 2, 100);
    fs::write(order_path(root, "shaders"), b"damaged").unwrap();
    assert_eq!(folders(root), [side_name("shaders", &id("b")), "shaders".into()]);
}

#[test]
fn only_this_kinds_folders_are_generations() {
    assert!(is_generation("pso-list", "pso-list"));
    assert!(is_generation("pso-list", &side_name("pso-list", &id("a"))));
    for other in ["pso-list.bak-0100", "pso", "pso-list-", "pso-list-0123", "pso-list-0123456789ABCDEF", "shaders", "pso-list.evicted"] {
        assert!(!is_generation("pso-list", other), "{other}");
    }
}

#[test]
fn the_player_removes_every_old_one_and_only_those() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    for (version, n) in [("a", 1), ("b", 2), ("c", 3), ("d", 4)] {
        fill(root, version, n, 50_000);
    }
    // Lost from the order file, and one left by a cut removal.
    fs::remove_file(order_path(root, "shaders")).unwrap();
    fs::create_dir(root.join("shaders-0123456789abcdef.evicted")).unwrap();
    fs::create_dir_all(root.join("assets")).unwrap();
    fs::write(root.join("assets/store.data"), b"kept").unwrap();
    let before = snapshot(&kind_dir(root, "shaders", &id("c")).unwrap());
    let held = measure(root, "shaders", &id("c")).unwrap();
    assert!(held.old == 3 && held.old_bytes >= 150_000 && held.current >= 50_000, "{held:?}");

    let gone = remove_old(&KindLock::take(root, "shaders").unwrap(), &id("c")).unwrap();
    assert_eq!((gone.generations, gone.bytes), (3, held.old_bytes));
    assert_eq!(snapshot(&kind_dir(root, "shaders", &id("c")).unwrap()), before);
    assert_eq!(folders(root), [side_name("shaders", &id("c"))]);
    assert!(!root.join("shaders-0123456789abcdef.evicted").exists());
    assert_eq!(fs::read(root.join("assets/store.data")).unwrap(), b"kept");
    assert_eq!(measure(root, "shaders", &id("c")).unwrap(), Held { old: 0, old_bytes: 0, ..held });
}

#[test]
fn nothing_is_removed_without_a_current_one_or_while_the_kind_is_open() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    assert_eq!(measure(&root.join("not made"), "shaders", &id("a")), Err(CACHE_NO_CURRENT));
    assert!(!root.join("not made").exists());
    fill(root, "a", 1, 100);
    fill(root, "b", 2, 100);
    assert_eq!(measure(root, "shaders", &id("new")), Err(CACHE_NO_CURRENT));
    let lock = KindLock::take(root, "shaders").unwrap();
    assert_eq!(remove_old(&lock, &id("new")), Err(CACHE_NO_CURRENT));
    drop(lock);
    assert_eq!(folders(root).len(), 2);
    let playing = open(root, "a");
    assert_eq!(KindLock::take(root, "shaders").err(), Some(crate::CACHE_IN_USE));
    drop(playing);
    assert!(holds(root, "a", 1) && holds(root, "b", 2));
}

#[test]
fn a_kind_no_one_reads_any_more_goes_whole() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path();
    assert_eq!(measure_all(&root.join("not made"), "shaders"), Ok(Evicted::default()));
    fill(root, "one", 1, 3000);
    fill(root, "two", 2, 4000);
    fs::create_dir(root.join("shaders-other")).unwrap();
    let all = measure_all(root, "shaders").unwrap();
    assert!(all.generations == 2 && all.bytes > 7000, "{all:?}");
    let playing = open(root, "one");
    assert_eq!(KindLock::take(root, "shaders").err(), Some(crate::CACHE_IN_USE));
    drop(playing);
    let lock = KindLock::take(root, "shaders").unwrap();
    assert_eq!(remove_all(&lock).unwrap().generations, 2);
    assert_eq!(remove_all(&lock), Ok(Evicted::default()));
    assert!(folders(root).is_empty() && !order_path(root, "shaders").exists());
    assert!(root.join("shaders-other").exists(), "not a generation's name");
}
