use super::*;

const HEAD: Header = Header { magic: *b"EHTEST\0\0", version: 1, belongs: 7 };

fn all(contents: &Contents) -> Vec<Vec<u8>> {
    contents.payloads().map(<[u8]>::to_vec).collect()
}

fn held(path: &Path) -> Contents {
    match read(path, &HEAD).unwrap() {
        Found::Held(contents) => contents,
        other => panic!("{other:?}"),
    }
}

fn payloads() -> Vec<Vec<u8>> {
    [1usize, 30, 3, 90].iter().map(|n| (0..*n).map(|k| (k % 251) as u8 + 1).collect()).collect()
}

/// The file of [`payloads`] and where each record ends.
fn file(dir: &Path) -> (PathBuf, Vec<u8>, Vec<usize>) {
    let path = dir.join("one.log");
    let mut ends = vec![HEADER];
    let (mut log, empty) = LogFile::open(&path, &HEAD).unwrap();
    assert_eq!(empty.payloads().len(), 0);
    for payload in payloads() {
        log.append([payload.as_slice()]).unwrap();
        ends.push(ends[ends.len() - 1] + records::FRAME + payload.len());
    }
    log.sync().unwrap();
    drop(log);
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(bytes.len(), *ends.last().unwrap());
    (path, bytes, ends)
}

/// A process killed, or a PC stopped, at any byte: what was whole stays, and
/// the next record goes right behind it.
#[test]
fn a_cut_or_a_zeroed_tail_at_any_byte_keeps_every_record_before_it() {
    let dir = tempfile::tempdir().unwrap();
    let (path, bytes, ends) = file(dir.path());
    for at in HEADER..bytes.len() {
        let whole = ends.iter().filter(|end| **end <= at).count() - 1;
        let mut zeroed = bytes.clone();
        zeroed[at..].fill(0);
        // Zeros may also be more than was written: the file grows by sectors.
        let longer = [&bytes[..at], &[0; 5000]].concat();
        for broken in [bytes[..at].to_vec(), zeroed, longer] {
            std::fs::write(&path, &broken).unwrap();
            let (mut log, found) = LogFile::open(&path, &HEAD).unwrap();
            // A last byte that was zero anyway lost nothing: none here is.
            assert_eq!(all(&found), payloads()[..whole], "byte {at} of {}", broken.len());
            assert_eq!(std::fs::metadata(&path).unwrap().len() as usize, ends[whole]);
            log.append([&b"new"[..]]).unwrap();
            drop(log);
            let mut now = payloads()[..whole].to_vec();
            now.push(b"new".to_vec());
            assert_eq!(all(&held(&path)), now, "byte {at}");
        }
    }
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1, "no copy is left behind");
}

#[test]
fn a_tail_of_zeros_is_told_from_a_cut_one() {
    let dir = tempfile::tempdir().unwrap();
    let (path, bytes, _) = file(dir.path());
    std::fs::write(&path, [&bytes[..], &[0; 4096]].concat()).unwrap();
    let found = held(&path);
    assert_eq!((found.tail, found.zeroed, found.damaged), (4096, true, 0));
    std::fs::write(&path, &bytes[..bytes.len() - 1]).unwrap();
    let found = held(&path);
    assert!(found.tail > 0 && !found.zeroed);
}

#[test]
fn zeros_between_records_cost_only_the_records_they_cover() {
    let dir = tempfile::tempdir().unwrap();
    let (path, mut bytes, ends) = file(dir.path());
    bytes[ends[1]..ends[2]].fill(0);
    std::fs::write(&path, &bytes).unwrap();
    let (_, found) = LogFile::open(&path, &HEAD).unwrap();
    let mut left = payloads();
    left.remove(1);
    assert_eq!(all(&found), left);
    assert!(!found.whole() && found.tail == 0);
}

#[test]
fn a_file_with_another_header_is_put_aside_and_never_read() {
    let dir = tempfile::tempdir().unwrap();
    let (path, bytes, _) = file(dir.path());
    let others = [Header { version: 2, ..HEAD }, Header { belongs: 8, ..HEAD }, Header { magic: *b"EHOTHER\0", ..HEAD }];
    for (n, other) in others.iter().enumerate() {
        std::fs::write(&path, &bytes).unwrap();
        assert!(matches!(read(&path, other).unwrap(), Found::Other));
        let (_, found) = LogFile::open(&path, other).unwrap();
        assert_eq!(found.payloads().len(), 0);
        let aside = dir.path().join(if n == 0 { "one.log.old".into() } else { format!("one.log.old{}", n + 1) });
        assert_eq!(std::fs::read(aside).unwrap(), bytes, "whole, and over nothing");
    }
}

#[test]
fn a_file_of_zeros_starts_anew_and_leaves_nothing_aside() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("one.log");
    for len in [0, 10, 9000] {
        std::fs::write(&path, vec![0; len]).unwrap();
        assert!(matches!(read(&path, &HEAD).unwrap(), Found::Zeroed));
        LogFile::open(&path, &HEAD).unwrap().0.append([&b"x"[..]]).unwrap();
        assert_eq!(all(&held(&path)), [b"x"]);
    }
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

#[cfg(windows)]
#[test]
fn a_second_writer_is_refused_and_a_reader_is_not() {
    let dir = tempfile::tempdir().unwrap();
    let (path, ..) = file(dir.path());
    let one = LogFile::open(&path, &HEAD).unwrap();
    assert_eq!(LogFile::open(&path, &HEAD).unwrap_err().kind(), ErrorKind::ResourceBusy);
    assert_eq!(all(&held(&path)), payloads());
    drop(one);
    LogFile::open(&path, &HEAD).unwrap();
}

#[test]
fn a_rewrite_leaves_only_what_it_was_given() {
    let dir = tempfile::tempdir().unwrap();
    let (path, ..) = file(dir.path());
    rewrite(&path, &HEAD, [&b"one"[..], b"two"]).unwrap();
    assert_eq!(all(&held(&path)), [b"one", b"two"]);
    assert!(!worth_rewriting(0, 0) && !worth_rewriting(9, 6) && worth_rewriting(9, 5));
}
