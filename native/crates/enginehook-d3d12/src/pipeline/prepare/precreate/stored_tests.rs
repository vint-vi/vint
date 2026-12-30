//! The list in the pipeline logs: the import of an earlier version's files and
//! the extra lists. No device.

use windows::Win32::Graphics::Direct3D12::D3D12_PIPELINE_STATE_FLAG_NONE;

use super::*;
use crate::pipeline::prepare::precreate::list::{Compute, Root};

fn compute(n: u8) -> Record {
    Record::Compute(Compute { name: u128::from(n), root: 9, cs: [n; 32], node_mask: 0, flags: D3D12_PIPELINE_STATE_FLAG_NONE })
}

fn root(key: u128) -> Record {
    Record::Root(Root { key, node_mask: 0, blob: vec![1, 2, 3] })
}

/// A record kind no build has yet.
fn newer(n: u8) -> Vec<u8> {
    let mut bytes = list::encode(&compute(n));
    bytes[0] = 0x7E;
    bytes
}

fn frames(payloads: &[Vec<u8>]) -> Vec<u8> {
    payloads.iter().flat_map(|bytes| list::frame(bytes)).collect()
}

struct Cache(tempfile::TempDir);

impl Cache {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(LIST_KIND)).unwrap();
        Self(dir)
    }

    fn root(&self) -> &Path {
        self.0.path()
    }

    fn folder(&self) -> PathBuf {
        stage_store::folder(self.root())
    }

    fn old(&self, name: &str) -> PathBuf {
        old_folder(self.root()).join(name)
    }

    fn write(&self, name: &str, records: &[Record]) {
        std::fs::write(self.old(name), merge::file_bytes(LIST_IDENTITY, records)).unwrap();
    }

    /// A start: what it lists.
    fn open(&self) -> List {
        let (writer, mut opened) = Writer::open(&self.folder(), None).unwrap();
        open(self.root(), &self.folder(), &writer, &mut opened)
    }

    fn raw(&self) -> (Vec<Id>, usize, bool) {
        let recipes = Recipes::read(&self.folder()).unwrap();
        let list = of(&recipes);
        (list.records.iter().map(Record::id).collect(), list.unread.len(), recipes.marked(IMPORTED))
    }
}

fn ids(records: &[Record]) -> Vec<Id> {
    records.iter().map(Record::id).collect()
}

#[test]
fn an_earlier_versions_file_is_taken_over_once_and_left() {
    let cache = Cache::new();
    let mut bad = list::frame(&list::encode(&compute(7)));
    bad[20] ^= 0x55;
    let file = [merge::file_bytes(LIST_IDENTITY, &[root(9), compute(1)]), bad, frames(&[newer(3), list::encode(&compute(1)), list::encode(&compute(6))])].concat();
    std::fs::write(cache.old(list::FILE), &file).unwrap();

    let looked = read(cache.root()).unwrap();
    let list = cache.open();
    assert_eq!(list.ids, looked.ids, "who only looks sees the same before the import");
    assert_eq!(list.ids.len(), 3);
    let raw = (ids(&[root(9), compute(1), compute(6)]), 1, true);
    assert_eq!(cache.raw(), raw);
    assert_eq!(std::fs::read(cache.old(list::FILE)).unwrap(), file);

    // Once: what an earlier version adds later is not looked at.
    cache.write(list::FILE, &[compute(5)]);
    assert_eq!(cache.open().ids, list.ids);
    assert_eq!(read(cache.root()).unwrap().ids, list.ids);
    assert_eq!(cache.raw(), raw);
}

#[test]
fn an_import_that_was_stopped_is_done_again_without_repeats() {
    let cache = Cache::new();
    std::fs::write(cache.old(list::FILE), [merge::file_bytes(LIST_IDENTITY, &[root(9), compute(1), compute(2)]), frames(&[newer(3)])].concat()).unwrap();
    let (writer, _) = Writer::open(&cache.folder(), None).unwrap();
    add(&writer, &[root(9), compute(1)], &[newer(3)]);
    drop(writer);
    assert_eq!(read(cache.root()).unwrap().records.len(), 3);
    cache.open();
    assert_eq!(cache.raw(), (ids(&[root(9), compute(1), compute(2)]), 1, true));
}

