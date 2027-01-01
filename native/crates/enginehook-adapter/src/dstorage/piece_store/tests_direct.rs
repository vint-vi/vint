// VINT, 2026-12-30. The catalog is the only permission for an original range.
use super::*;
use super::super::gpu::direct_load;
use crate::dstorage::title::request::{Codec, Read};
use enginehook_contract::plan::{Dst, StoredCodec};

fn source_tree() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    fs::create_dir(root.path().join("nested")).unwrap();
    fs::write(root.path().join("a.rpf"), [1; 12]).unwrap();
    fs::write(root.path().join("nested/b.TTPF"), [2; 36]).unwrap();
    root
}

#[test]
fn all_sources_match_the_title_identity_and_must_fit() {
    let root = source_tree();
    let catalog = Catalog::scan(root.path(), true).unwrap();
    let archive = convert::archives(root.path()).pop().unwrap();
    let texture = stamp::stores(root.path()).pop().unwrap();
    assert_eq!(catalog.archives(), [archive.identity]);
    assert_eq!(catalog.source(archive.identity, 8, 4).unwrap().path, archive.path);
    assert_eq!(catalog.source(texture.identity, 0, 36).unwrap().relative, "nested\\b.TTPF");
    assert_eq!(catalog.source(archive.identity, 8, 5).err(), Some(RANGE));
    assert_eq!(catalog.source(texture.identity, u64::MAX, 1).err(), Some(RANGE));
    assert_eq!(catalog.source(texture.identity, 0, 0).err(), Some(RANGE));
    assert_eq!(catalog.source(0, 0, 1).err(), Some(CHANGED));
    assert!(File::options().write(true).open(&archive.path).is_err(), "an update cannot replace an active archive");
    let text = catalog.stamp("image").unwrap();
    assert_eq!(current_stamp(root.path(), "image").unwrap(), text);
    assert_ne!(current_stamp(root.path(), "another").unwrap(), text);
    drop(catalog);
    fs::write(root.path().join("nested/b.TTPF"), [3; 40]).unwrap();
    let updated = current_stamp(root.path(), "image").unwrap();
    assert_ne!(updated, text);
    fs::write(archive.path, [4; 8]).unwrap();
    assert_ne!(current_stamp(root.path(), "image").unwrap(), updated);
}

#[test]
fn only_supported_buffer_loads_keep_the_archive_offset() {
    let mut read = Read { codec: Codec::Zlib, source_size: 64, offset: 500, destination: std::ptr::dangling_mut(), destination_size: 80 };
    let load = direct_load(&read, 12, 200).unwrap();
    assert_eq!((load.file, load.offset, load.stored_len, load.raw_len), (12, 500, 64, 80));
    assert_eq!((load.dst, load.codec), (Dst::Buffer { offset: 200 }, StoredCodec::Zlib));
    read.codec = Codec::Plain;
    assert_eq!(direct_load(&read, 0, 0), Err(pieces::ENTRY_SHAPE));
    read.destination_size = 64;
    assert_eq!(direct_load(&read, 0, 0).unwrap().codec, StoredCodec::Plain);
    read.codec = Codec::Lz4;
    assert_eq!(direct_load(&read, 0, 0), Err(pieces::ENTRY_SHAPE));
}

#[test]
fn a_valid_checksum_cannot_make_a_truncated_bvh_table_ready() {
    let root = source_tree();
    let output = tempfile::tempdir().unwrap();
    let cache = output.path();
    let catalog = Catalog::scan(root.path(), false).unwrap();
    let text = catalog.stamp("test").unwrap();
    let id = catalog.archives()[0];
    let store = AssetStore::open_write(cache, KIND, &identity()).unwrap();
    store.put_wait(pieces::facts_key(id), pieces::KIND_FACTS, 1, vec![0]).unwrap();
    store.finish().unwrap();
    let mark = store.dir().join(STAMP);
    fs::write(&mark, &text).unwrap();
    drop(store);

    assert!(!finished(cache, &text));
    assert_eq!(fs::read_to_string(&mark).unwrap(), text, "inspection is read-only");
    assert!(install(cache, root.path(), &text).is_err());
    assert!(!mark.exists(), "play invalidates damaged facts for the next preparation");
}

