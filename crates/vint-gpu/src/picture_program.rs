//! Shared in-place repacking for private picture PSO variants. Leave the
//! original container, including its shader lookup identity, untouched.

use vint_shader::{Container, FourCC, HwStage, NativeProgram, gfx10};

type Edits = fn(&[u8]) -> Vec<(usize, u32)>;

/// Use the same short IDs as the PSO registry for the fast candidate test.
/// Variant creation still requires all 256 bits of the approved container.
pub(crate) const fn ids<const N: usize>(digests: [&'static str; N]) -> [&'static str; N] {
    let mut ids = [""; N];
    let mut i = 0;
    while i < N {
        ids[i] = digests[i].split_at(16).0;
        i += 1;
    }
    ids
}

fn single_program(bytes: &[u8], stage: HwStage) -> Result<NativeProgram, &'static str> {
    let container = Container::parse(bytes).map_err(|_| "invalid picture container")?;
    let part = container.part(FourCC::DXIL).ok_or("missing program")?;
    let mut programs = vint_shader::native_programs(part.data).map_err(|_| "invalid program")?;
    match programs.pop() {
        Some(p) if p.stage == stage && programs.is_empty() => Ok(p),
        _ => Err("unexpected program count or stage"),
    }
}

/// Allow exactly the requested instruction edits, retaining all metadata
/// and checking the post-export-patch form used during host translation.
pub(crate) fn variant(
    bytes: &[u8],
    digest: &str,
    stage: HwStage,
    edits: Edits,
) -> Result<Option<Vec<u8>>, &'static str> {
    if blake3::hash(bytes).to_hex().as_str() != digest {
        return Err("unrecognised program digest");
    }
    let mut expected = single_program(bytes, stage)?;
    let changes = edits(&expected.code);
    if changes.is_empty() {
        return Err("missing picture instruction pattern");
    }
    for &(at, word) in &changes {
        let dst = expected
            .code
            .get_mut(at..at + 4)
            .ok_or("invalid picture edit")?;
        dst.copy_from_slice(&word.to_le_bytes());
    }
    let patched = expected.patched_code();
    if changes
        .iter()
        .any(|&(at, word)| patched.get(at..at + 4) != Some(word.to_le_bytes().as_slice()))
        || gfx10::decode(&patched).is_err()
    {
        return Err("picture edits conflict with program export");
    }
    let mut copy = bytes.to_vec();
    if repack(&mut copy, edits) != changes.len() || single_program(&copy, stage)? != expected {
        return Err("incomplete picture variant");
    }
    Ok(Some(copy))
}

