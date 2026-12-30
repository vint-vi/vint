use super::*;
use enginehook_formats::rpf9::toc::{Piece, Resource as Entry};
use std::sync::atomic::AtomicBool;

const OBJECTS: usize = 0x1000;

/// The objects part of a resource with structures of these sizes.
fn objects(sizes: &[u64]) -> Vec<u8> {
    let mut b = vec![0u8; OBJECTS];
    b[0x10..0x12].copy_from_slice(&(sizes.len() as u16).to_le_bytes());
    b[0x18..0x20].copy_from_slice(&0x5000_0100u64.to_le_bytes());
    b[0x20..0x28].copy_from_slice(&0x6000_0000u64.to_le_bytes());
    for (i, s) in sizes.iter().enumerate() {
        b[0x100 + i * 8..0x108 + i * 8].copy_from_slice(&s.to_le_bytes());
    }
    b
}

/// An archive-like file with one resource: its objects part in one piece, its
/// GPU part cut at `cuts`.
pub(in crate::dstorage::piece_store) fn archive(path: &std::path::Path, objects: &[u8], gpu: &[u8], cuts: &[usize]) -> Vec<Located> {
    use libdeflater::{CompressionLvl, Compressor};
    let of = Entry { objects: objects.len() as u32, gpu: gpu.len() as u32, stored: 0, offset: 0, file_type: 0x0F };
    let mut parts = vec![(Class::Objects, objects)];
    let ends = cuts.iter().copied().chain([gpu.len()]);
    parts.extend(std::iter::once(0).chain(cuts.iter().copied()).zip(ends).map(|(a, b)| (Class::Gpu, &gpu[a..b])));
    let mut c = Compressor::new(CompressionLvl::default());
    let (mut file, mut out, mut logical) = (vec![0u8; 16], Vec::new(), 0u64);
    for (class, raw) in parts {
        let mut z = vec![0u8; c.zlib_compress_bound(raw.len())];
        let len = c.zlib_compress(raw, &mut z).unwrap();
        out.push(Located { offset: file.len() as u64, piece: Piece { source: len as u32, pad: 0, destination: raw.len() as u32, codec: CODEC_ZLIB }, class, logical, resource: Some(of) });
        logical += raw.len() as u64;
        file.extend_from_slice(&z[..len]);
    }
    std::fs::write(path, file).unwrap();
    out
}

/// Two structures, 0x1000 and 0x800 bytes; the second's header is cut in two.
pub(in crate::dstorage::piece_store) fn two() -> (Vec<u8>, Vec<u8>, [usize; 2]) {
    let mut gpu = vec![0xEEu8; 0x1800];
    for (at, end, size, header, word) in [(0usize, 0x1100u64, 0x1000u64, 0x100usize, 0x0100_0000u32), (0x1000, 0x900, 0x800, 0x100, 0x0104_0000)] {
        gpu[at + 0x20..at + 0x28].copy_from_slice(&end.to_le_bytes());
        gpu[at + 0x28..at + 0x30].copy_from_slice(&size.to_le_bytes());
        gpu[at + header..at + header + 4].copy_from_slice(&word.to_le_bytes());
    }
    (objects(&[0x1000, 0x800]), gpu, [0x900, 0x1102])
}

#[test]
fn an_archive_gives_one_entry_that_play_reads_back() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.rpf");
    let (objects, gpu, cuts) = two();
    let pieces = archive(&path, &objects, &gpu, &cuts);
    let mut resources = Vec::new();
    pieces.iter().chain(&pieces).for_each(|l| group(&mut resources, *l));
    assert_eq!(resources, [pieces.clone(), pieces.clone()], "a piece at the start of an entry begins the next resource");
    let file = std::fs::File::open(&path).unwrap();
    let identity = crate::dstorage::piece_store::pieces::identity();
    let store = AssetStore::open_write(dir.path(), crate::dstorage::piece_store::pieces::STORE_KIND, &identity).unwrap();
    let go = AtomicBool::new(false);
    assert_eq!(convert(&store, &file, 9, &resources, 2, &go, &|_, _| {}), Ok(4));
    assert_eq!(convert(&store, &file, 10, &[], 2, &go, &|_, _| {}), Ok(0), "an archive without any has an entry too");
    go.store(true, Ordering::Relaxed);
    assert_eq!(convert(&store, &file, 11, &resources, 2, &go, &|_, _| {}), Err(CANCELLED));
    store.finish().unwrap();
    drop(store);
    let store = AssetStore::open_read(dir.path(), crate::dstorage::piece_store::pieces::STORE_KIND, &identity).unwrap();
    let table = read(&store, vec![9, 10]).unwrap();
    assert_eq!(table.len(), (1, 2), "the same bytes twice are one resource");
    let (row, first) = table.find(9, pieces[1].offset).unwrap();
    assert!(first && table.find(9, pieces[3].offset) == Some((row, false)) && table.find(9, pieces[0].offset).is_none());
    let second = table.record(row, 0x1000).unwrap();
    assert_eq!((second.header, second.size, second.word), (0x100, 0x800, 0x0104_0000));
    assert_eq!(read(&store, vec![9, 11]).err(), Some(table::TABLE), "an archive without an entry");
}

#[test]
fn a_resource_the_conversion_does_not_know_stops_it_by_name() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.rpf");
    let (mut objects, gpu, cuts) = two();
    objects[0x20] = 1;
    let pieces = archive(&path, &objects, &gpu, &cuts);
    let file = std::fs::File::open(&path).unwrap();
    let mut inflater = Decompressor::new();
    assert_eq!(resource(&file, &pieces, &mut inflater).unwrap_err().name(), "packed-bvh-gpu-pointer");
    assert_eq!(resource(&file, &pieces[..1], &mut inflater), Err(PIECES), "no GPU part");
    let store = AssetStore::open_write(dir.path(), crate::dstorage::piece_store::pieces::STORE_KIND, &crate::dstorage::piece_store::pieces::identity()).unwrap();
    let r = convert(&store, &file, 9, &[pieces], 1, &AtomicBool::new(false), &|_, _| {});
    assert_eq!(r.unwrap_err().name(), "packed-bvh-gpu-pointer");
    assert!(!store.contains(facts_key(9)), "nothing half made is stored");
}