#[test]
fn only_finished_facts_count_and_interruption_keeps_them() {
    let root = source_tree();
    let output = tempfile::tempdir().unwrap();
    let cache = output.path();
    let text = current_stamp(root.path(), "test").unwrap();
    let id = Catalog::scan(root.path(), false).unwrap().archives()[0];
    let cancel = AtomicBool::new(true);
    assert_eq!(prepare(cache, root.path(), &[], "test", 1, &cancel, &|_,_,_,_,_| {}), Err(CANCELLED));
    cancel.store(false, Ordering::Relaxed);
    let file = File::open(root.path().join("a.rpf")).unwrap();
    let store = AssetStore::open_write(cache, KIND, &identity()).unwrap();
    facts::convert(&store, &file, id, &[], 1, &cancel, &|_, _| {}).unwrap();
    drop(store);
    assert!(!finished(cache, &text));
    let store = AssetStore::open_write(cache, KIND, &identity()).unwrap();
    assert_eq!(facts::kept(&store, id, &[]), Some(0));
    store.finish().unwrap();
    assert!(!finished(cache, &text));
    fs::write(store.dir().join(STAMP), &text).unwrap();
    drop(store);
    assert!(finished(cache, &text));
    assert!(!finished(cache, "other"));
    let data = cache.join(KIND).join("store.data");
    let mut bytes = fs::read(&data).unwrap();
    bytes[0] ^= 1;
    fs::write(&data, &bytes).unwrap();
    assert!(!finished(cache, &text), "a bad facts checksum must prompt preparation");
    bytes[0] ^= 1;
    fs::write(&data, &bytes).unwrap();
    assert!(finished(cache, &text));
    let manifest = cache.join(KIND).join("store.manifest");
    let mut damaged = fs::read(&manifest).unwrap();
    *damaged.last_mut().unwrap() ^= 1;
    fs::write(&manifest, &damaged).unwrap();
    assert!(!finished(cache, &text), "a corrupted manifest cannot declare the catalog ready");
    *damaged.last_mut().unwrap() ^= 1;
    fs::write(&manifest, damaged).unwrap();
    assert!(finished(cache, &text));
    assert!(!cache.join("pieces").exists() && !cache.join("assets").exists());
    fs::write(root.path().join("a.rpf"), [8, 9]).unwrap();
    assert_eq!(install(cache, root.path(), &text), Err(CHANGED));
}

#[test]
#[ignore = "requires the original game, idle Full store, and separate private Direct cache"]
fn direct_facts_match_full() {
    use super::super::tests_direct_oracle::input;
    let title = input("VINT_DIRECT_TITLE");
    let full = input("VINT_DIRECT_FULL");
    let cache = input("VINT_DIRECT_CACHE");
    assert!(!cache.join("assets").exists() && !cache.join("pieces").exists() && !cache.join(KIND).exists());
    let image = fs::read(title.join("game_scarlett_master.exe")).unwrap();
    let hash = blake3::hash(&image).to_hex().to_string();
    let start = std::time::Instant::now();
    let text = prepare(&cache, &title, &image, &hash, 8, &AtomicBool::new(false), &|_,_,_,_,_| {}).unwrap();
    eprintln!("facts preparation {:.3}s", start.elapsed().as_secs_f64());
    assert!(finished(&cache, &text));
    let dir = enginehook_cache::kind_dir(&full, pieces::STORE_KIND, &pieces::identity()).unwrap();
    let old = AssetStore::open_inspect(&dir).unwrap();
    let direct = AssetStore::open_inspect(&cache.join(KIND)).unwrap();
    let ids = Catalog::scan(&title, false).unwrap().archives();
    assert_eq!(direct.len(), ids.len());
    let (mut expected, mut actual) = (Vec::new(), Vec::new());
    for id in &ids {
        for (store, bytes) in [(&old, &mut expected), (&direct, &mut actual)] {
            assert_eq!(store.read_stored(pieces::facts_key(*id), bytes).unwrap().unwrap().kind, pieces::KIND_FACTS);
        }
        assert!(expected == actual, "facts mismatch for {id:016x}");
    }
    eprintln!("all {} facts entries matched: {} bytes", ids.len(), direct.data_path().metadata().unwrap().len());
    drop(direct);
    install(&cache, &title, &text).unwrap();
    assert!(installed());
}
