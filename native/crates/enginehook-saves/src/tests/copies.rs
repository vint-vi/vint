use std::path::Path;

use crate::copies::*;

fn alone() -> Alone {
    Alone::with_the_data_folder_locked()
}

fn put(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A title's folder whose every file holds `generation`.
fn fill(place: &Place, generation: &str) {
    put(&place.title.join("saves/U/C/Player~1/v1/0"), generation);
    put(&place.title.join("saves/U/C/Player~1/v1/manifest"), generation);
    put(&place.title.join("storage/settings/settings.xml"), generation);
}

/// What the title's folder holds now: one generation in every file, and
/// nothing a restore staged.
fn generation(place: &Place) -> String {
    let read = |file: &str| std::fs::read_to_string(place.title.join(file)).unwrap();
    let all = [read("saves/U/C/Player~1/v1/0"), read("saves/U/C/Player~1/v1/manifest"), read("storage/settings/settings.xml")];
    assert!(all.iter().all(|text| *text == all[0]), "one generation in every file: {all:?}");
    let left: Vec<_> = std::fs::read_dir(&place.title).unwrap().flatten().map(|e| e.file_name().into_string().unwrap()).filter(|n| n.contains('.')).collect();
    assert!(left.is_empty(), "nothing staged is left: {left:?}");
    all[0].clone()
}

fn unfinished(place: &Place) -> Vec<String> {
    let entries = std::fs::read_dir(&place.copies).into_iter().flatten().flatten();
    entries.map(|e| e.file_name().into_string().unwrap()).filter(|n| n.ends_with(".new") || n.ends_with(".gone")).collect()
}

#[test]
fn the_stamp_is_the_date_in_utc() {
    assert_eq!(stamp(0), "19700101-000000");
    assert_eq!(stamp(1_798_798_830), "20270101-102030");
    assert_eq!(stamp(951_782_400), "20000229-000000");
}

#[test]
fn a_copy_is_listed_and_put_back_after_a_copy_of_what_was_there() {
    let tmp = tempfile::tempdir().unwrap();
    let place = Place::of(tmp.path(), "7952987A");
    assert!(matches!(make(&place, Kind::Manual, "3.0", &alone()), Err(Failed::NothingToCopy)));
    fill(&place, "one");
    // Staging of the save store is no part of a copy.
    put(&place.title.join("saves/U/C/Player~1/v2.new/0"), "half");
    let copy = make(&place, Kind::Manual, "3.0", &alone()).unwrap();
    assert_eq!((copy.kind, copy.files, copy.bytes, copy.program.as_str()), (Kind::Manual, 3, 9, "3.0"));
    assert_eq!(list(&place), vec![copy.clone()]);

    fill(&place, "two");
    let before = restore(&place, &copy.name, "3.0", &alone()).unwrap().unwrap();
    assert_eq!(generation(&place), "one");
    assert_eq!(before.kind, Kind::BeforeRestore);
    // And back again: the state before the restore was kept.
    restore(&place, &before.name, "3.0", &alone()).unwrap();
    assert_eq!(generation(&place), "two");
    assert!(unfinished(&place).is_empty());
}

#[test]
fn a_copy_that_is_not_whole_is_not_put_back() {
    let tmp = tempfile::tempdir().unwrap();
    let place = Place::of(tmp.path(), "7952987A");
    fill(&place, "one");
    let copy = make(&place, Kind::Manual, "3.0", &alone()).unwrap();
    fill(&place, "two");
    std::fs::write(place.copies.join(&copy.name).join("storage/settings/settings.xml"), "o").unwrap();
    assert!(matches!(restore(&place, &copy.name, "3.0", &alone()), Err(Failed::CopyDamaged)));
    assert!(matches!(restore(&place, "20200101-000000-manual", "3.0", &alone()), Err(Failed::NoSuchCopy)));
    assert!(matches!(restore(&place, "..", "3.0", &alone()), Err(Failed::NoSuchCopy)));
    assert_eq!(generation(&place), "two");
    assert_eq!(list(&place).len(), 1, "no copy was made for a restore that did not begin");
}

#[test]
fn restore_only_stages_files_found_in_the_selected_copy() {
    let tmp = tempfile::tempdir().unwrap();
    let place = Place::of(tmp.path(), "7952987A");
    fill(&place, "old");
    let copy = make(&place, Kind::Manual, "3.0", &alone()).unwrap();
    let dir = place.copies.join(&copy.name);
    fill(&place, "new");

    let info = dir.join("copy.txt");
    let original = std::fs::read_to_string(&info).unwrap();
    put(&dir.join("other"), "old");
    for path in ["saves/../other", "other", "saves/U/C/Player~1/v1/0"] {
        put(&info, &original.replace("storage/settings/settings.xml", path));
        assert!(matches!(restore(&place, &copy.name, "3.0", &alone()), Err(Failed::CopyDamaged)));
    }
    put(&info, &original);
    std::fs::create_dir(place.copies.join("nested")).unwrap();
    let nested = format!("nested/{}", copy.name);
    std::fs::rename(dir, place.copies.join(&nested)).unwrap();
    assert!(matches!(restore(&place, &nested, "3.0", &alone()), Err(Failed::NoSuchCopy)));
    assert_eq!(generation(&place), "new");
    assert!(list(&place).is_empty(), "no restore reached the backup step");
}

/// A restore cut after each of its steps, as a crash would: after the next
/// start's `settle` the saves are all the old ones or all the new ones.
#[test]
fn a_restore_cut_at_any_step_leaves_all_old_or_all_new() {
    let mut ended = false;
    let mut seen = std::collections::BTreeSet::new();
    for cut in 0..40 {
        let tmp = tempfile::tempdir().unwrap();
        let place = Place::of(tmp.path(), "7952987A");
        fill(&place, "old");
        let copy = make(&place, Kind::Manual, "3.0", &alone()).unwrap();
        fill(&place, "new");
        CUT_AFTER.set(Some(cut));
        let done = restore(&place, &copy.name, "3.0", &alone());
        CUT_AFTER.set(None);
        settle(&place, &alone()).unwrap();
        let now = generation(&place);
        assert!(now == "old" || now == "new", "cut {cut}: {now}");
        assert!(unfinished(&place).is_empty(), "cut {cut}");
        assert!(list(&place).iter().any(|c| c.name == copy.name), "cut {cut}: the copy itself stays");
        seen.insert(now.clone());
        if done.is_ok() {
            assert_eq!(now, "old", "an uncut restore put the copy back");
            ended = true;
            break;
        }
    }
    assert!(ended, "the restore has fewer than 40 steps");
    assert_eq!(seen.len(), 2, "cuts before the mark keep the new saves, cuts after it end with the old ones");
}

#[test]
fn a_copy_cut_at_any_step_is_no_copy() {
    for cut in 0..4 {
        let tmp = tempfile::tempdir().unwrap();
        let place = Place::of(tmp.path(), "7952987A");
        fill(&place, "one");
        CUT_AFTER.set(Some(cut));
        let done = make(&place, Kind::Manual, "3.0", &alone());
        CUT_AFTER.set(None);
        settle(&place, &alone()).unwrap();
        assert!(unfinished(&place).is_empty());
        // The last cut is after the rename: the copy is whole.
        assert_eq!(list(&place).len(), usize::from(cut == 3), "cut {cut}");
        assert!(done.is_err());
        assert_eq!(generation(&place), "one");
    }
}

#[test]
fn only_automatic_copies_past_the_bound_go() {
    let tmp = tempfile::tempdir().unwrap();
    let place = Place::of(tmp.path(), "7952987A");
    fill(&place, "one");
    let manual = make(&place, Kind::Manual, "3.0", &alone()).unwrap();
    let mut made = Vec::new();
    for _ in 0..AUTO_KEEP + 2 {
        made.push(make(&place, Kind::BeforeImport, "3.0", &alone()).unwrap().name);
    }
    made.sort();
    let gone = prune(&place, &alone());
    assert_eq!(gone.len(), 2);
    assert!(gone.iter().all(|name| made[..2].contains(name)), "the oldest go: {gone:?}");
    let left = list(&place);
    assert_eq!(left.len(), AUTO_KEEP + 1);
    assert!(left.iter().any(|c| c.name == manual.name));
    assert!(prune(&place, &alone()).is_empty());
    delete(&place, &manual.name, &alone()).unwrap();
    assert!(matches!(delete(&place, &manual.name, &alone()), Err(Failed::NoSuchCopy)));
}

#[test]
fn another_version_of_the_program_copies_the_saves_once() {
    let tmp = tempfile::tempdir().unwrap();
    let place = Place::of(tmp.path(), "7952987A");
    // No save yet: nothing to copy, and the version is remembered.
    assert!(before_new_version(&place, "3.0", &alone()).unwrap().is_none());
    fill(&place, "one");
    assert!(before_new_version(&place, "3.0", &alone()).unwrap().is_none());
    let copy = before_new_version(&place, "3.1", &alone()).unwrap().unwrap();
    assert_eq!((copy.kind, copy.program.as_str()), (Kind::NewVersion, "3.1"));
    assert!(before_new_version(&place, "3.1", &alone()).unwrap().is_none());
    assert_eq!(list(&place).len(), 1);
}
