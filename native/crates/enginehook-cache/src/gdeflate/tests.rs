use std::path::Path;

use super::*;
use crate::{Cache, Config, Identity, Key, decode};

/// Where the signed DirectStorage 1.4 binaries are on this machine: found by
/// the build script (`build_workspace.rs`). They come with the first build of
/// the program.
const DLL_DIR: &str = env!("DSTORAGE_TEST_DIR");

fn codec(level: Level) -> GDeflate {
    GDeflate::load(Path::new(DLL_DIR), 1, level)
        .unwrap_or_else(|r| panic!("DirectStorage DLL missing at {DLL_DIR}: {r}. `cargo build` downloads it"))
}

fn random(n: usize) -> Vec<u8> {
    let mut x = 0x9E37_79B9_7F4A_7C15u64;
    (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 24) as u8
        })
        .collect()
}

fn blocks(n: usize) -> Vec<u8> {
    let pat = [0x11u8, 0x22, 0x33, 0x44, 0xF0, 0x0F, 0xAA, 0x55, 0, 0, 0, 0, 1, 2, 3, 4];
    (0..n).map(|i| pat[i % 16]).collect()
}

fn samples() -> Vec<Vec<u8>> {
    let mut v = vec![Vec::new(), vec![7], vec![0; 100]];
    for n in [64 * 1024, 64 * 1024 + 1, (1 << 20) + 12_345] {
        v.push(random(n));
        v.push(vec![0; n]);
        v.push(blocks(n));
    }
    v
}

#[test]
fn round_trip_all_shapes() {
    let c = codec(Level::Default);
    for raw in samples() {
        let mut stored = Vec::new();
        c.compress(&raw, &mut stored).unwrap();
        let mut back = Vec::new();
        c.decompress_cpu(&stored, raw.len(), &mut back).unwrap();
        assert_eq!(back, raw, "len {}", raw.len());
    }
}

#[test]
fn best_ratio_round_trips_and_is_not_larger() {
    let d = codec(Level::Default);
    let b = codec(Level::BestRatio);
    let raw = blocks(1 << 20);
    let (mut sd, mut sb) = (Vec::new(), Vec::new());
    d.compress(&raw, &mut sd).unwrap();
    b.compress(&raw, &mut sb).unwrap();
    assert!(sb.len() <= sd.len());
    let mut back = Vec::new();
    d.decompress_cpu(&sb, raw.len(), &mut back).unwrap();
    assert_eq!(back, raw);
}

#[test]
fn empty_input_is_empty_stored() {
    let c = codec(Level::Default);
    let mut stored = Vec::new();
    c.compress(&[], &mut stored).unwrap();
    assert!(stored.is_empty());
    let mut back = Vec::new();
    c.decompress_cpu(&[], 0, &mut back).unwrap();
    assert!(back.is_empty());
    assert_eq!(c.decompress_cpu(&[], 1, &mut back).unwrap_err(), CACHE_ENTRY_CORRUPT);
}

#[test]
fn appends_to_existing_output() {
    let c = codec(Level::Default);
    let raw = blocks(5000);
    let mut stored = vec![9, 9];
    c.compress(&raw, &mut stored).unwrap();
    let mut back = vec![1];
    c.decompress_cpu(&stored[2..], raw.len(), &mut back).unwrap();
    assert_eq!(&back[1..], &raw[..]);
}

#[test]
fn corrupted_or_wrong_length_is_refused_not_served() {
    let c = codec(Level::Default);
    let raw = random(200_000);
    let mut stored = Vec::new();
    c.compress(&raw, &mut stored).unwrap();
    let mut back = Vec::new();
    assert_eq!(c.decompress_cpu(&stored, raw.len() + 1, &mut back).unwrap_err(), CACHE_ENTRY_CORRUPT);
    assert!(back.is_empty());
    let mut bad = stored.clone();
    for b in bad.iter_mut().take(64) {
        *b ^= 0xFF;
    }
    back.clear();
    match c.decompress_cpu(&bad, raw.len(), &mut back) {
        Err(r) => assert_eq!(r, CACHE_ENTRY_CORRUPT),
        Ok(()) => assert_ne!(back, raw, "corruption went unnoticed"),
    }
}

#[test]
fn missing_dll_is_named_refusal() {
    let dir = tempfile::tempdir().unwrap();
    let r = GDeflate::load(dir.path(), 1, Level::Default).err().unwrap();
    assert_eq!(r, GDEFLATE_UNAVAILABLE);
}

