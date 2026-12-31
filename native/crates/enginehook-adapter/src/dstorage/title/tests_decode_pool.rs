//! The one-shot zlib inflate of a known-size destination.

use libdeflater::Decompressor;

use super::{INFLATE_FAILED, INFLATE_SIZE, inflate_exact};

fn zlib(raw: &[u8]) -> Vec<u8> {
    let mut packed = vec![0u8; zlib_rs::compress_bound(raw.len())];
    let (packed, code) = zlib_rs::compress_slice(&mut packed, raw, zlib_rs::DeflateConfig::default());
    assert_eq!(code, zlib_rs::ReturnCode::Ok);
    packed.to_vec()
}

fn sample() -> Vec<u8> {
    (0..70_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8 & 0x3F).collect()
}

#[test]
fn a_stream_fills_its_exact_destination() {
    let raw = sample();
    let mut out = vec![0u8; raw.len()];
    assert_eq!(inflate_exact(&mut Decompressor::new(), &zlib(&raw), &mut out), Ok(()));
    assert_eq!(out, raw);
}

#[test]
fn bytes_after_the_stream_are_not_read() {
    let raw = sample();
    let mut packed = zlib(&raw);
    packed.extend_from_slice(&[0xAB; 37]);
    let mut out = vec![0u8; raw.len()];
    assert_eq!(inflate_exact(&mut Decompressor::new(), &packed, &mut out), Ok(()));
    assert_eq!(out, raw);
}

#[test]
fn a_short_stream_or_a_small_destination_is_a_size_refusal() {
    let raw = sample();
    let packed = zlib(&raw);
    let mut larger = vec![0u8; raw.len() + 1];
    assert_eq!(inflate_exact(&mut Decompressor::new(), &packed, &mut larger), Err(INFLATE_SIZE));
    let mut smaller = vec![0u8; raw.len() - 1];
    assert_eq!(inflate_exact(&mut Decompressor::new(), &packed, &mut smaller), Err(INFLATE_SIZE));
}

#[test]
fn a_corrupt_stream_is_an_inflate_refusal() {
    let raw = sample();
    let mut packed = zlib(&raw);
    let adler = packed.len() - 1;
    packed[adler] ^= 0xFF;
    let mut out = vec![0u8; raw.len()];
    assert_eq!(inflate_exact(&mut Decompressor::new(), &packed, &mut out), Err(INFLATE_FAILED));
    assert_eq!(inflate_exact(&mut Decompressor::new(), &[0x12, 0x34, 0, 0, 0, 0, 0], &mut out), Err(INFLATE_FAILED));
}

// VINT 2026-12-30. BCPack intermediate sizes aren't in the request.
#[test]
fn packed_length_comes_from_the_checked_stream() {
    let mut decoder = super::Decoder::default();
    let raw = sample();
    let mut stream = zlib(&raw);
    assert_eq!(decoder.packed(&stream, 128).unwrap(), raw);
    assert_eq!(decoder.packed(&zlib(&raw[..16]), 160).unwrap(), &raw[..16]);
    assert!(decoder.packed(&stream[..stream.len()-2], raw.len()).is_err());
    *stream.last_mut().unwrap() ^= 1;
    assert!(decoder.packed(&stream, raw.len()).is_err());
}

#[test]
fn one_decompressor_serves_many_streams() {
    let mut decompressor = Decompressor::new();
    for len in [1usize, 4096, 65_536, 70_000] {
        let raw = &sample()[..len];
        let mut out = vec![0u8; len];
        assert_eq!(inflate_exact(&mut decompressor, &zlib(raw), &mut out), Ok(()));
        assert_eq!(out, raw);
    }
}
