//! The prewarm's staging rules, archive checks and read landing (no device,
//! no cache).

use super::*;

fn id(staging_offset: u64, destination_size: u32) -> ReadId {
    ReadId { archive: 0, offset: 0, source_size: destination_size, destination_size, codec: 0, staging_offset }
}

#[test]
fn the_reads_must_cover_the_image_once() {
    assert_eq!(staging_len(&[id(0, 64), id(64, 64)], 128), Ok(128));
    assert_eq!(staging_len(&[id(64, 64), id(0, 64)], 128), Ok(128), "in any order");
    assert_eq!(staging_len(&[id(0, 64), id(64, 96)], 128), Ok(160), "a read may end past the image");
    assert_eq!(staging_len(&[id(0, 64)], 128), Err(UNCOVERED));
    assert_eq!(staging_len(&[id(0, 64), id(80, 48)], 128), Err(UNCOVERED), "a hole");
    assert_eq!(staging_len(&[id(0, 64), id(32, 96)], 128), Err(OVERLAP));
    assert_eq!(staging_len(&[], 128), Err(UNCOVERED));
}

#[test]
fn only_a_changed_archive_or_key_leaves_the_list() {
    assert!(drops(ARCHIVE_CHANGED) && drops(ARCHIVE_MISSING) && drops(KEY_MISMATCH));
    for kept in [UNCOVERED, OVERLAP, CODEC, ARCHIVE_READ, SIZE, PANICKED, WALK_MISMATCH] {
        assert!(!drops(kept), "{}", kept.name());
    }
}

fn wide(p: &std::path::Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    p.as_os_str().encode_wide().collect()
}

#[test]
fn an_archive_is_read_only_under_the_identity_play_keyed_on() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.rpf");
    std::fs::write(&path, (0..=255u8).collect::<Vec<_>>()).unwrap();
    let archives = Archives::new(wide(dir.path()), 1);
    let (len, written) = crate::dstorage::texture_store::stored::file_stamp(&wide(&path));
    let identity = crate::dstorage::texture_store::stored::archive_identity(&wide(std::path::Path::new("a.rpf")), len, written);
    assert!(archives.open(0, &wide(&path), identity).is_ok());
    assert_eq!(archives.open(0, &wide(&path), identity ^ 1).err(), Some(ARCHIVE_CHANGED));
    assert_eq!(archives.open(0, &wide(&dir.path().join("none.rpf")), 0).err(), Some(ARCHIVE_MISSING));
}

#[test]
fn a_plain_read_lands_at_its_staging_offset() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.rpf");
    let bytes: Vec<u8> = (0..=255u8).collect();
    std::fs::write(&path, &bytes).unwrap();
    let file = std::fs::File::open(&path).unwrap();
    let mut work = Work { staging: vec![0; 32], ..Work::default() };
    let read = ListedRead { id: ReadId { archive: 0, offset: 100, source_size: 16, destination_size: 16, codec: 0, staging_offset: 8 }, path: Vec::new() };
    land(&mut work, &file, &read).unwrap();
    assert_eq!(&work.staging[8..24], &bytes[100..116]);
    assert!(work.staging[..8].iter().chain(&work.staging[24..]).all(|&b| b == 0));
    // Past the archive's end, a plain read of other sizes, an unknown codec.
    let past = ListedRead { id: ReadId { offset: 250, ..read.id }, ..read.clone() };
    assert_eq!(land(&mut work, &file, &past), Err(ARCHIVE_READ));
    let sizes = ListedRead { id: ReadId { source_size: 8, ..read.id }, ..read.clone() };
    assert_eq!(land(&mut work, &file, &sizes), Err(CODEC));
    let unknown = ListedRead { id: ReadId { codec: 0x30, ..read.id }, ..read.clone() };
    assert_eq!(land(&mut work, &file, &unknown), Err(CODEC));
    let outside = ListedRead { id: ReadId { staging_offset: 30, ..read.id }, ..read };
    assert_eq!(land(&mut work, &file, &outside), Err(SIZE));
}

#[test]
fn a_zlib_read_inflates_with_plays_decoder() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("z.rpf");
    // RFC 1950 stream of 16 x 0x41 (stored block).
    let raw = [0x41u8; 16];
    let mut z = vec![0x78, 0x01, 0x01, 16, 0, !16u8, 0xFF];
    z.extend_from_slice(&raw);
    let adler = {
        let (mut a, mut b) = (1u32, 0u32);
        for &x in &raw {
            a = (a + u32::from(x)) % 65521;
            b = (b + a) % 65521;
        }
        (b << 16) | a
    };
    z.extend_from_slice(&adler.to_be_bytes());
    std::fs::write(&path, &z).unwrap();
    let file = std::fs::File::open(&path).unwrap();
    let mut work = Work { staging: vec![0; 16], ..Work::default() };
    let read = ListedRead { id: ReadId { archive: 0, offset: 0, source_size: z.len() as u32, destination_size: 16, codec: 1, staging_offset: 0 }, path: Vec::new() };
    land(&mut work, &file, &read).unwrap();
    assert_eq!(work.staging, raw);
}

#[test]
fn every_codec_code_names_its_codec() {
    for codec in [Codec::Plain, Codec::Zlib, Codec::Bcpack { bc: 1 }, Codec::Bcpack { bc: 7 }, Codec::ZlibBcpack { bc: 3 }] {
        assert_eq!(Codec::of_code(codec.code()), Some(codec));
    }
    assert_eq!(Codec::of_code(0x10), None);
    assert_eq!(Codec::of_code(2), None);
}

