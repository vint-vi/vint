//! The count of the driver's files, on files made here.

use super::*;

/// A file of `n` entries, then `tail`.
fn file(n: u32, tail: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0xAA; HEADER as usize];
    for i in 0..n {
        let end = bytes.len() as u64 + 40 + u64::from(i);
        bytes.extend(MARK);
        bytes.extend(u64::from(i).to_le_bytes());
        bytes.extend(end.to_le_bytes());
        bytes.resize(end as usize, 0x55);
    }
    bytes.extend(tail);
    bytes
}

/// The driver's last mark, for `n` entries.
fn footer(n: u8) -> [u8; 40] {
    let mut bytes = [0x11; 40];
    bytes[..4].copy_from_slice(&FOOTER);
    bytes[4..12].copy_from_slice(&u64::from(n).to_le_bytes());
    bytes
}

#[test]
fn only_files_of_the_name_are_counted_and_none_is_written() {
    let dir = tempfile::tempdir().unwrap();
    let go = AtomicBool::new(false);
    for (name, n) in [("0a0b0c0d.x.1.0.parc", 3), ("0A0B0C0D.x.2.0.parc", 0), ("ffffffff.x.1.0.parc", 9), ("0a0b0c0d.x.1.0.tmp", 9)] {
        std::fs::write(dir.path().join(name), file(n, &[0; 64])).unwrap();
    }
    let mut counts: Vec<usize> = files_of(dir.path(), "0a0b0c0d", &go).unwrap().iter().map(|f| f.entries).collect();
    counts.sort_unstable();
    assert_eq!(counts, [0, 3]);
    assert_eq!(std::fs::read(dir.path().join("0a0b0c0d.x.1.0.parc")).unwrap(), file(3, &[0; 64]));
    assert!(files_of(&dir.path().join("none"), "0a0b0c0d", &go).unwrap().is_empty());
}

#[test]
fn another_layout_is_an_error_and_a_stop_ends_the_count() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.parc");
    let count = |bytes: &[u8], stop: bool| {
        std::fs::write(&path, bytes).unwrap();
        entries_of(&path, &AtomicBool::new(stop)).map_err(|e| e.kind())
    };
    assert_eq!(count(&file(5, &footer(5)), false), Ok(5));
    assert_eq!(count(&file(5, &footer(6)), false), Err(io::ErrorKind::InvalidData), "the driver counts another number");
    assert_eq!(count(&file(5, &[]), false), Ok(5), "a file with nothing after its last entry");
    assert_eq!(count(&file(5, &[7; 64]), false), Err(io::ErrorKind::InvalidData));
    let mut past_the_end = file(1, &[]);
    past_the_end.truncate(HEADER as usize + 30);
    assert_eq!(count(&past_the_end, false), Err(io::ErrorKind::InvalidData));
    assert_eq!(count(&file(5, &[]), true), Err(io::ErrorKind::Interrupted));
}

#[test]
fn a_table_doubles_past_each_power_of_two_and_a_new_cache_needs_the_second() {
    let of = |entries| DriverFile { name: String::new(), entries };
    for (entries, over, extra) in [(0, false, 0), (69_951, false, 0), (131_072, false, 0), (131_073, true, 2), (262_145, true, 6)] {
        assert_eq!((of(entries).over(), of(entries).extra_ram()), (over, extra * INDEX_BYTES), "{entries}");
    }
}
