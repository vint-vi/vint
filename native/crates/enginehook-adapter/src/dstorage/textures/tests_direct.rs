//! VINT, 2026-12-31. Captured reads without title pointers or a GPU.

use super::*;
use crate::dstorage::textures::stream::{self, StreamPlan, tests::*};

fn plain(at: u64, len: u32) -> ReadId {
    ReadId { archive: 1, offset: 1, source_size: len, destination_size: len, codec: 0, staging_offset: at }
}

#[test]
fn every_upgrade_covers_its_units_including_partial_arrays_and_padded_cubes() {
    for pair in [BC1_1024, BC7_TALL, XG_ARRAY, XG_BC7_1024, CUBE_BC7_128] {
        let r = if pair == CUBE_BC7_128 { cube_record(pair) } else { LayoutRecord::from_bytes(&build(pair.0, pair.1)) };
        let shape = stream::texture(&r).unwrap();
        for tag in 0..r.streams() {
            for state in tag + 1..=r.streams() {
                let StreamPlan::Read { read, .. } = stream::plan(&r, &shape, tag, state).unwrap() else { panic!("upgrade") };
                let image = stream::chain_layout(&shape, read.top).unwrap().size as usize;
                let window = image.max(read.end(&r) as usize);
                let units = spans(&shape, read.top, read.first_mip, read.last_mip, coarsest_mip(&r).unwrap()).unwrap();
                let mut ids: Vec<_> = read.submits(&r).map(|s| plain(s.dest, s.size as u32)).collect();
                assert_eq!(validate(&mut ids, &units, image, window), Ok(false), "{pair:?} {tag} -> {state}");
            }
        }
    }
}

#[test]
fn gaps_overlaps_mixed_sources_bad_bounds_and_codecs_stop_before_issue() {
    let units = [Span { first: 1, count: 1, lo: 2, hi: 6 }];
    let check = |mut reads: [ReadId; 2]| validate(&mut reads, &units, 6, 8);
    let first = plain(2, 2);
    assert_eq!(check([ReadId { codec: 0x27, ..plain(4, 4) }, first]), Ok(true));
    for bad in [plain(6, 2), plain(5, 2), plain(3, 2), plain(4, 5), plain(u64::MAX, 2), ReadId { archive: 2, ..plain(4, 2) }] {
        assert_eq!(check([first, bad]), Err(READ_STAGING));
    }
    for bad in [ReadId { codec: 2, ..plain(4, 2) }, ReadId { source_size: 1, ..plain(4, 2) }] {
        assert_eq!(check([first, bad]), Err(CODEC));
    }
}

#[test]
fn rebased_decode_checks_source_and_destination_and_preserves_other_mips() {
    let mut packed = [0u8; 64];
    let (z, code) = zlib_rs::compress_slice(&mut packed, b"DATA", zlib_rs::DeflateConfig::default());
    assert_eq!(code, zlib_rs::ReturnCode::Ok);
    let id = ReadId { codec: 1, source_size: z.len() as u32, ..plain(1, 4) };
    let mut out = *b"......";
    let mut decoder = Decoder::default();
    decode_into(&mut decoder, &id, z, &mut out).unwrap();
    assert_eq!(&out, b".DATA.");
    assert_eq!(decode_into(&mut decoder, &id, &z[1..], &mut out), Err(CODEC));
    assert_eq!(decode_into(&mut decoder, &id, z, &mut out[..4]), Err(READ_STAGING));
    let too_large = ReadId { destination_size: 5, ..id };
    assert_eq!(decode_into(&mut decoder, &too_large, z, &mut out), Err(crate::dstorage::title::decode_pool::INFLATE_SIZE));
}

#[test]
fn batch_shares_only_pending_units_and_can_replay_after_release() {
    use std::io::Write;
    let mut file = tempfile::tempfile().unwrap();
    file.write_all(b"~ABC!").unwrap();
    let inputs = vec![Input { id: plain(0, 4), file: &file }];
    let batch = Batch { inputs, image: 3, window: 4, pending: Mutex::new((2, None)) };
    let a = AtomicBool::new(false);
    let b = AtomicBool::new(false);
    for unit in [&a, &a] {
        batch.with_image(unit, |image| { assert_eq!(image, b"ABC"); Ok(()) }).unwrap();
        let state = batch.pending.lock().unwrap();
        assert_eq!(state.0, 1);
        assert!(state.1.is_some());
    }
    for unit in [&b, &a, &b] {
        batch.with_image(unit, |image| { assert_eq!(image, b"ABC"); Ok(()) }).unwrap();
        let state = batch.pending.lock().unwrap();
        assert_eq!(state.0, 0);
        assert!(state.1.is_none());
    }
    file.set_len(2).unwrap();
    assert_eq!(batch.with_image(&b, |_| panic!("short source")), Err(convert::ARCHIVE_IO));
    assert!(Shared::reserve(SHARE_BYTES + 1).is_none());
}