/// Deflate each changed native program back into its original XBCH slot.
/// Return the number of edited dwords actually packed. The caller verifies
/// complete replacement and discards the copy if any slot could not fit.
pub(crate) fn repack(container: &mut [u8], edits: Edits) -> usize {
    const XDAT: usize = 0x18;
    const NATIVE: u32 = 0x0d;
    const XBCH_HEADER: usize = 0x18;
    let u32_at = |b: &[u8], at: usize| {
        b.get(at..at + 4)
            .map(|w| u32::from_le_bytes(w.try_into().unwrap()))
    };
    let u64_at = |b: &[u8], at: usize| {
        b.get(at..at + 8)
            .map(|w| u64::from_le_bytes(w.try_into().unwrap()))
    };
    // Where the DXIL part's data lies in the container.
    let Some((part_at, part)) = Container::parse(container)
        .ok()
        .and_then(|c| c.part(FourCC::DXIL).map(|p| (p.offset + 8, p.data)))
    else {
        return 0;
    };
    let mut changed = 0;
    if part.get(XDAT..XDAT + 4) != Some(b"XDAT".as_slice()) {
        return 0;
    }
    let count = u32_at(part, XDAT + 4).unwrap_or(0).min(64) as usize;
    let mut blobs = Vec::new();
    for i in 0..count {
        let at = XDAT + 12 + 12 * i;
        if u32_at(part, at) == Some(NATIVE)
            && let (Some(offset), Some(size)) = (u32_at(part, at + 4), u32_at(part, at + 8))
        {
            let (start, size) = (offset as usize, size as usize);
            if part.get(start..start + size).is_some() {
                blobs.push((part_at + start, size));
            }
        }
    }
    for (at, size) in blobs {
        let Some(blob) = container.get(at..at + size) else {
            continue;
        };
        if blob.get(0..4) != Some(b"XBCH".as_slice()) {
            continue;
        }
        let (Some(packed), Some(unpacked)) = (u64_at(blob, 8), u64_at(blob, 16)) else {
            continue;
        };
        let (packed, unpacked) = (packed as usize, unpacked as usize);
        if unpacked > 16 << 20 || packed > size.saturating_sub(XBCH_HEADER) {
            continue;
        }
        let Some(mut code) = inflate(&blob[XBCH_HEADER..XBCH_HEADER + packed], unpacked) else {
            continue;
        };
        // The programs in the inflated blob, each patched where its code lies.
        let mut words = Vec::new();
        if let Ok(programs) = vint_shader::native_programs(&single_blob(blob)) {
            for p in programs
                .iter()
                .filter(|p| matches!(p.stage, HwStage::Ps | HwStage::Cs))
            {
                let found = edits(&p.code);
                if found.is_empty() || p.code.len() < 16 {
                    continue;
                }
                if let Some(start) = code
                    .windows(p.code.len())
                    .position(|w| w == p.code.as_slice())
                {
                    words.extend(found.into_iter().map(|(o, w)| (start + o, w)));
                }
            }
        }
        if words.is_empty() {
            continue;
        }
        for &(o, w) in &words {
            let Some(dst) = code.get_mut(o..o + 4) else {
                return 0;
            };
            dst.copy_from_slice(&w.to_le_bytes());
        }
        let mut stream = vec![0u8; zlib_rs::compress_bound(code.len())];
        let (stream, rc) =
            zlib_rs::compress_slice(&mut stream, &code, zlib_rs::DeflateConfig::new(9));
        if rc != zlib_rs::ReturnCode::Ok || XBCH_HEADER + stream.len() > size {
            tracing::warn!(
                new = stream.len(),
                slot = size,
                "picture variant did not fit its original slot"
            );
            continue;
        }
        let blob = &mut container[at..at + size];
        blob[8..16].copy_from_slice(&(stream.len() as u64).to_le_bytes());
        blob[XBCH_HEADER..XBCH_HEADER + stream.len()].copy_from_slice(stream);
        blob[XBCH_HEADER + stream.len()..].fill(0);
        changed += words.len();
    }
    changed
}

/// Reuse the native program reader for just this compressed blob. The
/// temporary XDAT header points to the unchanged original XBCH data.
fn single_blob(blob: &[u8]) -> Vec<u8> {
    let mut part = vec![0u8; 0x18];
    part.extend_from_slice(b"XDAT");
    part.extend_from_slice(&1u32.to_le_bytes());
    part.extend_from_slice(&0u32.to_le_bytes());
    let entry_end = part.len() + 12;
    part.extend_from_slice(&0x0du32.to_le_bytes());
    part.extend_from_slice(&(entry_end as u32).to_le_bytes());
    part.extend_from_slice(&(blob.len() as u32).to_le_bytes());
    part.extend_from_slice(blob);
    part
}

