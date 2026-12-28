//! The title's depth of field off (opt-in: `VINT_DOF=off` removes it): the programs that work out a
//! pixel's circle of confusion end with a clamp to 23 pixels, `v_med3_f32 coc, x, low, 23.0`, `low` being
//! -23.0 (`s_mov_b32 low, -23.0` earlier) or 0 where one side only is wanted. Each such clamp becomes
//! `v_mov_b32 coc, 0` and two `s_nop` (the same three dwords): every pixel is in focus and the blur passes
//! have nothing to spread. (The shape and the words are from another GPL-3.0 project's switch of the same
//! effect.)
//!
//! The final composites can bypass the radius calculation or receive a signed
//! value from an earlier pass. Force their blend weight to zero as well.
//! Only the alternate container is changed. The original stays available for live restoration.
//! The translation cache keys the changed container on its own and the PSO cache keys the
//! actual shader code. Both variants retain the original program's name for diagnostics.

use crate::picture_program;
use vint_shader::{Container, FourCC, HwStage, gfx10};

const TILE_PS: &str = "1dca253e4b0cc674773370c00a31a408f1a52a4ec7fd6a1183f63814a7209846";
const BLEND_PS: &str = "456f02b52910aabccd472c45dfe50954af1fdafaad7cec82128ce21c7fda494d";
const COMPOSITE_CS: &str = "8bdf68156179f2a033efe7657725fae8d0665d3ae2307e903e62be7988b15d78";
const COMPOSITE_PS: &str = "fc1d3a0b71275bae385af97dcf0521f9e0ade2aab3d3e692bffd6005b51182d6";

pub(crate) fn matches(hash: &str) -> bool {
    PROGRAMS.binary_search(&hash).is_ok()
}

const MAX: u32 = 0x41b8_0000; // 23.0
const MIN: u32 = 0xc1b8_0000; // -23.0
const LITERAL: u32 = 0xff;
const ZERO: u32 = 0x80; // the inline constant 0
const NOP: u32 = 0xbf80_0000;

/// The words to change in `code` (a pixel or compute program's GFX10 code): byte offset and new word.
fn clamps(code: &[u8]) -> Vec<(usize, u32)> {
    let Ok(insns) = gfx10::decode(code) else {
        return Vec::new();
    };
    let mut lows: Vec<u32> = Vec::new();
    let mut out = Vec::new();
    for i in &insns {
        match *i.words.as_slice() {
            // s_mov_b32 s<d>, -23.0
            [w, MIN] if w & 0xff80_ffff == 0xbe80_03ff => lows.push((w >> 16) & 0x7f),
            // v_med3_f32 with no abs, clamp or output modifiers, its high bound the literal 23.0
            [w0, w1, MAX] if w0 >> 8 == 0x00d5_5700 && w1 >> 27 == 0 => {
                let (low, high) = ((w1 >> 9) & 0x1ff, (w1 >> 18) & 0x1ff);
                if high == LITERAL && (low == ZERO || lows.contains(&low)) {
                    let mov = 0x7e00_0200 | ((w0 & 0xff) << 17) | ZERO;
                    out.extend([(i.offset, mov), (i.offset + 4, NOP), (i.offset + 8, NOP)]);
                }
            }
            _ => {}
        }
    }
    out
}

// The horizontal tile reduction exports min/max CoC alongside actual depth.
// Leave the depth reduction and export alone.
fn tile_edits(code: &[u8]) -> Vec<(usize, u32)> {
    let edits = clamps(code);
    if edits.len() == 4 * 3 { edits } else { vec![] }
}

// All three composites double and saturate the thresholded weight, then
// test it before fetching blurred colour. The same register feeds either
// source alpha (indirect blend) or the final RGB interpolation. Zero it at
// the join, including paths that never executed the first radius clamp.
fn composite_edits(code: &[u8]) -> Vec<(usize, u32)> {
    let mut edits = clamps(code);
    if edits.len() != 2 * 3 {
        return vec![];
    }
    let Ok(ins) = gfx10::decode(code) else {
        return vec![];
    };
    let mut weights = ins.windows(3).filter_map(|w| {
        let [add, test, branch] = w else {
            unreachable!()
        };
        let reg = match add.words.as_slice() {
            [0xd503_8001, 0x0002_0301] => 1,
            [0xd503_8005, 0x0002_0b05] => 5,
            [0xd503_8007, 0x0002_0f07] => 7,
            _ => return None,
        };
        (test.words == [0x7c22_0080 | (reg << 9)] && branch.name() == Some("s_cbranch_execz"))
            .then_some((add.offset, reg))
    });
    let Some((at, reg)) = weights.next() else {
        return vec![];
    };
    if weights.next().is_some() {
        return vec![];
    }
    edits.extend([(at, 0x7e00_0280 | (reg << 17)), (at + 4, NOP)]);
    edits
}

