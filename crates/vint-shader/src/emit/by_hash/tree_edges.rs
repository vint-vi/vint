// SPDX-License-Identifier: GPL-3.0-or-later
//! `VINT_TREE_EDGES=1`: every pixel of the distant tree programs (`PS_Octa*`) goes on to the
//! final discard. Off by default, and not confirmed in the game yet.
//!
//! On AMD cards a lane that a discard kills leaves the shader there. The live lanes of its quad
//! then lose the derivatives of the samples, and the `ds_swizzle_b32` differences, that follow,
//! which can draw a stepped outline in the sky around distant trees. Here the branch to the exit
//! (`s_cbranch_scc0`) becomes `s_nop`, and EXEC is made from the mask saved before the discard
//! instead of from the live mask (`s_mov_b64` for `s_wqm_b64`). The live mask still takes the
//! killed lanes out at the export. The cost: they run the rest of the program too.
//!
//! The first two rules go over the same programs' rules in `code.rs`, which avoid a GPU hang;
//! these come later in the order the rules are applied, so their words win. The loops are proven
//! either way: both take the plain mask, not the whole quads that the hang came from.
//!
//! This file is not part of the translator's identity. [`super::super::rules_for`] takes the
//! rules that apply, so the switch translates only these programs again.

use super::Code;
use std::sync::LazyLock;

pub(super) fn rules() -> &'static [Code] {
    static ON: LazyLock<bool> =
        LazyLock::new(|| std::env::var("VINT_TREE_EDGES").as_deref() == Ok("1"));
    if *ON { RULES } else { &[] }
}