#[test]
fn a_file_that_cannot_be_read_is_asked_again_at_the_next_start() {
    use std::os::windows::fs::OpenOptionsExt;
    let cache = Cache::new();
    cache.write(list::FILE, &[compute(1)]);
    let lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(cache.old(list::FILE)).unwrap();
    assert!(read(cache.root()).is_err(), "not an empty list");
    assert!(cache.open().records.is_empty());
    assert!(!cache.raw().2);
    drop(lock);
    assert_eq!(cache.open().records.len(), 1);
    assert!(cache.raw().2);
}

#[test]
fn a_file_of_another_identity_is_left_alone() {
    let cache = Cache::new();
    let bytes = merge::file_bytes("translation-keyed/0", &[compute(1)]);
    std::fs::write(cache.old(list::FILE), &bytes).unwrap();
    assert!(cache.open().records.is_empty());
    assert_eq!(std::fs::read(cache.old(list::FILE)).unwrap(), bytes);
}

#[test]
fn union_keeps_base_order_and_drops_duplicates() {
    let (all, added) = merge::union(vec![compute(1), root(1)], vec![compute(2), compute(1), root(1), root(2)]);
    assert_eq!(added, 2);
    assert_eq!(ids(&all), ids(&[compute(1), root(1), compute(2), root(2)]));
    // Another name does not make a new entry.
    let Record::Compute(c) = compute(1) else { unreachable!() };
    assert_eq!(merge::union(vec![compute(1)], vec![Record::Compute(Compute { name: 77, ..c })]).1, 0);
}

#[test]
fn extra_lists_are_added_in_name_order_and_once() {
    let cache = Cache::new();
    assert_eq!(merge_extras(cache.root(), None).unwrap(), Merged::default());
    assert!(!cache.folder().exists(), "without extras nothing is made");
    cache.write(list::FILE, &[compute(1), root(1)]);
    cache.open();
    cache.write("b.pso-list", &[compute(3), compute(1)]);
    let mut torn = [merge::file_bytes(LIST_IDENTITY, &[compute(2), root(1)]), frames(&[newer(8), list::encode(&compute(4))])].concat();
    torn.truncate(torn.len() - 5);
    std::fs::write(cache.old("a.pso-list"), torn).unwrap();
    std::fs::write(cache.old("old.pso-list"), merge::file_bytes("translation-keyed/0", &[compute(6)])).unwrap();
    std::fs::write(cache.old("notes.txt"), b"ignored").unwrap();
    let merged = merge_extras(cache.root(), None).unwrap();
    assert_eq!(merged, Merged { extras: 3, refused: 1, added: 3, total: 4 });
    let raw = (ids(&[compute(1), root(1), compute(2), compute(3)]), 1, true);
    assert_eq!(cache.raw(), raw);
    assert_eq!(merge_extras(cache.root(), None).unwrap().added, 0);
    assert_eq!(cache.raw(), raw);
}

#[test]
fn another_machines_log_is_an_extra_list() {
    let (cache, other) = (Cache::new(), Cache::new());
    other.write(list::FILE, &[compute(1), compute(2)]);
    other.open();
    std::fs::copy(other.folder().join(enginehook_cache::pipeline_logs::RECIPES_FILE), cache.old("other.pso-list")).unwrap();
    assert_eq!(merge_extras(cache.root(), None).unwrap(), Merged { extras: 1, refused: 0, added: 2, total: 2 });
    assert_eq!(cache.raw(), (ids(&[compute(1), compute(2)]), 0, false), "its marks are not taken");
}

#[test]
fn extra_lists_added_before_the_import_do_not_hide_the_old_list() {
    let cache = Cache::new();
    cache.write(list::FILE, &[compute(1)]);
    cache.write("x.pso-list", &[compute(2), compute(1)]);
    assert_eq!(merge_extras(cache.root(), None).unwrap().added, 2);
    cache.open();
    assert_eq!(cache.raw().0, ids(&[compute(2), compute(1)]));
}
