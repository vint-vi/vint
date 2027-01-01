use std::path::{Path, PathBuf};

use crate::copies::{Alone, Kind, Place, list};
use crate::import::*;
use crate::store::{self, Source};
use crate::title_rules::{DATA_BLOB, HEADER_BLOB, Refused, TYPE_SETTINGS, TYPE_STORY, made_up};

/// The player the saves of these tests are of.
const USER: u64 = 0x0009_0000_0000_0001;

fn alone() -> Alone {
    Alone::with_the_data_folder_locked()
}

/// Writes a save as a store of the versioned layout has it.
pub(super) fn versioned(tree: &Path, name: &str, number: u64, header: &[u8], data: &[u8], more: &[(&str, &[u8])]) -> PathBuf {
    let dir = store::container_dir(tree, name);
    std::fs::create_dir_all(&dir).unwrap();
    let mut blobs = vec![(DATA_BLOB, Source::Data(data)), (HEADER_BLOB, Source::Data(header))];
    blobs.extend(more.iter().map(|(blob, bytes)| (*blob, Source::Data(bytes))));
    store::commit(&dir, number, name, name, &blobs).unwrap();
    dir
}

/// Our title's folder after a first start, and its container folder.
pub(super) fn ours(data: &Path) -> (Place, PathBuf) {
    let place = Place::of(data, "7952987A");
    let tree = place.title.join("saves").join(format!("{USER:016X}")).join("00000000-0000-0000-0000-00007952987a");
    std::fs::create_dir_all(&tree).unwrap();
    (place, tree)
}

pub(super) fn blobs_of(tree: &Path, name: &str) -> (u64, Vec<u8>, Vec<u8>) {
    let version = store::current_named(&store::container_dir(tree, name), name).unwrap().unwrap();
    (version.highest, std::fs::read(version.blob(1)).unwrap(), std::fs::read(version.blob(0)).unwrap())
}

#[test]
fn a_source_is_read_in_both_layouts_and_judged_by_the_titles_rules() {
    let tmp = tempfile::tempdir().unwrap();
    let tree = tmp.path().join("larp/data/7952987A/saves/0009000000000001/cfg");
    let (header, data) = made_up("SARC0000", TYPE_STORY, "First Steps", 1_798_798_830, &[1; 40]);
    versioned(&tree, "SARC0000", 7, &header, &data, &[("~mods/x", b"extra")]);
    let (bad_header, mut bad) = made_up("SARC0001", TYPE_STORY, "Cut", 5, &[2; 40]);
    bad.truncate(bad.len() - 8);
    versioned(&tree, "SARC0001", 1, &bad_header, &bad, &[]);
    // The older layout: escaped names, a `.display` file.
    let (h2, d2) = made_up("SettingsProfileSettings", TYPE_SETTINGS, "Profile Settings", 6, b"{}");
    let flat = tree.join("SettingsProfileSettings");
    std::fs::create_dir_all(&flat).unwrap();
    std::fs::write(flat.join("Save%20Game%20Data"), &d2).unwrap();
    std::fs::write(flat.join("Save%20Game%20Header"), &h2).unwrap();
    std::fs::write(flat.join(".display"), "Profile Settings").unwrap();
    // Not saves: a staging folder, a folder moved aside, a file.
    std::fs::create_dir_all(tree.join("SARC0002~0000000000000000/v1")).unwrap();
    std::fs::create_dir_all(tree.join("SARC0003~f3ad35e1a05a7da0.damaged-1")).unwrap();

    let before: Vec<_> = walk(tmp.path());
    assert_eq!(trees(tmp.path()), vec![tree.clone()]);
    assert_eq!(usual_places(tmp.path()), vec![("larp", tree.clone())]);
    let found = scan(&tree);
    assert_eq!(found.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["SARC0000", "SARC0001", "SettingsProfileSettings"]);
    assert_eq!(found[0].verdict.as_ref().unwrap().title, "First Steps");
    assert_eq!(found[0].others, 1);
    assert_eq!(found[1].verdict, Err(Refused::DataLength));
    assert!(found[2].settings() && !found[0].settings());
    assert_eq!(found[2].display, "Profile Settings");
    assert_eq!(walk(tmp.path()), before, "a source is only read");
}

/// Every file under `dir` with its length.
fn walk(dir: &Path) -> Vec<(PathBuf, u64)> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        if entry.file_type().unwrap().is_dir() {
            out.push((entry.path(), 0));
            out.extend(walk(&entry.path()));
        } else {
            out.push((entry.path(), entry.metadata().unwrap().len()));
        }
    }
    out.sort();
    out
}

#[test]
fn incomplete_slots_are_occupied_and_an_exhausted_slot_is_readable() {
    let tmp = tempfile::tempdir().unwrap();
    let tree = tmp.path();
    let names = ["SARC0000".to_owned(), "SARC0001".to_owned()];
    let slot = store::container_dir(tree, &names[0]);
    std::fs::create_dir_all(slot.join("v1")).unwrap();
    std::fs::create_dir(tree.join(&names[1])).unwrap();
    std::fs::write(tree.join(&names[1]).join(".display"), "Mine").unwrap();
    assert_eq!(in_use(tree, &names), names);

    let (header, data) = made_up(&names[0], TYPE_STORY, "Mine", 50, &[9; 40]);
    versioned(tree, &names[0], 2, &header, &data, &[]);
    std::fs::create_dir(slot.join(format!("v{}", u64::MAX))).unwrap();
    assert!(store::to_replace(&slot).is_err());
    assert_eq!(blobs_of(tree, &names[0]), (u64::MAX, header, data));
}

