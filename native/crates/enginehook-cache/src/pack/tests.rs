use std::sync::Arc;

use super::*;

#[test]
fn append_then_read() {
    let dir = tempfile::tempdir().unwrap();
    let p = Packs::open(dir.path(), 1 << 20).unwrap();
    let (a, ao) = p.append(b"hello").unwrap();
    let (b, bo) = p.append(b"world!").unwrap();
    assert_eq!((a, ao, b, bo), (0, 0, 0, 5));
    let mut buf = [0u8; 6];
    p.write_out().unwrap();
    p.read_at(b, bo, &mut buf).unwrap();
    assert_eq!(&buf, b"world!");
}

#[test]
fn read_into_replaces_the_buffer_and_leaves_it_empty_on_a_short_read() {
    let dir = tempfile::tempdir().unwrap();
    let p = Packs::open(dir.path(), 1 << 20).unwrap();
    let data: Vec<u8> = (0..70_000u32).map(|i| (i * 7 + 3) as u8).collect();
    p.append(b"head").unwrap();
    let (pack, at) = p.append(&data).unwrap();
    p.write_out().unwrap();
    for mut buf in [Vec::new(), vec![0xff; 10], vec![0xff; 100_000]] {
        p.read_into(pack, at, data.len(), &mut buf).unwrap();
        assert_eq!(buf, data);
        p.read_into(pack, at, 0, &mut buf).unwrap();
        assert!(buf.is_empty());
        buf.extend_from_slice(b"old");
        assert_eq!(p.read_into(pack, at, data.len() + 1, &mut buf), Err(CACHE_IO));
        assert!(buf.is_empty());
    }
    assert_eq!(p.read_into(7, 0, 1, &mut Vec::new()), Err(CACHE_PACK_MISSING));
}

#[test]
fn rolls_over_at_the_roll_size() {
    let dir = tempfile::tempdir().unwrap();
    let p = Packs::open(dir.path(), 16).unwrap();
    let (a, _) = p.append(&[1; 10]).unwrap();
    let (b, bo) = p.append(&[2; 10]).unwrap();
    let (c, co) = p.append(&[3; 40]).unwrap(); // larger than a pack: its own pack
    assert_eq!((a, b, bo, c, co), (0, 1, 0, 2, 0));
    assert_eq!(p.pack_count(), 3);
    p.write_out().unwrap();
    assert!(dir.path().join("data-002.pak").exists());
    let mut buf = [0u8; 10];
    p.read_at(1, 0, &mut buf).unwrap();
    assert_eq!(buf, [2; 10]);
}

#[test]
fn reopen_seals_earlier_packs_and_appends_to_a_new_one() {
    let dir = tempfile::tempdir().unwrap();
    {
        let p = Packs::open(dir.path(), 16).unwrap();
        p.append(&[1; 10]).unwrap();
        p.append(&[2; 10]).unwrap();
        p.write_out().unwrap();
    }
    let p = Packs::open(dir.path(), 16).unwrap();
    assert_eq!(p.pack_count(), 2);
    assert!(p.sealed(0) && p.sealed(1));
    // Pack 1 had room, but an earlier process's pack is never written again.
    assert_eq!(p.append(&[3; 4]).unwrap(), (2, 0));
    assert!(!p.sealed(2));
}

#[test]
fn missing_pack_and_short_read_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let p = Packs::open(dir.path(), 1 << 20).unwrap();
    p.append(b"abc").unwrap();
    p.write_out().unwrap();
    let mut buf = [0u8; 8];
    assert_eq!(p.read_at(7, 0, &mut buf), Err(CACHE_PACK_MISSING));
    assert_eq!(p.read_at(0, 0, &mut buf), Err(CACHE_IO));
}

#[test]
fn concurrent_positional_reads() {
    let dir = tempfile::tempdir().unwrap();
    let p = Arc::new(Packs::open(dir.path(), 1 << 20).unwrap());
    let mut spots = Vec::new();
    for n in 0u8..64 {
        let (pack, off) = p.append(&[n; 100]).unwrap();
        spots.push((pack, off, n));
    }
    p.write_out().unwrap();
    let spots = Arc::new(spots);
    let threads: Vec<_> = (0..8)
        .map(|t| {
            let (p, spots) = (p.clone(), spots.clone());
            std::thread::spawn(move || {
                for i in 0..2000 {
                    let (pack, off, n) = spots[(i * 7 + t) % spots.len()];
                    let mut buf = [0u8; 100];
                    p.read_at(pack, off, &mut buf).unwrap();
                    assert!(buf.iter().all(|b| *b == n));
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
}

/// Appends gather in one chunk: nothing reaches the file before `write_out`,
/// which writes every gathered entry with one call.
#[test]
fn appends_are_coalesced_into_one_write() {
    let dir = tempfile::tempdir().unwrap();
    let p = Packs::open(dir.path(), 1 << 20).unwrap();
    for n in 0u8..100 {
        assert_eq!(p.append(&[n; 50]).unwrap(), (0, u64::from(n) * 50));
    }
    assert_eq!(p.buffered(), 5000);
    assert_eq!(std::fs::metadata(dir.path().join("data-000.pak")).unwrap().len(), 0);
    p.write_out().unwrap();
    assert_eq!(p.buffered(), 0);
    assert_eq!(std::fs::metadata(dir.path().join("data-000.pak")).unwrap().len(), 5000);
    let mut buf = [0u8; 50];
    p.read_at(0, 50 * 99, &mut buf).unwrap();
    assert_eq!(buf, [99; 50]);
}

/// A roll writes out the chunk of the pack it leaves, so buffered entries
/// land in the pack they were positioned in, and `sync` writes out the rest.
#[test]
fn coalesced_appends_roll_packs_at_the_roll_size() {
    let dir = tempfile::tempdir().unwrap();
    let p = Packs::open(dir.path(), 100).unwrap();
    let mut spots = Vec::new();
    for n in 0u8..25 {
        spots.push((n, p.append(&[n; 30]).unwrap()));
    }
    p.sync().unwrap();
    // Three 30-byte entries fit a 100-byte pack.
    assert_eq!(p.pack_count(), 9);
    for (n, (pack, off)) in spots {
        assert_eq!((u64::from(pack), off), (u64::from(n) / 3, u64::from(n % 3) * 30));
        let mut buf = [0u8; 30];
        p.read_at(pack, off, &mut buf).unwrap();
        assert_eq!(buf, [n; 30]);
    }
    for id in 0..8u64 {
        assert_eq!(std::fs::metadata(dir.path().join(format!("data-{id:03}.pak"))).unwrap().len(), 90);
    }
}