#[rustfmt::skip]
const RULES: &[Code] = &[
    Code { len: 4480, fnv: 0x0114_740c_fc2b_567d, from: 0x3a4, to: 0x3ac, words: &[0xBF80_0000, 0xBE84_0400] }, // pixel 59b1ba494f18c894: over the rule in code.rs (s_mov_b64 s[4:5], s[44:45])
    Code { len: 4608, fnv: 0xc6c7_88c4_a9e3_a691, from: 0x3ac, to: 0x3b4, words: &[0xBF80_0000, 0xBE84_0400] }, // pixel b8ca32a6899b87fb: over the rule in code.rs (s_mov_b64 s[4:5], s[52:53])
    Code { len: 1856, fnv: 0x9b34_8562_2291_568f, from: 0x27c, to: 0x284, words: &[0xBF80_0000, 0xBE8C_0400] }, // pixel c7e1d6e5307bc44f (PS_OctaOrtho): s_nop (s_cbranch_scc0), s_mov_b64 s[12:13], s[0:1] (s_wqm_b64 s[12:13], s[36:37])
    Code { len: 2304, fnv: 0xa0e0_4cae_2a60_95fb, from: 0x280, to: 0x288, words: &[0xBF80_0000, 0xBEA2_0420] }, // pixel 4a399c417a239bc8 (PS_OctaOrthoVSplit): s_nop (s_cbranch_scc0), s_mov_b64 s[34:35], s[32:33] (s_wqm_b64 s[34:35], s[36:37])
    Code { len: 2304, fnv: 0xa0e0_4cae_2a60_95fb, from: 0x45c, to: 0x464, words: &[0xBF80_0000, 0xBE8C_0400] }, // pixel 4a399c417a239bc8 (PS_OctaOrthoVSplit): s_nop (s_cbranch_scc0), s_mov_b64 s[12:13], s[0:1] (s_wqm_b64 s[12:13], s[36:37])
    Code { len: 3584, fnv: 0xcaa0_a1f4_eb82_ce1a, from: 0x2a4, to: 0x2ac, words: &[0xBF80_0000, 0xBEBC_0400] }, // pixel 7115e46a79c78f98 (PS_Octa): s_nop (s_cbranch_scc0), s_mov_b64 s[60:61], s[0:1] (s_wqm_b64 s[60:61], s[64:65])
    Code { len: 3584, fnv: 0xcaa0_a1f4_eb82_ce1a, from: 0xac4, to: 0xacc, words: &[0xBF80_0000, 0xBE88_0400] }, // pixel 7115e46a79c78f98 (PS_Octa): s_nop (s_cbranch_scc0), s_mov_b64 s[8:9], s[0:1] (s_wqm_b64 s[8:9], s[64:65])
    Code { len: 4032, fnv: 0x7162_8dfd_39c1_2898, from: 0x2a8, to: 0x2b0, words: &[0xBF80_0000, 0xBEBE_043C] }, // pixel 659fe9cae59dbd88 (PS_OctaVsplit): s_nop (s_cbranch_scc0), s_mov_b64 s[62:63], s[60:61] (s_wqm_b64 s[62:63], s[64:65])
    Code { len: 4032, fnv: 0x7162_8dfd_39c1_2898, from: 0x484, to: 0x48c, words: &[0xBF80_0000, 0xBEBC_0400] }, // pixel 659fe9cae59dbd88 (PS_OctaVsplit): s_nop (s_cbranch_scc0), s_mov_b64 s[60:61], s[0:1] (s_wqm_b64 s[60:61], s[64:65])
    Code { len: 4032, fnv: 0x7162_8dfd_39c1_2898, from: 0xc90, to: 0xc98, words: &[0xBF80_0000, 0xBE88_0400] }, // pixel 659fe9cae59dbd88 (PS_OctaVsplit): s_nop (s_cbranch_scc0), s_mov_b64 s[8:9], s[0:1] (s_wqm_b64 s[8:9], s[64:65])
    Code { len: 3712, fnv: 0x0636_d8ac_3672_7567, from: 0x2a4, to: 0x2ac, words: &[0xBF80_0000, 0xBEBC_0400] }, // pixel afbd83c8d3eb99c3 (PS_OctaTint): s_nop (s_cbranch_scc0), s_mov_b64 s[60:61], s[0:1] (s_wqm_b64 s[60:61], s[64:65])
    Code { len: 3712, fnv: 0x0636_d8ac_3672_7567, from: 0xad4, to: 0xadc, words: &[0xBF80_0000, 0xBE88_0400] }, // pixel afbd83c8d3eb99c3 (PS_OctaTint): s_nop (s_cbranch_scc0), s_mov_b64 s[8:9], s[0:1] (s_wqm_b64 s[8:9], s[64:65])
    Code { len: 4160, fnv: 0x4a1d_1c89_72db_b69a, from: 0x2a8, to: 0x2b0, words: &[0xBF80_0000, 0xBEBE_043C] }, // pixel 3dd324679c102356 (PS_OctaTintVsplit): s_nop (s_cbranch_scc0), s_mov_b64 s[62:63], s[60:61] (s_wqm_b64 s[62:63], s[64:65])
    Code { len: 4160, fnv: 0x4a1d_1c89_72db_b69a, from: 0x484, to: 0x48c, words: &[0xBF80_0000, 0xBEBC_0400] }, // pixel 3dd324679c102356 (PS_OctaTintVsplit): s_nop (s_cbranch_scc0), s_mov_b64 s[60:61], s[0:1] (s_wqm_b64 s[60:61], s[64:65])
    Code { len: 4160, fnv: 0x4a1d_1c89_72db_b69a, from: 0xc9c, to: 0xca4, words: &[0xBF80_0000, 0xBE88_0400] }, // pixel 3dd324679c102356 (PS_OctaTintVsplit): s_nop (s_cbranch_scc0), s_mov_b64 s[8:9], s[0:1] (s_wqm_b64 s[8:9], s[64:65])
    Code { len: 5184, fnv: 0x9359_c944_f131_2426, from: 0x314, to: 0x31c, words: &[0xBF80_0000, 0xBEDC_0400] }, // pixel 15a9fb25edffaa51 (PS_OctaFire): s_nop (s_cbranch_scc0), s_mov_b64 s[92:93], s[0:1] (s_wqm_b64 s[92:93], s[88:89])
    Code { len: 5184, fnv: 0x9359_c944_f131_2426, from: 0xb34, to: 0xb3c, words: &[0xBF80_0000, 0xBE84_0400] }, // pixel 15a9fb25edffaa51 (PS_OctaFire): s_nop (s_cbranch_scc0), s_mov_b64 s[4:5], s[0:1] (s_wqm_b64 s[4:5], s[88:89])
    Code { len: 5632, fnv: 0x07ae_1381_10ca_9b52, from: 0x314, to: 0x31c, words: &[0xBF80_0000, 0xBED2_0450] }, // pixel 9f6cb640bd034080 (PS_OctaFireVsplit): s_nop (s_cbranch_scc0), s_mov_b64 s[82:83], s[80:81] (s_wqm_b64 s[82:83], s[88:89])
    Code { len: 5632, fnv: 0x07ae_1381_10ca_9b52, from: 0x4f0, to: 0x4f8, words: &[0xBF80_0000, 0xBEDC_0400] }, // pixel 9f6cb640bd034080 (PS_OctaFireVsplit): s_nop (s_cbranch_scc0), s_mov_b64 s[92:93], s[0:1] (s_wqm_b64 s[92:93], s[88:89])
    Code { len: 5632, fnv: 0x07ae_1381_10ca_9b52, from: 0xcfc, to: 0xd04, words: &[0xBF80_0000, 0xBE84_0400] }, // pixel 9f6cb640bd034080 (PS_OctaFireVsplit): s_nop (s_cbranch_scc0), s_mov_b64 s[4:5], s[0:1] (s_wqm_b64 s[4:5], s[88:89])
    Code { len: 5312, fnv: 0x7c42_b5ce_23b7_b46e, from: 0x314, to: 0x31c, words: &[0xBF80_0000, 0xBEDC_0400] }, // pixel 4357362076b955db (PS_OctaFireTint): s_nop (s_cbranch_scc0), s_mov_b64 s[92:93], s[0:1] (s_wqm_b64 s[92:93], s[88:89])
    Code { len: 5312, fnv: 0x7c42_b5ce_23b7_b46e, from: 0xb44, to: 0xb4c, words: &[0xBF80_0000, 0xBE88_0400] }, // pixel 4357362076b955db (PS_OctaFireTint): s_nop (s_cbranch_scc0), s_mov_b64 s[8:9], s[0:1] (s_wqm_b64 s[8:9], s[88:89])
    Code { len: 5760, fnv: 0xaf0a_6248_fe09_f0d3, from: 0x314, to: 0x31c, words: &[0xBF80_0000, 0xBED2_0450] }, // pixel 85ad487bbb432c90 (PS_OctaFireTintVsplit): s_nop (s_cbranch_scc0), s_mov_b64 s[82:83], s[80:81] (s_wqm_b64 s[82:83], s[88:89])
    Code { len: 5760, fnv: 0xaf0a_6248_fe09_f0d3, from: 0x4f0, to: 0x4f8, words: &[0xBF80_0000, 0xBEDC_0400] }, // pixel 85ad487bbb432c90 (PS_OctaFireTintVsplit): s_nop (s_cbranch_scc0), s_mov_b64 s[92:93], s[0:1] (s_wqm_b64 s[92:93], s[88:89])
    Code { len: 5760, fnv: 0xaf0a_6248_fe09_f0d3, from: 0xd08, to: 0xd10, words: &[0xBF80_0000, 0xBE88_0400] }, // pixel 85ad487bbb432c90 (PS_OctaFireTintVsplit): s_nop (s_cbranch_scc0), s_mov_b64 s[8:9], s[0:1] (s_wqm_b64 s[8:9], s[88:89])
    Code { len: 4480, fnv: 0x0114_740c_fc2b_567d, from: 0xdc4, to: 0xdcc, words: &[0xBF80_0000, 0xBE84_0400] }, // pixel 59b1ba494f18c894 (PS_OctaSLODReZ): s_nop (s_cbranch_scc0), s_mov_b64 s[4:5], s[0:1] (s_wqm_b64 s[4:5], s[44:45])
    Code { len: 4608, fnv: 0xc6c7_88c4_a9e3_a691, from: 0xdcc, to: 0xdd4, words: &[0xBF80_0000, 0xBE84_0400] }, // pixel b8ca32a6899b87fb (PS_OctaSLODFireReZ): s_nop (s_cbranch_scc0), s_mov_b64 s[4:5], s[0:1] (s_wqm_b64 s[4:5], s[52:53])
];

