use super::*;

const ID: u128 = 0xABCD;

fn key(n: u8) -> RowKey {
    [n; 16]
}

fn row(n: u8, info: &'static [u8]) -> Vec<u8> {
    Row { kind: 1, info, blob: Some((BlobId(u128::from(n)), 100)) }.encode(&key(n))
}

fn refusal(n: u8, why: &'static [u8]) -> Vec<u8> {
    Row { kind: 3, info: why, blob: None }.encode(&key(n))
}

fn filled(root: &Path, payloads: &[Vec<u8>]) {
    let (mut file, _) = open(root, ID, |_, _| true).unwrap();
    file.append(payloads.iter().map(Vec::as_slice)).unwrap();
}

fn finished(stamp: &str) -> Vec<u8> {
    note(FINISHED, stamp.as_bytes())
}

#[test]
fn rows_refusals_and_notes_come_back_and_the_last_holds() {
    let dir = tempfile::tempdir().unwrap();
    filled(dir.path(), &[row(1, b"old"), refusal(2, b"no rule"), note("samplers", b"abc"), row(1, b"new"), finished("s1")]);
    let (_, table) = open(dir.path(), ID, |_, _| true).unwrap();
    assert_eq!(table.get(&key(1)), Some(Row { kind: 1, info: b"new", blob: Some((BlobId(1), 100)) }));
    assert_eq!(table.get(&key(2)), Some(Row { kind: 3, info: b"no rule", blob: None }));
    assert_eq!((table.len(), table.note("samplers"), table.get(&key(3))), (2, Some(&b"abc"[..]), None));
    assert!(table.finished("s1") && !table.finished("s2"));
}

/// The stages whose blobs are gone are made again, and nothing says the set is
/// whole.
#[test]
fn a_row_without_its_blob_is_left_out_and_the_set_is_not_finished() {
    let dir = tempfile::tempdir().unwrap();
    filled(dir.path(), &[row(1, b""), row(2, b""), refusal(3, b"x"), finished("s")]);
    let (file, table) = open(dir.path(), ID, |blob, _| blob != BlobId(2)).unwrap();
    assert!(table.get(&key(1)).is_some() && table.get(&key(2)).is_none() && table.get(&key(3)).is_some());
    assert!(!table.finished("s"));
    drop(file);
    // The file says so too.
    let on_disk = read(dir.path(), ID).unwrap().unwrap();
    assert!(!on_disk.finished("s"));
    assert_eq!(on_disk.blobs.into_keys().collect::<Vec<_>>(), [key(1)]);
}

#[test]
fn a_damaged_record_ends_finished_and_a_cut_tail_before_it_too() {
    let dir = tempfile::tempdir().unwrap();
    let all = [row(1, b""), row(2, b""), note("samplers", b"abc"), finished("s")];
    filled(dir.path(), &all);
    let path = path_of(dir.path(), ID);
    let whole = std::fs::read(&path).unwrap();
    assert!(read(dir.path(), ID).unwrap().unwrap().finished("s"));
    let mut damaged = whole.clone();
    damaged[log_file::HEADER + 20] ^= 1;
    for bytes in [damaged, whole[..whole.len() - 1].to_vec()] {
        std::fs::write(&path, bytes).unwrap();
        let set = read(dir.path(), ID).unwrap().unwrap();
        assert!(!set.finished("s") && set.note("samplers") == Some(b"abc"));
        let (_, table) = open(dir.path(), ID, |_, _| true).unwrap();
        assert!(!table.finished("s") && table.get(&key(2)).is_some());
    }
}

#[test]
fn a_file_of_repeats_is_written_anew_with_the_records_of_a_newer_program() {
    let dir = tempfile::tempdir().unwrap();
    let mut all = vec![vec![99, 1, 2, 3], finished("s")];
    all.extend((0..10).map(|_| row(1, b"x")));
    filled(dir.path(), &all);
    let (_, table) = open(dir.path(), ID, |_, _| true).unwrap();
    assert_eq!((table.records, table.live()), (3, 3));
    assert_eq!(table.unread, [[99, 1, 2, 3]]);
    assert!(table.finished("s"), "nothing was lost");
}

#[test]
fn a_set_is_not_read_as_another_and_all_are_listed() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(list(dir.path()).unwrap(), []);
    filled(dir.path(), &[row(1, b"")]);
    std::fs::copy(path_of(dir.path(), ID), path_of(dir.path(), 7)).unwrap();
    std::fs::write(dir.path().join(FOLDER).join("readme.txt"), b"mine").unwrap();
    assert!(read(dir.path(), 7).unwrap().is_none(), "renamed by hand");
    assert!(read(dir.path(), 8).unwrap().is_none());
    assert_eq!(list(dir.path()).unwrap().iter().map(|(id, _)| *id).collect::<Vec<_>>(), [7, ID]);
}