/// A unit's bytes ([`staged`]) are all its conversion reads: with every other
/// byte of the image left at zero (its reads not done) the converted unit is
/// the same, so a new unit of a page costs only the reads that hold it.
#[test]
fn a_unit_is_converted_from_its_own_reads_alone() {
    use crate::dstorage::textures::stream::tests::{BC1_1024, BC7_TALL, CUBE_BC7_128, XG_ARRAY, build, cube_record};
    use crate::dstorage::textures::stream::{self, LayoutRecord};
    use crate::dstorage::texture_store::units::{UnitId, coarsest_mip, spans};
    let device = enginehook_contract::test_card::warp().device();
    for pair in [BC1_1024, BC7_TALL, XG_ARRAY, CUBE_BC7_128] {
        let record = if pair == CUBE_BC7_128 { cube_record(pair) } else { LayoutRecord::from_bytes(&build(pair.0, pair.1)) };
        let texture = stream::texture(&record).unwrap();
        let facts = convert_list::Facts::of_desc(&record.desc).unwrap();
        let top = if record.chains() { record.streams() - 1 } else { 0 };
        let size = stream::chain_layout(&texture, top).unwrap().size;
        let full: Vec<u8> = (0..size).map(|i| (i.wrapping_mul(0x9E37_79B9) >> 13) as u8).collect();
        let plan = facts.plan();
        for span in spans(&texture, top, top, texture.desc.mips - 1, coarsest_mip(&record).unwrap()).unwrap() {
            let id = UnitId { first: span.first, count: span.count, top, archive: 0, logical: 0, size: 0, codecs: 0 };
            let unit = Unit { id, key: unit_key(&record.desc, &facts, &id) };
            let listed = Listed { desc: record.desc, facts, top, image: size, units: vec![unit], reads: Vec::new() };
            let (lo, hi) = staged(&listed, &unit).unwrap();
            assert_eq!((lo, hi), (span.lo, span.hi));
            let mut own = vec![0u8; full.len()];
            own[lo as usize..hi as usize].copy_from_slice(&full[lo as usize..hi as usize]);
            let (mut want, mut got) = (Vec::new(), Vec::new());
            ChainSource::new(&plan, &full, top).unwrap().convert(&device, span.first, span.count, &mut want).unwrap();
            ChainSource::new(&plan, &own, top).unwrap().convert(&device, span.first, span.count, &mut got).unwrap();
            assert!(want.iter().any(|&b| b != 0));
            assert!(want == got, "{pair:x?} unit {}..+{}", span.first, span.count);
        }
    }
}

#[test]
fn only_the_reads_that_touch_a_missing_unit_are_done() {
    let wanted = [(0u64, 100u64), (300, 400)];
    let done: Vec<u64> = (0..8).map(|i| i * 64).filter(|&at| needed(&id(at, 64), &wanted)).collect();
    assert_eq!(done, vec![0, 64, 256, 320, 384]);
    assert!(!needed(&id(0, 64), &[]));
}

#[test]
fn texture_readers_are_bounded_and_have_independent_file_positions() {
    use std::io::{Seek, SeekFrom};
    let dir = tempfile::tempdir().unwrap();
    let path = wide(&dir.path().join("split.ttpf"));
    let bytes: Vec<_> = (0..16384usize).map(|i| (i.wrapping_mul(2711) >> 5) as u8).collect();
    std::fs::write(dir.path().join("split.ttpf"), &bytes).unwrap();
    let root = wide(dir.path());
    let identity = file_identity_under(&root, &path);
    for readers in [1, 2, 4, 8] {
        let archives = Archives::new(root.clone(), readers);
        let handles: Vec<_> = (0..32).map(|i| archives.open(i, &path, identity).unwrap()).collect();
        for (i, handle) in handles.iter().enumerate() {
            assert!(Arc::ptr_eq(handle, &handles[i % readers]));
            if i < readers {
                let mut file = handle.as_ref().as_ref().unwrap();
                file.seek(SeekFrom::Start(100 + i as u64)).unwrap();
            }
        }
        for (i, handle) in handles.iter().take(readers).enumerate() {
            let mut file = handle.as_ref().as_ref().unwrap();
            assert_eq!(file.stream_position().unwrap(), 100 + i as u64);
        }
        std::thread::scope(|scope| {
            for (worker, handle) in handles.iter().enumerate() {
                let source = &bytes;
                scope.spawn(move || {
                    let mut buffer = [0; 2048];
                    for request in 0..32 {
                        let offset = (worker * 509 + request * 197) % (source.len() - buffer.len());
                        read_at(handle.as_ref().as_ref().unwrap(), offset as u64, &mut buffer).unwrap();
                        assert_eq!(buffer, source[offset..offset + buffer.len()]);
                    }
                });
            }
        });
    }
}

#[test]
fn split_requests_share_validation_only_within_a_record_and_identity() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("split.ttpf");
    std::fs::write(&file, [4; 128]).unwrap();
    let root = wide(dir.path());
    let path = wide(&file);
    let archive = file_identity_under(&root, &path);
    let archives = Archives::new(root, 4);
    let read = ListedRead { path, id: ReadId { archive, ..id(0, 32) } };
    let mut reads = vec![read; 8];
    let handles = archives.for_record(1, &reads).unwrap();
    assert!(handles.iter().all(|file| Arc::ptr_eq(file, &handles[0])));
    reads[7].id.archive ^= 1;
    assert_eq!(archives.for_record(1, &reads).err(), Some(ARCHIVE_CHANGED));
    reads[7].id.archive = archive;
    std::fs::write(file, [9; 64]).unwrap();
    assert_eq!(archives.for_record(1, &reads).err(), Some(ARCHIVE_CHANGED));
    assert_eq!(archives.for_record(2, &reads).err(), Some(ARCHIVE_CHANGED));
}