#[cfg(test)]
mod tests {
    use super::super::super::CODE;
    use super::*;

    #[test]
    fn rules_change_only_a_discards_branch_and_mask() {
        let mut programs: Vec<_> = RULES.iter().map(|r| (r.len, r.fnv)).collect();
        programs.sort_unstable();
        programs.dedup();
        assert_eq!((RULES.len(), programs.len()), (27, 12));
        for r in RULES {
            assert_eq!((r.to - r.from, r.words.len()), (8, 2));
            assert_eq!(r.words[0], super::super::super::S_NOP);
            assert_eq!(r.words[1] & 0xFF80_FF00, 0xBE80_0400, "s_mov_b64");
        }
    }

    /// The always-on rules that avoid the hang are there with the switch off, and this one's
    /// words cover them whole with it on.
    #[test]
    fn hang_rules_stay_and_are_covered() {
        for r in &RULES[..2] {
            let kept: Vec<_> = CODE
                .iter()
                .filter(|c| (c.len, c.fnv) == (r.len, r.fnv) && c.from < r.to && r.from < c.to)
                .collect();
            assert_eq!(kept.len(), 1);
            assert!(r.from <= kept[0].from && kept[0].to <= r.to);
        }
        for r in &RULES[2..] {
            assert!(!CODE.iter().any(|c| {
                (c.len, c.fnv) == (r.len, r.fnv) && c.from < r.to && r.from < c.to
            }));
        }
    }
}
