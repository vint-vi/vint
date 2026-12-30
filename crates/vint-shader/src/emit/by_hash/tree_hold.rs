// SPDX-License-Identifier: GPL-3.0-or-later
//! `VINT_TREE_HOLD=1`: the far version of a tree stays until the camera is closer. Off by
//! default, and not tried in the game yet.
//!
//! The four tree culls draw the far versions. Each tree has a bit in a table the title writes.
//! With the bit clear the far version stays at any near distance. With it set, it fades out as
//! the camera comes from `end + band` to `end`, by distance alone: nothing there asks whether
//! the near version is being drawn. In a recording a tree was gone for about a third of a
//! second between the two. That the near version arrived late is the likely reading, not proven.
//!
//! Here the far version of a tree with the bit set fades out from `0.7 * end + band` to
//! `0.7 * end`, so the two overlap over the distance between. The cost: both are drawn there.
//! Trees with the bit clear, and the fade at the far end, stay as they are.
//!
//! The title's code, and what replaces it in the same bytes (`d` is v5, or v17 in the
//! imposter-only cull; `t` is v6, or v19):
//!
//! ```text
//! s_mov_b32 s14, 1e-7                     s_mov_b32 s14, 0.7
//! v_fma_mix_f32 d, sel_lo(t), s11, 0      (kept) end
//! v_fma_mix_f32 v21, sel_lo(t), s11, s14  v_mul_legacy_f32 d, s14, d
//!                                         v_add_f32 t, s10, d
//! v_fma_mix_f32 t, sel_lo(t), s11, s10    v_add_f32 v21, 1e-7, d
//! v_max_f32 t, t, v21                     (kept) no empty band
//! ```
//!
//! This file is not part of the translator's identity: see `tree_edges.rs`.

use super::Code;
use std::sync::LazyLock;

pub(super) fn rules() -> &'static [Code] {
    static ON: LazyLock<bool> =
        LazyLock::new(|| std::env::var("VINT_TREE_HOLD").as_deref() == Ok("1"));
    if *ON { RULES } else { &[] }
}

/// The literal of the `s_mov_b32`: how much of the title's distance is kept.
const KEEP: &[u32] = &[0.7f32.to_bits()];
const BAND: &[u32] = &[0x0E0A_0A0E, 0x060C_0A0A, 0x062A_0AFF, 0x33D6_BF95];
const BAND_IMPOSTER: &[u32] = &[0x0E22_220E, 0x0626_220A, 0x062A_22FF, 0x33D6_BF95];

#[rustfmt::skip]
const RULES: &[Code] = &[
    // 55679a0547649d0b CS_Tree_BatchCull
    Code { len: 34816, fnv: 0x2db8_5394_b8b3_455d, from: 0x3e0, to: 0x3e4, words: KEEP },
    Code { len: 34816, fnv: 0x2db8_5394_b8b3_455d, from: 0x3ec, to: 0x3fc, words: BAND },
    // 7c9a6a83826cdfac CS_Tree_BatchCull_ValidateInst
    Code { len: 35008, fnv: 0x5522_5f5c_deae_23d4, from: 0x3e0, to: 0x3e4, words: KEEP },
    Code { len: 35008, fnv: 0x5522_5f5c_deae_23d4, from: 0x3ec, to: 0x3fc, words: BAND },
    // 21f7ad7863620328 CS_Tree_BatchCull_ValidateInstInv
    Code { len: 35008, fnv: 0x2f80_81ad_8b25_672f, from: 0x3e0, to: 0x3e4, words: KEEP },
    Code { len: 35008, fnv: 0x2f80_81ad_8b25_672f, from: 0x3ec, to: 0x3fc, words: BAND },
    // 89d08e561897d4e5 CS_Tree_BatchCull_ImposterOnly
    Code { len: 14208, fnv: 0x2dc0_458d_b297_d11d, from: 0x404, to: 0x408, words: KEEP },
    Code { len: 14208, fnv: 0x2dc0_458d_b297_d11d, from: 0x410, to: 0x420, words: BAND_IMPOSTER },
];

#[cfg(test)]
mod tests {
    use super::super::super::CODE;
    use super::*;

    #[test]
    fn four_culls_each_keep_their_length_and_meet_no_other_rule() {
        assert_eq!(RULES.len(), 8);
        for pair in RULES.chunks(2) {
            assert_eq!((pair[0].len, pair[0].fnv), (pair[1].len, pair[1].fnv));
            assert_eq!((pair[1].from - pair[0].to, pair[1].to - pair[1].from), (8, 16));
            assert!(pair.iter().all(|r| r.words.len() * 4 == r.to - r.from));
            assert!(!CODE.iter().any(|c| (c.len, c.fnv) == (pair[0].len, pair[0].fnv)));
        }
    }
}
