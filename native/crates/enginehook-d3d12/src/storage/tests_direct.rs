//! VINT, 2026-12-30. CPU tests of the exact archive decoder and upload heap.

use super::*;

fn packed(data: &[u8]) -> Vec<u8> {
    let mut out = vec![0; zlib_rs::compress_bound(data.len())];
    let (stream, code) = zlib_rs::compress_slice(&mut out, data, zlib_rs::DeflateConfig::default());
    assert_eq!(code, zlib_rs::ReturnCode::Ok);
    stream.to_vec()
}

#[test]
fn custom_inflate_rejects_damage_and_wrong_sizes() {
    let mut decoder = Decompressor::new();
    let raw = vec![17; 65536];
    let mut stream = packed(&raw);
    for size in [raw.len() - 1, raw.len() + 1] {
        assert_eq!(inflate_geometry(&mut decoder, &stream, &mut vec![0; size]), Err(SIZE));
    }
    let mut dest = vec![0; raw.len()];
    assert_eq!(inflate_geometry(&mut decoder, &stream[..stream.len() - 4], &mut dest), Err(DECODE));
    *stream.last_mut().unwrap() ^= 1;
    assert_eq!(inflate_geometry(&mut decoder, &stream, &mut dest), Err(DECODE));
}

#[test]
fn custom_inflate_uses_scratch_for_write_combined_destinations() {
    let raw: Vec<_> = (0..65536).map(|i| (i * 17) as u8).collect();
    let mut source = packed(&raw);
    let mut dest = vec![111; raw.len()];
    let mut scratch = Scratch::default();
    let request = CustomRequest {
        format: ffi::FORMAT_ZLIB as u8, flags: ffi::DEST_IN_UPLOAD_HEAP,
        source_size: source.len() as u64, source: source.as_ptr(),
        dest_size: dest.len() as u64, dest: dest.as_mut_ptr(), ..Default::default()
    };
    // SAFETY: both vectors outlive this call and do not overlap.
    unsafe { scratch.decode(&request) }.unwrap();
    assert_eq!(dest, raw);
    dest.fill(111);
    *source.last_mut().unwrap() ^= 1;
    // SAFETY: same as above. Refresh pointers after modifying their contents.
    let bad = CustomRequest { source: source.as_ptr(), dest: dest.as_mut_ptr(), ..request };
    assert_eq!(unsafe { scratch.decode(&bad) }, Err(DECODE));
    assert!(dest.iter().all(|&byte| byte == 111));
}