/// A zlib stream inflated to exactly `expected` bytes.
fn inflate(stream: &[u8], expected: usize) -> Option<Vec<u8>> {
    let mut out = vec![0u8; expected];
    let (got, rc) = zlib_rs::decompress_slice(&mut out, stream, zlib_rs::InflateConfig::default());
    (rc == zlib_rs::ReturnCode::Ok && got.len() == expected).then_some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Minimal synthetic compute container with three NOPs and s_endpgm.
    // No title files or GPU required. Layout follows vint_shader::native.
    fn fixture() -> Vec<u8> {
        let mut fssm = vec![0u8; 0x110];
        fssm[0..4].copy_from_slice(b"FSSM");
        fssm[4..8].copy_from_slice(&0x101u32.to_le_bytes());
        fssm[8..16].copy_from_slice(&0x100u64.to_le_bytes());
        let p = &mut fssm[16..];
        p[..8].copy_from_slice(&6u64.to_le_bytes());
        for slot in [8, 16, 24, 32, 40, 48, 72] {
            p[slot..slot + 8].copy_from_slice(&0xdead_beef_dead_beefu64.to_le_bytes());
        }
        p[0x60..0x68].copy_from_slice(&0x68u64.to_le_bytes());
        p[0x68..0x70].copy_from_slice(&0xf0u64.to_le_bytes());
        p[0x70..0x78].copy_from_slice(&16u64.to_le_bytes());
        for (dst, word) in p[0xf0..].chunks_exact_mut(4).zip([
            0xbf80_0000u32,
            0xbf80_0000,
            0xbf80_0000,
            0xbf81_0000,
        ]) {
            dst.copy_from_slice(&word.to_le_bytes());
        }
        let mut raw = vec![0u8; 0x180];
        raw[0..4].copy_from_slice(b"DXBC");
        raw[24..28].copy_from_slice(&0x180u32.to_le_bytes());
        raw[28..32].copy_from_slice(&1u32.to_le_bytes());
        raw[32..36].copy_from_slice(&36u32.to_le_bytes());
        raw[36..40].copy_from_slice(b"DXIL");
        raw[40..44].copy_from_slice(&(0x180u32 - 44).to_le_bytes());
        let part = &mut raw[44..];
        part[24..28].copy_from_slice(b"XDAT");
        part[28..32].copy_from_slice(&1u32.to_le_bytes());
        part[36..40].copy_from_slice(&13u32.to_le_bytes());
        part[40..44].copy_from_slice(&48u32.to_le_bytes());
        part[44..48].copy_from_slice(&256u32.to_le_bytes());
        let blob = &mut part[48..48 + 256];
        blob[0..4].copy_from_slice(b"XBCH");
        blob[4..8].copy_from_slice(&3u32.to_le_bytes());
        let (packed, status) =
            zlib_rs::compress_slice(&mut blob[24..], &fssm, zlib_rs::DeflateConfig::new(1));
        assert_eq!(status, zlib_rs::ReturnCode::Ok);
        let size = packed.len() as u64;
        blob[8..16].copy_from_slice(&size.to_le_bytes());
        blob[16..24].copy_from_slice(&(fssm.len() as u64).to_le_bytes());
        raw
    }

    #[test]
    fn changes_are_private_and_round_trip_without_altering_other_fields() {
        let raw = fixture();
        let saved = raw.clone();
        let digest = blake3::hash(&raw).to_hex();
        let change: Edits = |_| vec![(4, 0xbf80_0001)];
        let copy = variant(&raw, digest.as_str(), HwStage::Cs, change)
            .unwrap()
            .unwrap();
        assert_eq!(raw, saved);
        assert_eq!(raw.len(), copy.len());
        let mut expected = single_program(&raw, HwStage::Cs).unwrap();
        expected.code[4..8].copy_from_slice(&0xbf80_0001u32.to_le_bytes());
        assert_eq!(single_program(&copy, HwStage::Cs).unwrap(), expected);
        assert!(variant(&copy, digest.as_str(), HwStage::Cs, change).is_err());
        assert!(variant(&raw, digest.as_str(), HwStage::Ps, change).is_err());
        assert!(variant(&raw, digest.as_str(), HwStage::Cs, |_| vec![]).is_err());
    }

    #[test]
    fn invalid_blob_length_does_not_overflow_or_edit_the_container() {
        let mut raw = fixture();
        let offset = 44 + 48 + 8;
        raw[offset..offset + 8].copy_from_slice(&u64::MAX.to_le_bytes());
        let saved = raw.clone();
        assert_eq!(repack(&mut raw, |_| vec![(0, 0)]), 0);
        assert_eq!(saved, raw);
    }
}