fn count_clamps(bytes: &[u8]) -> Result<usize, &'static str> {
    let c = Container::parse(bytes).map_err(|_| "invalid DoF container")?;
    let part = c.part(FourCC::DXIL).ok_or("missing DoF program")?;
    let programs = vint_shader::native_programs(part.data).map_err(|_| "invalid DoF program")?;
    Ok(programs
        .iter()
        .filter(|p| matches!(p.stage, HwStage::Ps | HwStage::Cs))
        .map(|p| clamps(&p.code).len() / 3)
        .sum())
}

/// A private copy only for recognized programs with an actual clamp. Verify the
/// repacked bytes before admitting a second pipeline. A zero-clamp classification
/// pass reads the neutral radius from an earlier pass and needs no variant.
pub(crate) fn disabled_container(
    bytes: &[u8],
    hash: &str,
) -> Result<Option<Vec<u8>>, &'static str> {
    if !matches(hash) {
        return Ok(None);
    }
    // A copy of each for study (`VINT_DOF_DUMP=<folder>`): the archive keeps most of them compressed.
    if let Some(dir) = std::env::var_os("VINT_DOF_DUMP")
        && &blake3::hash(bytes).to_hex()[..16] == hash
    {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(
            std::path::Path::new(&dir).join(format!("{hash}.dxbc")),
            bytes,
        );
    }
    match hash {
        "1dca253e4b0cc674" => {
            return picture_program::variant(bytes, TILE_PS, HwStage::Ps, tile_edits);
        }
        "456f02b52910aabc" => {
            return picture_program::variant(bytes, BLEND_PS, HwStage::Ps, composite_edits);
        }
        "8bdf68156179f2a0" => {
            return picture_program::variant(bytes, COMPOSITE_CS, HwStage::Cs, composite_edits);
        }
        "fc1d3a0b71275bae" => {
            return picture_program::variant(bytes, COMPOSITE_PS, HwStage::Ps, composite_edits);
        }
        _ => {}
    }
    let before = count_clamps(bytes)?;
    if before == 0 {
        return Ok(None);
    }
    let mut out = bytes.to_vec();
    let changed = repack(&mut out);
    if changed != before || count_clamps(&out)? != 0 {
        return Err("incomplete DoF clamp replacement");
    }
    tracing::info!(
        program = hash,
        clamps = changed,
        "depth of field: one of its programs met"
    );
    Ok(Some(out))
}

/// Three edited dwords per recognised circle-of-confusion clamp.
fn repack(container: &mut [u8]) -> usize {
    crate::picture_program::repack(container, clamps) / 3
}