#[test]
fn shared_across_threads() {
    let c = std::sync::Arc::new(codec(Level::Fastest));
    let hs: Vec<_> = (0..4)
        .map(|t| {
            let c = c.clone();
            std::thread::spawn(move || {
                let raw = blocks(100_000 + t);
                let mut s = Vec::new();
                c.compress(&raw, &mut s).unwrap();
                let mut b = Vec::new();
                c.decompress_cpu(&s, raw.len(), &mut b).unwrap();
                assert_eq!(b, raw);
            })
        })
        .collect();
    for h in hs {
        h.join().unwrap();
    }
}

#[test]
fn end_to_end_through_cache() {
    let c = codec(Level::Default);
    let root = tempfile::tempdir().unwrap();
    let id = Identity { image_hash: "img".into(), producer: "t".into(), producer_version: "1".into() };
    let cache = Cache::open(root.path(), "assets", &id, Config::default()).unwrap();
    let raw = blocks(300_000);
    let mut stored = Vec::new();
    c.compress(&raw, &mut stored).unwrap();
    let key = Key::new(1, 4096, raw.len() as u32, c.id()).unwrap();
    cache.put(key, 1, raw.len() as u32, stored).unwrap();
    cache.flush().unwrap();
    let mut read = Vec::new();
    let e = cache.read_stored(key, &mut read).unwrap().unwrap();
    let mut out = Vec::new();
    decode(&c, key, &read, e.raw_len as usize, &mut out).unwrap();
    assert_eq!(out, raw);
    let wrong = Key::new(1, 4096, raw.len() as u32, 2).unwrap();
    assert!(decode(&c, wrong, &read, raw.len(), &mut Vec::new()).is_err());
}

/// The codec's id, method order and level values are the vendored header's.
#[test]
fn the_codec_is_declared_as_in_the_header() {
    use std::mem::offset_of;
    use windows::core::IUnknown_Vtbl;
    let path = Path::new(DLL_DIR).join("../../include/dstorage.h");
    let header = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let (_, codec) = header.split_once("DECLARE_INTERFACE_IID_(IDStorageCompressionCodec, IUnknown, \"").unwrap();
    let (codec, _) = codec.split_once("\n};").unwrap();
    assert!(codec.starts_with(&format!("{:?}\"", IDStorageCompressionCodec::IID).to_lowercase()));
    let there: Vec<&str> = codec.split("STDMETHODCALLTYPE ").skip(1).filter_map(|m| m.split('(').next()).collect();
    assert_eq!(there, ["CompressBuffer", "DecompressBuffer", "CompressBufferBound"]);
    let slots = [
        offset_of!(IDStorageCompressionCodec_Vtbl, CompressBuffer),
        offset_of!(IDStorageCompressionCodec_Vtbl, DecompressBuffer),
        offset_of!(IDStorageCompressionCodec_Vtbl, CompressBufferBound),
    ];
    assert_eq!(slots, [0, 1, 2].map(|i| size_of::<IUnknown_Vtbl>() + i * size_of::<usize>()));
    for (name, ours) in [
        ("DSTORAGE_COMPRESSION_FASTEST", Level::Fastest as i32),
        ("DSTORAGE_COMPRESSION_DEFAULT", Level::Default as i32),
        ("DSTORAGE_COMPRESSION_BEST_RATIO", Level::BestRatio as i32),
        ("DSTORAGE_COMPRESSION_FORMAT_GDEFLATE", i32::from(FORMAT_GDEFLATE)),
    ] {
        let line = header.lines().find_map(|l| l.trim().strip_prefix(name)).unwrap_or_else(|| panic!("no {name}"));
        assert_eq!(line.trim_matches([' ', '=', ',']), ours.to_string(), "{name}");
    }
}

// VINT, 2026-12-30. A preparation resumed across encoder changes can
// contain both levels. Both DirectStorage CPU codecs must read either.
#[test]
fn fastest_and_default_streams_are_interchangeable() {
    let old = codec(Level::Default);
    let fast = codec(Level::Fastest);
    for input in [random(65537), blocks(7 << 16), blocks(192)] {
        for encoder in [&old, &fast] {
            let mut stream = Vec::new();
            encoder.compress(&input, &mut stream).unwrap();
            for reader in [&fast, &old] {
                let mut output = Vec::new();
                reader.decompress_cpu(&stream, input.len(), &mut output).unwrap();
                assert_eq!(output, input);
            }
        }
    }
}
