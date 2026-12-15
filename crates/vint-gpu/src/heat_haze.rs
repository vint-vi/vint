//! Neutralise just the regular heat mask. The title's underwater pass is
//! separate. Dilation, diffusion, fog, colour and velocity still execute.

use crate::picture_program;
use vint_shader::{HwStage, gfx10};

const PROGRAM: &str = "0ae87df57872cddbc5e709be23237ef4ecada2cdfc664d55a821c785746b777b";

pub(crate) const PROGRAMS: [&str; 1] = picture_program::ids([PROGRAM]);

pub(crate) fn matches(hash: &str) -> bool {
    PROGRAMS.contains(&hash)
}

pub(crate) fn disabled_container(
    bytes: &[u8],
    hash: &str,
) -> Result<Option<Vec<u8>>, &'static str> {
    if !matches(hash) {
        return Ok(None);
    }
    picture_program::variant(bytes, PROGRAM, HwStage::Ps, edits)
}

// The four final FMACs blend the reprojected previous heat mask into the
// current one. Set their destinations to zero before export conversion.
// Zero remains zero through the dilation maxima and denotes no heat in
// each distance band. Neither export instructions nor coverage change.
fn edits(code: &[u8]) -> Vec<(usize, u32)> {
    let Ok(ins) = gfx10::decode(code) else {
        return vec![];
    };
    let Some((_, tail)) = ins.split_last_chunk::<10>() else {
        return vec![];
    };
    if tail[4].words != [0xbf80_0000]
        || tail[5].words != [0xbf80_0000]
        || tail[6].words != [0x5e00_3519]
        || tail[7].words != [0x5e02_311b]
        || tail[8].words != [0xf800_1c0f, 0x0000_0100]
        || tail[9].words != [0xbf81_0000]
    {
        return vec![];
    }
    let mut changes = Vec::with_capacity(4);
    for (i, dst) in [25u32, 26, 27, 24].into_iter().enumerate() {
        let op = 0x5600_0000 | (dst << 17) | (i as u32 * 0x201);
        if tail[i].words != [op] {
            return vec![];
        }
        let mov_zero = 0x7e00_0280 | (dst << 17);
        changes.push((tail[i].offset, mov_zero));
    }
    changes
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Vec<u8> {
        [
            0x5632_0000u32,
            0x5634_0201,
            0x5636_0402,
            0x5630_0603,
            0xbf80_0000,
            0xbf80_0000,
            0x5e00_3519,
            0x5e02_311b,
            0xf800_1c0f,
            0x0000_0100,
            0xbf81_0000,
        ]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .collect()
    }

    #[test]
    fn zeroes_all_four_heat_weights_before_the_existing_colour_export() {
        let mut code = fixture();
        let changes = edits(&code);
        assert_eq!(changes.len(), 4);
        for (offset, word) in changes {
            code[offset..offset + 4].copy_from_slice(&word.to_le_bytes());
        }
        let ins = vint_shader::gfx10::decode(&code).unwrap();
        for (i, dst) in [25, 26, 27, 24].into_iter().enumerate() {
            assert_eq!(ins[i].text(false), format!("v_mov_b32 v{dst}, 0"));
        }
        assert_eq!(code[16..], fixture()[16..]);
        assert!(edits(&code).is_empty());
    }

    #[test]
    fn mismatched_output_or_partial_signature_stays_native() {
        for at in [0, 4, 8, 12, 24, 28, 32] {
            let mut code = fixture();
            code[at] ^= 1;
            assert!(edits(&code).is_empty());
        }
        assert!(edits(&[1, 2, 3]).is_empty());
    }

    #[test]
    fn leaves_underwater_and_shared_composites_alone() {
        assert!(matches(&PROGRAM[..16]));
        assert!(disabled_container(&[], &PROGRAM[..16]).is_err());
        for h in [
            "b2df6d3e752b4000",
            "a9f81cb27f8acf70",
            "731a39171b568298",
            "0ae8",
        ] {
            assert!(!matches(h));
            assert_eq!(disabled_container(&[], h), Ok(None));
        }
    }
}