/// The title's programs that work out or use a circle of confusion, by the name of their container
/// ([`crate::pipeline`]'s hash; the containers carry no names): its depth of field passes, the colour copies
/// that store the circle beside the colour, and the temporal resolves that weigh by it.
pub(crate) const PROGRAMS: [&str; 26] = [
    "03c01507703d7449", // DepthOfField: CS_MainBlur
    "0e0a8a266fe79a4a", // CS_SkipComposite
    "1dca253e4b0cc674", // PS_ClassificationTileDownsampleHorizontal
    "291822a279c07067", // CS_DOF2TileClassificationDownsample8x8
    "2b17036bf3a1d615", // CS_TileClassificationNeighborhood3x3
    "2d6aa72e59ad512f", // CS_PrefilterBoundaryColorFullRes
    "317f9d22d946ff2e", // CS_TileClassificationDownsample8x8
    "3e899614f7e93280", // CS_SkipPrefilterColor
    "445c61b3089eb8f0", // CS_TileClassificationNeighborhoodBoundaryWithLookingGlassMask
    "44fdeb707f882b7d", // CS_PrefilterBoundaryColor
    "456f02b52910aabc", // PS_CompositeIndirectDrawBlend
    "4786c6423491f17d", // PS_CopyColorAndCoC
    "625d0224090f4914", // CS_PrefilterColor
    "6aa0d2e1c65940f3", // CS_TileClassificationDownsample3x3
    "71a05a51672e23a0", // CS_SimpleMainBlur
    "83d6b67393c1aa6d", // TAA: CS_SceneColorTemporalResolveDOFAware
    "857144d087e8dbcb", // TAA: CS_SceneColorTemporalResolveWithLumaDOFAware
    "8bdf68156179f2a0", // CS_Composite
    "b2b1ea29bc3987db", // TAA: CS_SceneColorTemporalResolveDualOutputWithLumaDOFAware
    "c89f7bd38af4f529", // TAA: CS_SceneColorTemporalResolveDualOutputDOFAware
    "e080e6a7cfb63a5b", // CS_ResetIndirectArgsBuffer
    "eeed5064d5ad1c77", // CS_PrefilterColorFullRes
    "f83f0ca30c60c3ac", // CS_TileClassificationNeighborhood3x3WithLookingGlassMask
    "f8a6133bfedc5759", // CS_TileClassificationNeighborhoodBoundary
    "f987c56098b9faff", // PS_DownsampleColorAndCoC
    "fc1d3a0b71275bae", // PS_Composite
];

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|w| w.to_le_bytes()).collect()
    }

    #[test]
    fn the_circle_of_confusion_clamps_become_zero() {
        // `s_mov_b32 s8, -23.0` ; `v_med3_f32 v1, v2, s8, 23.0` ; `v_med3_f32 v7, v7, 0, 23.0` ;
        // one from s9, which holds no -23.0, left alone ; s_endpgm.
        let code = bytes(&[
            0xbe88_03ff,
            0xc1b8_0000,
            0xd557_0001,
            0x03fc_1102,
            0x41b8_0000,
            0xd557_0007,
            0x03fd_0107,
            0x41b8_0000,
            0xd557_0002,
            0x03fc_1302,
            0x41b8_0000,
            0xbf81_0000,
        ]);
        assert_eq!(
            clamps(&code),
            [
                (8, 0x7e02_0280),
                (12, NOP),
                (16, NOP),
                (20, 0x7e0e_0280),
                (24, NOP),
                (28, NOP)
            ]
        );
    }

    #[test]
    fn composites_zero_the_final_weight_before_sampling_and_keep_the_branch() {
        for (add, src, test, zero) in [
            (0xd503_8001, 0x0002_0301, 0x7c22_0280, 0x7e02_0280),
            (0xd503_8005, 0x0002_0b05, 0x7c22_0a80, 0x7e0a_0280),
            (0xd503_8007, 0x0002_0f07, 0x7c22_0e80, 0x7e0e_0280),
        ] {
            let mut words = [
                0xbe88_03ff,
                MIN,
                0xd557_0003,
                0x03fc_1104,
                MAX,
                add,
                src,
                test,
                0xbf88_0003,
                0xd557_0003,
                0x03fc_1103,
                MAX,
                0xbf81_0000,
            ];
            let mut code = bytes(&words);
            let edits = composite_edits(&code);
            assert_eq!(edits.len(), 8);
            for (offset, word) in edits {
                code[offset..offset + 4].copy_from_slice(&word.to_le_bytes());
            }
            assert_eq!(
                code,
                bytes(&[
                    0xbe88_03ff,
                    MIN,
                    0x7e06_0280,
                    NOP,
                    NOP,
                    zero,
                    NOP,
                    test,
                    0xbf88_0003,
                    0x7e06_0280,
                    NOP,
                    NOP,
                    0xbf81_0000,
                ])
            );
            assert!(gfx10::decode(&code).is_ok());
            words[7] ^= 0x200; // compare a different register
            assert!(composite_edits(&bytes(&words)).is_empty());
        }
    }

    #[test]
    fn tile_reduction_needs_all_four_radii_and_a_known_container() {
        let mut words = [0xd557_0007, 0x03fd_0107, MAX].repeat(4);
        words.push(0xbf81_0000);
        assert_eq!(tile_edits(&bytes(&words)).len(), 12);
        assert!(tile_edits(&bytes(&words[3..])).is_empty());
        for digest in [TILE_PS, BLEND_PS, COMPOSITE_CS, COMPOSITE_PS] {
            let key = &digest[..16];
            assert!(super::matches(key));
            assert_eq!(
                disabled_container(&bytes(&words), key),
                Err("unrecognised program digest")
            );
        }
    }

    #[test]
    fn the_list_is_of_program_names() {
        assert!(PROGRAMS.windows(2).all(|p| p[0] < p[1]));
        assert!(PROGRAMS.iter().all(|h| super::matches(h)));
        assert_eq!(disabled_container(&[], "1234567890abcdef"), Ok(None));
        assert!(disabled_container(&[], PROGRAMS[0]).is_err());
        assert!(
            PROGRAMS
                .iter()
                .all(|h| h.len() == 16 && h.bytes().all(|c| c.is_ascii_hexdigit()))
        );
    }

    /// On dumped containers (`VINT_DOF_TEST=<folder>`): each repacked, read back by the shader crate's own
    /// reader, and no clamp left where some were.
    #[test]
    fn dumped_containers_repack() {
        let Some(dir) = std::env::var_os("VINT_DOF_TEST") else {
            return;
        };
        let mut total = 0;
        for e in std::fs::read_dir(dir).unwrap() {
            let path = e.unwrap().path();
            let bytes = std::fs::read(&path).unwrap();
            let hash = blake3::hash(&bytes).to_hex();
            let before: usize = programs(&bytes).iter().map(|c| clamps(c).len() / 3).sum();
            let variant = disabled_container(&bytes, &hash[..16]).unwrap();
            assert_eq!(variant.is_some(), before != 0);
            let Some(variant) = variant else { continue };
            let after: usize = programs(&variant).iter().map(|c| clamps(c).len() / 3).sum();
            println!(
                "{} clamps {before} left {after}",
                path.file_name().unwrap().to_string_lossy()
            );
            assert_eq!(after, 0, "every clamp found was zeroed");
            total += before;
        }
        assert!(total > 0);
    }

    fn programs(bytes: &[u8]) -> Vec<Vec<u8>> {
        let c = Container::parse(bytes).unwrap();
        vint_shader::native_programs(c.part(FourCC::DXIL).unwrap().data)
            .unwrap()
            .into_iter()
            .map(|p| p.code)
            .collect()
    }
}
