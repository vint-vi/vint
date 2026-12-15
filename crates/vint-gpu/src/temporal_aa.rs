//! Current-frame scene colour in the title's pre-upscale temporal resolve.
//! The off variant selects the same path used when there is no valid
//! history. This keeps both output encodings, DoF weighting, motion and
//! jitter inputs. FSR, mirror AA and the renderer mode stay independent.

use crate::picture_program;
use vint_shader::{HwStage, gfx10};

// TAA_Utilities scene-colour resolves (single/dual outputs, optional
// luminance and DoF). These are independent of the later upscaler.
const DIGESTS: [&str; 8] = [
    "1b1a62444e4ca639e55dc2de16c24487ec558702a0af1fb03ca991843a04cb74",
    "6529806404cec9852100b66f4cb719b7d97f663b5b6ddde68867663705bae83f",
    "83d6b67393c1aa6db4b1c7c6c73683911a88c0b746f8286012e7b2321e693578",
    "857144d087e8dbcbec2f5b8fe376c9c83cb511ecb38cb8de6c81d9678e550b70",
    "a8291de05d8b095c3332da4eba34455538fbd4b45a39d0e4dbe3f6916ad036b2",
    "b2b1ea29bc3987db889c22541b45e86481de5e650efbd1184b32744a7acd1d89",
    "c89f7bd38af4f529833045abea8732f255da67fe908637e7884511cdc3d0c790",
    "fecab3f50f335172981f38d86b766dc9e4465edd212b8e69d0c7629c5545ac08",
];

pub(crate) const PROGRAMS: [&str; DIGESTS.len()] = picture_program::ids(DIGESTS);

pub(crate) fn matches(hash: &str) -> bool {
    PROGRAMS.contains(&hash)
}

pub(crate) fn disabled_container(
    bytes: &[u8],
    hash: &str,
) -> Result<Option<Vec<u8>>, &'static str> {
    let Some(index) = PROGRAMS.iter().position(|&id| id == hash) else {
        return Ok(None);
    };
    picture_program::variant(bytes, DIGESTS[index], HwStage::Cs, edits)
}

// The in-bounds path reads the history-reset field at byte 16 of the
// resolve constants. A nonzero value normalises the current samples and
// branches to the common output code. Force that condition with unsigned
// s0 >= 0, leaving the title's constant buffer and branch targets intact.
fn edits(code: &[u8]) -> Vec<(usize, u32)> {
    let Ok(ins) = gfx10::decode(code) else {
        return vec![];
    };
    let mut found = Vec::new();
    for (i, window) in ins.windows(5).enumerate() {
        let [load, wait, cmp, branch, normalise] = window else {
            unreachable!()
        };
        if !matches!(
            load.words.as_slice(),
            [
                0xf420_000c | 0xf420_0010 | 0xf420_0012 | 0xf420_0014 | 0xf420_0016,
                0xfa00_0010
            ]
        ) || wait.words != [0xbf8c_c07f]
            || cmp.words != [0xbf07_8000]
        {
            continue;
        }
        // Luma variants additionally clear three auxiliary registers.
        let n = match (branch.words.as_slice(), normalise.words.as_slice()) {
            ([0xbf84_0006], [0x7e16_5501 | 0x7e16_551a]) => 6,
            ([0xbf84_0009], [0x7e02_551c]) => 9,
            _ => continue,
        };
        if let Some(join) = ins.get(i + 3 + n)
            && join.offset == branch.offset + n * 4
            && join.name() == Some("s_branch")
        {
            found.push((cmp.offset, 0xbf09_8000));
        }
    }
    if found.len() == 1 { found } else { vec![] }
}

#[cfg(test)]
mod tests {
    use super::*;

    // A miniature control-flow graph with a reset load, guard, six
    // one-dword instructions on the current-only path and a join.
    fn fixture() -> Vec<u8> {
        [
            0xf420_0010u32,
            0xfa00_0010,
            0xbf8c_c07f,
            0xbf07_8000,
            0xbf84_0006,
            0x7e16_551a,
            0x0e14_1716,
            0x0e0c_1715,
            0x0e0e_1718,
            0x0e0a_1701,
            0xbf82_0001,
            0xbf80_0000,
            0xbf81_0000,
        ]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect()
    }

    #[test]
    fn chooses_the_existing_no_history_path_without_touching_filter_or_stores() {
        let mut code = fixture();
        let expected = [(12, 0xbf09_8000)];
        assert_eq!(edits(&code), expected);
        code[12..16].copy_from_slice(&expected[0].1.to_le_bytes());
        let decoded = vint_shader::gfx10::decode(&code).unwrap();
        assert_eq!(decoded[2].text(false), "s_cmp_ge_u32 s0, 0");
        assert!(edits(&code).is_empty());
    }

    #[test]
    fn changed_reset_offset_or_guard_shape_is_rejected() {
        for (at, byte) in [(4, 20), (12, 1), (16, 7), (20, 0), (42, 0x80)] {
            let mut code = fixture();
            code[at] = byte;
            assert!(edits(&code).is_empty(), "accepted mutation at byte {at}");
        }
        assert!(edits(&[1, 2, 3]).is_empty());
    }

    #[test]
    fn only_scene_resolves_are_candidates() {
        for digest in DIGESTS {
            assert_eq!(digest.len(), 64);
            assert!(matches(&digest[..16]));
            assert!(disabled_container(&[], &digest[..16]).is_err());
        }
        // Mirror AA, motion reconstruction, disocclusion, separate TemporalAA.
        for hash in [
            "77f4be0b85760239",
            "11bbed94ee7a3243",
            "488b12f581b37bfc",
            "ac8367cf999810a6",
            "c89f",
        ] {
            assert!(!matches(hash));
            assert_eq!(disabled_container(&[], hash), Ok(None));
        }
    }
}