#[cfg(any(unix, windows))]
#[test]
fn replace_refuses_linked_destinations_before_writing_any_slot() {
    let tmp = tempfile::tempdir().unwrap();
    let (place, tree) = ours(&tmp.path().join("data"));
    let source = tmp.path().join("other");
    let names = ["SARC0005".to_owned(), "SARC0000".to_owned()];
    for name in &names {
        let (header, data) = made_up(name, TYPE_STORY, "Theirs", 100, &[1; 40]);
        versioned(&source, name, 1, &header, &data, &[]);
    }
    let (header, data) = made_up(&names[1], TYPE_STORY, "Mine", 50, &[9; 40]);
    let slot = versioned(&tree, &names[1], 2, &header, &data, &[]);
    let old = tree.join(&names[1]);
    std::fs::create_dir(&old).unwrap();
    std::fs::write(old.join(".display"), "Mine").unwrap();
    let outside = tmp.path().join("outside");
    for link in [tree.parent().unwrap(), &slot, &old] {
        std::fs::rename(link, &outside).unwrap();
        #[cfg(windows)]
        assert!(std::process::Command::new("cmd")
            .args(["/d", "/c", "mklink", "/J"])
            .arg(link)
            .arg(&outside)
            .output()
            .unwrap()
            .status
            .success());
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, link).unwrap();
        let result = import(&source, &names, true, &place, USER, "3.0", &alone());
        assert!(
            matches!(result, Err(Refusal::Work(crate::copies::Failed::Disk(_)))),
            "{result:?}"
        );
        assert!(!place.copies.exists());
        #[cfg(windows)]
        std::fs::remove_dir(link).unwrap();
        #[cfg(unix)]
        std::fs::remove_file(link).unwrap();
        std::fs::rename(&outside, link).unwrap();
        assert!(!store::container_dir(&tree, &names[0]).exists());
        assert_eq!(blobs_of(&tree, &names[1]).2, data);
    }
}

#[test]
fn an_import_writes_the_titles_bytes_and_never_over_a_save_unasked() {
    let tmp = tempfile::tempdir().unwrap();
    let source = tmp.path().join("other");
    let (header, data) = made_up("SARC0000", TYPE_STORY, "Theirs", 100, &[1; 40]);
    versioned(&source, "SARC0000", 3, &header, &data, &[("~mods/x", b"extra")]);
    let (h5, d5) = made_up("SARC0005", TYPE_STORY, "Free slot", 101, &[5; 40]);
    versioned(&source, "SARC0005", 1, &h5, &d5, &[]);
    let (hb, mut db) = made_up("SARC0006", TYPE_STORY, "Bad", 102, &[6; 40]);
    db[0x180] ^= 1;
    versioned(&source, "SARC0006", 1, &hb, &db, &[]);

    let data_dir = tmp.path().join("data");
    let place = Place::of(&data_dir, "7952987A");
    let names = |list: &[&str]| list.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>();
    // Before the game's first start there is nowhere to write.
    assert!(matches!(import(&source, &names(&["SARC0005"]), false, &place, USER, "3.0", &alone()), Err(Refusal::NoProfile)));
    let (place, tree) = ours(&data_dir);
    let (mine_header, mine) = made_up("SARC0000", TYPE_STORY, "Mine", 50, &[9; 40]);
    versioned(&tree, "SARC0000", 4, &mine_header, &mine, &[]);

    // A free slot.
    let done = import(&source, &names(&["SARC0005"]), false, &place, USER, "3.0", &alone()).unwrap();
    assert_eq!((done.saves, done.copy), (names(&["SARC0005"]), None));
    assert_eq!(blobs_of(&tree, "SARC0005"), (1, h5.clone(), d5.clone()));
    assert!(store::container_dir(&tree, "SARC0005").join("v1/check").is_file());

    // A slot in use: refused whole, the free one of the same request too.
    std::fs::remove_dir_all(store::container_dir(&tree, "SARC0005")).unwrap();
    let refused = import(&source, &names(&["SARC0005", "SARC0000"]), false, &place, USER, "3.0", &alone()).unwrap_err();
    assert!(matches!(&refused, Refusal::SlotsInUse(slots) if *slots == names(&["SARC0000"])), "{refused}");
    assert_eq!(refused.name(), "import-slot-in-use");
    assert!(!store::container_dir(&tree, "SARC0005").exists());
    assert_eq!(blobs_of(&tree, "SARC0000").2, mine);

    // One save the title would refuse: nothing is written.
    let refused = import(&source, &names(&["SARC0005", "SARC0006"]), true, &place, USER, "3.0", &alone()).unwrap_err();
    assert!(matches!(refused, Refusal::Save(ref name, Refused::DataHash) if name == "SARC0006"), "{refused}");
    assert!(matches!(import(&source, &names(&["SARC0009"]), true, &place, USER, "3.0", &alone()), Err(Refusal::NotFound(_))));
    assert!(!store::container_dir(&tree, "SARC0005").exists());
    assert!(list(&place).is_empty());

    // Replaced when asked: a copy first, then a newer version with their bytes only.
    let done = import(&source, &names(&["SARC0000", "SARC0005"]), true, &place, USER, "3.0", &alone()).unwrap();
    let copies = list(&place);
    assert_eq!((copies.len(), copies[0].kind), (1, Kind::BeforeImport));
    assert_eq!(done.copy.as_deref(), Some(copies[0].name.as_str()));
    assert_eq!(blobs_of(&tree, "SARC0000"), (5, header, data));
    let version = store::current_named(&store::container_dir(&tree, "SARC0000"), "SARC0000").unwrap().unwrap();
    assert_eq!(version.blobs, [DATA_BLOB, HEADER_BLOB], "another program's own blobs are left behind");
    // Their folder is as it was.
    assert_eq!(scan(&source).len(), 3);
    assert!(store::container_dir(&source, "SARC0000").join("v3/2").is_file());
}
