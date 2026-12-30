//! Merge the two mutually exclusive index exports without moving any
//! allocation, barrier or wave call. A loop or return before the request
//! does not need to be proved dead for this local rewrite. All original
//! paths through the prefix remain byte-for-byte the same in the IR.

use super::{
    Check, Exchange, Mode, Module, Op, Term, Tree, V, by_hash, dominates, pred, successors,
};
use std::sync::OnceLock;

pub(super) fn variant(hash: u64) -> Option<Mode> {
    super::grouped::variant(hash).or_else(|| {
        PROGRAMS
            .binary_search(&hash)
            .is_ok()
            .then_some(Mode::Suffix)
    })
}

pub(super) fn active() -> bool {
    super::selected(by_hash::current_hash()) == Some(Mode::Suffix)
}

// Some producers already branch on their unsigned primitive limit
// before the writer selection. Only the select is then local to the
// gate. Reuse the comparison where it is, preserving every other use.
pub(super) fn existing_test(check: &Check<'_>, x: &Exchange, skip: u32) -> Option<u32> {
    let &Op::Select(V::Inst(cmp), _, _) = check.op(V::Inst(skip))? else {
        return None;
    };
    if !matches!(check.op(V::Inst(cmp))?, Op::Cmp(pred::IUGT, ..)) {
        return None;
    }
    let mut b = x.header;
    while x.tree.idom[b] != b && x.tree.idom[b] != usize::MAX {
        b = x.tree.idom[b];
        let block = &check.0.blocks[b];
        if block.body.contains(&cmp) {
            return matches!(block.term, Some(Term::CondBr(V::Inst(i), ..)) if i == cmp)
                .then_some(cmp);
        }
    }
    None
}

// A return outside this region leaves the original program just as it
// did before. Inside it require a single entry, one exit dominated by the
// original commit, and forward edges only. The caller still proves all
// LDS accesses and effects, the exact thread-zero request, fallback,
// output dominance and that only one emit can execute per physical lane.
pub(super) fn closed_tail(m: &Module, tree: &Tree, header: usize, commit: usize) -> bool {
    let mut inside = vec![false; m.blocks.len()];
    let mut visited = vec![false; m.blocks.len()];
    inside[header] = true;
    let mut returned = false;
    for &b in &tree.order {
        visited[b] = true;
        if !inside[b] {
            continue;
        }
        if b != header && tree.preds[b].iter().any(|&p| !inside[p]) {
            return false;
        }
        if matches!(m.blocks[b].term, Some(Term::Ret)) {
            if returned || !dominates(tree, commit, b) {
                return false;
            }
            returned = true;
        }
        for &next in successors(m.blocks[b].term).iter() {
            if visited[next] {
                return false;
            }
            inside[next] = true;
        }
    }
    returned && inside[commit]
}

// Keep existing translated-stage keys on the original source digests.
// Strip only these additive selection and scope hooks. Other edits to
// the shared exchange proof still affect all its users.
pub(super) fn allocation_source() -> &'static str {
    static BEFORE: OnceLock<String> = OnceLock::new();
    BEFORE.get_or_init(|| {
        let mut source = super::outdoor::allocation().to_string();
        // The replay-only selector leaves the V5/V6/V7 geometry code unchanged.
        source = source
            .replacen("cfg!(test).then(|| *MODE.get_or_init(", "(*MODE.get_or_init(", 1)
            .replacen(")).flatten()?;", "))?;", 1);
        let newline = if source.contains("\r\n") { "\r\n" } else { "\n" };
        for hook in [
            "#[path = \"mesh_suffix.rs\"]\nmod suffix;\n",
            "    Suffix = 6,\n",
            "    if mode == Mode::Suffix {\n        return suffix::variant(hash);\n    }\n",
            "                Ok(\"6\") => Some(Mode::Suffix),\n",
            "    if mode == Mode::Suffix {\n        return suffix::feed(f);\n    }\n",
            "        if suffix::active() {\n            return self.exchange_scope(true, true);\n        }\n",
            "        self.exchange_scope(grouped_mode, false)\n    }\n\n    fn exchange_scope(&self, grouped_mode: bool, suffix_only: bool) -> Option<Exchange> {\n",
            "                && !suffix_only\n",
            "!suffix_only && ",
            "        if suffix_only && !suffix::closed_tail(m, &tree, header, commit) {\n            return None;\n        }\n",
            " || mode == Mode::Suffix",
        ] {
            source = source.replacen(&hook.replace('\n', newline), "", 1);
        }
        source.replacen(
            "suffix::indices_source().as_bytes()",
            "include_bytes!(\"mesh_indices.rs\")",
            1,
        )
    })
}

#[test]
fn replay_gate_does_not_change_geometry_rule_keys() {
    let source = allocation_source();
    assert!(source.contains("(*MODE.get_or_init("));
    assert!(source.contains("))?;"));
    assert!(!source.contains("cfg!(test).then("));
    assert!(!source.contains(")).flatten()?;"));
}

pub(super) fn grouped_source() -> &'static str {
    static BEFORE: OnceLock<String> = OnceLock::new();
    BEFORE.get_or_init(|| {
        include_str!("mesh_grouped.rs")
            .replacen(
                "super::suffix::indices_source().as_bytes()",
                "include_bytes!(\"mesh_indices.rs\").as_slice()",
                1,
            )
            .replacen(
                "super::suffix::allocation_source().to_string()",
                "include_str!(\"mesh_allocation.rs\").to_string()",
                1,
            )
            .replacen(
                "super::suffix::allocation_source().as_bytes()",
                "include_bytes!(\"mesh_allocation.rs\").as_slice()",
                1,
            )
            .replacen(
                "super::suffix::grouped_source().as_bytes()",
                "include_bytes!(\"mesh_grouped.rs\").as_slice()",
                1,
            )
    })
}

pub(super) fn indices_source() -> &'static str {
    static BEFORE: OnceLock<String> = OnceLock::new();
    BEFORE.get_or_init(|| {
        let mut source = include_str!("mesh_indices.rs").to_string();
        let newline = if source.contains("\r\n") { "\r\n" } else { "\n" };
        for (new, old) in [
            ("pub(super) mod tests {", "mod tests {"),
            ("pub(in super::super) fn pair(", "fn pair("),
            (
                "        self.index_join_with(super::suffix::active())\n    }\n\n    pub(super) fn index_join_with(&self, suffix: bool) -> Option<Join> {\n",
                "",
            ),
            (
                "        let (cmp, skip_if) = match select.body.as_slice() {\n            &[cmp, skip] => (cmp, skip),\n            &[skip] if suffix => (super::suffix::existing_test(self, &x, skip)?, skip),\n            _ => return None,",
                "        let &[cmp, skip_if] = select.body.as_slice() else {\n            return None;",
            ),
            (
                "[skip_if, clear, store].contains(&i)\n            || (i == cmp && select.body.len() == 2)",
                "[cmp, skip_if, clear, store].contains(&i)",
            ),
        ] {
            source = source.replacen(&new.replace('\n', newline), &old.replace('\n', newline), 1);
        }
        source
    })
}

pub(super) fn feed(f: &mut by_hash::Feed) -> bool {
    for source in [
        super::outdoor::allocation().as_bytes(),
        include_bytes!("mesh_grouped.rs").as_slice(),
        include_bytes!("mesh_indices.rs").as_slice(),
        super::outdoor::suffix().as_bytes(),
    ] {
        f.list(blake3::hash(source).as_bytes(), |f, &b| f.u8(b));
    }
    true
}

#[cfg(test)]
mod tests {
    use super::super::{indices::tests::pair, tests::fixture};
    use super::*;

    #[test]
    fn independent_suffix_selection_preserves_earlier_variants() {
        assert!(PROGRAMS.windows(2).all(|w| w[0] < w[1]));
        for id in PROGRAMS {
            assert_eq!(super::super::variant(id, Mode::Grouped), None);
            assert_eq!(super::super::variant(id, Mode::Suffix), Some(Mode::Suffix));
        }
        for id in super::super::PROGRAMS
            .into_iter()
            .chain(super::super::EXTENDED)
            .chain(super::super::indices::PROGRAMS)
            .chain([0xff2a_fa5e_9a46_0ff0, 0])
        {
            assert_eq!(variant(id), super::super::variant(id, Mode::Grouped));
        }
    }

    #[test]
    fn retained_comparison_must_guard_the_prefix_and_only_local_select_may_be_bypassed() {
        for case in [
            "valid",
            "wrong predicate",
            "no branch",
            "escape",
            "non-dominating",
        ] {
            let mut shader = pair("");
            let entry = shader.entry;
            let m = &mut shader.m;
            let x = Check(m).exchange().unwrap();
            let Term::CondBr(_, _, gate) = m.blocks[x.set.block].term.unwrap() else {
                panic!()
            };
            let cmp = m.blocks[gate].body.remove(0);
            let skip = m.blocks[gate].body[0];
            let branch = m.new_block();
            let owner = if case == "non-dominating" {
                branch
            } else {
                entry
            };
            m.blocks[owner].body.push(cmp);
            let cond = if case == "wrong predicate" {
                pred::IULT
            } else {
                pred::IUGT
            };
            let (one, zero) = (m.i32(1), m.i32(0));
            m.insts[cmp as usize].op = Op::Cmp(cond, one, zero);
            let v = if case == "no branch" || owner != entry {
                m.bool(true)
            } else {
                V::Inst(cmp)
            };
            m.terminate(entry, Term::CondBr(v, branch, x.header));
            m.terminate(branch, Term::Br(x.header));
            if case == "escape" {
                let exit = *x.tree.order.last().unwrap();
                m.select(exit, V::Inst(skip), one, zero);
            }
            assert!(Check(m).index_join_with(false).is_none());
            let plan = Check(m).index_join_with(true);
            assert_eq!(plan.is_some(), case == "valid", "{case}");
            if let Some(plan) = plan {
                plan.apply(m);
                assert!(m.blocks[entry].body.contains(&cmp));
                assert!(
                    matches!(m.blocks[entry].term, Some(Term::CondBr(V::Inst(i), ..)) if i == cmp)
                );
                assert!(
                    matches!(Check(m).op(V::Inst(skip)), Some(Op::Select(V::Inst(i), ..)) if *i == cmp)
                );
            }
        }
    }

    #[test]
    fn a_prefix_exit_does_not_allow_aliases_or_exits_within_the_exchange() {
        for case in [
            "clean",
            "write",
            "bypass",
            "reenter",
            "second return",
            "loop",
        ] {
            let (mut shader, _) = fixture("early exit");
            let m = &mut shader.m;
            let check = Check(m);
            assert!(check.checked_exchange(false).is_none());
            assert!(check.checked_exchange(true).is_none());
            // The fixture normally shares its final exit with the early
            // branch. Split them so that the suffix has one entry.
            let entry = shader.entry;
            let Term::CondBr(test, old, header) = m.blocks[entry].term.unwrap() else {
                panic!()
            };
            let abort = m.new_block();
            m.terminate(abort, Term::Ret);
            m.terminate(entry, Term::CondBr(test, abort, header));
            let proof = Check(m).exchange_scope(true, true).unwrap();
            let commit = proof.set.block;
            match case {
                "write" => {
                    let zero = m.i32(0);
                    let ptr = m.element(entry, super::super::V::Global(0), zero);
                    m.store(entry, ptr, zero);
                }
                "bypass" => m.terminate(entry, Term::CondBr(test, commit, header)),
                "reenter" => m.terminate(old, Term::Br(header)),
                "second return" => {
                    let Term::CondBr(_, dummy, _) = m.blocks[commit].term.unwrap() else {
                        panic!()
                    };
                    m.terminate(dummy, Term::Ret);
                }
                "loop" => {
                    let b = m.new_block();
                    m.terminate(entry, Term::CondBr(test, abort, b));
                    m.terminate(b, Term::CondBr(test, b, header));
                }
                _ => {}
            }
            let result = Check(m).exchange_scope(true, true);
            assert_eq!(result.is_some(), matches!(case, "clean" | "loop"), "{case}");
            if let Some(after) = result {
                assert_eq!(after.header, header);
                assert_eq!(after.set.id, proof.set.id);
                assert_eq!(
                    after.writes_and_barrier.map(|s| s.id),
                    proof.writes_and_barrier.map(|s| s.id)
                );
                assert!(matches!(m.blocks[abort].term, Some(Term::Ret)));
            }
        }
    }
}

// SDK-audited active producers. The earlier 36 retain their earlier rules.
const PROGRAMS: [u64; 296] = [
    0x016f_74d6_6ac8_fed1,
    0x020e_ba4a_fd28_c84b,
    0x0250_4681_3305_851c,
    0x02a1_fac6_9125_ab5e,
    0x04b9_be37_56e8_f41c,
    0x0539_3503_e723_97a3,
    0x0750_cb2d_975c_7563,
    0x090e_fc0c_ef5e_b988,
    0x093c_6454_6c55_554e,
    0x0984_ba44_a05f_d0fb,
    0x09dc_db58_6493_777a,
    0x0b07_acf2_9ee4_d693,
    0x0b15_0579_54f1_321e,
    0x0bbc_f742_3a85_189c,
    0x0c6c_5a3a_58e6_616b,
    0x0cbe_6b2e_e9a4_3fc6,
    0x0d9d_1c59_733d_6340,
    0x0f73_a9ae_763e_96e2,
    0x0fc9_954a_60d3_6723,
    0x1023_bb37_0c76_7302,
    0x14b2_29d6_926f_3e6b,
    0x14c0_0e88_8b4d_f658,
    0x1591_e054_b91e_2c30,
    0x15ac_5676_f196_0a40,
    0x1617_bda5_757a_7804,
    0x18bb_b989_c875_c8fb,
    0x1911_a126_54d5_fc2a,
    0x1921_f28e_f78e_3a4b,
    0x1c0f_661c_9c0e_ea75,
    0x1cde_c21b_1ce2_b1a7,
    0x1d15_96be_c433_ed11,
    0x1da1_eb98_2221_4321,
    0x1da5_c483_6082_6443,
    0x1e0f_5b00_8739_cedd,
    0x2005_608c_4d89_4b16,
    0x21bd_0083_6e1d_fae5,
    0x244c_a58c_1365_0317,
    0x2451_8bdb_6829_3f69,
    0x26b2_464c_69fa_6d77,
    0x26d1_6674_15d4_754b,
    0x27a2_d27f_76cc_5b15,
    0x2841_6f24_b28f_7fd7,
    0x2954_5c7a_dbb4_e5d4,
    0x2cc3_f162_6ef3_682f,
    0x2ee0_26ab_4e20_bbd5,
    0x3002_311a_f982_6339,
    0x319e_a2cf_d3d2_94a6,
    0x3329_8f35_0b29_352f,
    0x350f_2eb9_7ff3_219c,
    0x36c3_747e_54a2_a277,
    0x37f3_63f0_a5dc_d806,
    0x380b_405d_dff5_e093,
    0x3839_9c46_0697_b9ae,
    0x38ad_582f_523f_d7cf,
    0x38d7_a05a_71b6_88dd,
    0x3a93_976a_475b_8bdb,
    0x3b40_8d7e_675f_ddc5,
    0x3c58_e939_3d9e_4736,
    0x3ce1_5f2b_d17b_699c,
    0x3ce7_3e45_a9c3_4935,
    0x3d73_7a1c_2dbc_5e6b,
    0x3d87_83a4_4ba8_d08e,
    0x3e69_92c0_64c7_2c10,
    0x3fd4_17e7_d6f5_5114,
    0x3fe3_bd96_22ef_16b2,
    0x4114_54b3_7e58_d4ed,
    0x4131_44fb_9d62_e37e,
    0x4164_86b9_157d_5fdc,
    0x4170_f789_bc86_1bde,
    0x41ad_ad2e_2f9b_03e3,
    0x41f0_4527_507d_7f25,
    0x4332_a100_adad_3d40,
    0x43c9_2378_a1d4_222d,
    0x45f0_8139_6c2c_59ba,
    0x4616_c1b5_011f_1d90,
    0x4729_0dd6_5198_197a,
    0x49fe_055e_2658_e688,
    0x4ad4_d68d_43e8_f614,
    0x4adf_a13b_ea1c_556a,
    0x4c8d_9b5b_cc24_f746,
    0x4ee9_5a55_be9e_fb2f,
    0x4ef3_5022_ff26_c5bb,
    0x50b9_f962_f662_1bf3,
    0x51ac_2cdd_c9a9_0c46,
    0x51ff_151f_75cd_5759,
    0x52db_3970_3ea0_fef6,
    0x5515_7e53_6826_fe12,
    0x5611_868d_9668_1884,
    0x56a8_4ca7_3fca_9a9c,
    0x5987_4b28_fd64_363d,
    0x5b27_231e_b77b_cec0,
    0x5cbc_ffe7_dfa1_8da4,
    0x5e05_41f5_01b3_a036,
    0x60a5_0def_d311_ed8d,
    0x6123_a24a_0d45_f0d1,
    0x612e_7f2f_39c4_feb5,
    0x6308_3c77_7948_927a,
    0x635d_fc09_d27a_c433,
    0x63d6_8809_6c0f_8579,
    0x656f_dcac_1e85_f2ea,
    0x6591_0106_1154_b1f0,
    0x65f7_7591_e75b_781c,
    0x6670_1e22_0d8b_3132,
    0x66f8_3daa_f909_79bd,
    0x674e_860f_9713_b8ce,
    0x685b_26d3_f28b_a636,
    0x689d_1d66_b398_73b8,
    0x690b_1a0a_50bf_cbe1,
    0x6937_838f_6f0a_9992,
    0x69b5_e096_3916_727e,
    0x69d2_6490_01d0_2e9f,
    0x69d8_e183_10c2_60e4,
    0x6b57_e37f_e499_c6e7,
    0x6baf_9e1f_9b16_8934,
    0x6be5_82cb_5252_bc65,
    0x6e86_994d_d014_2d9f,
    0x7311_c8b6_e8b6_acba,
    0x736b_337d_48bc_0c57,
    0x742e_e914_4751_4bdf,
    0x74a7_0fe5_06ca_b1ae,
    0x7596_a400_7e37_2293,
    0x75ca_820c_7d95_b359,
    0x75dd_8eca_4899_1f6f,
    0x7749_2131_325f_d00e,
    0x78f6_2086_8e3b_de75,
    0x7972_997d_15fd_9e69,
    0x79ca_203f_0816_c7c9,
    0x7b9b_a95f_12d6_dc3b,
    0x7c7f_1f67_3844_7dec,
    0x7df9_3cf7_3545_c643,
    0x7eef_b872_d56b_b1d8,
    0x7f5b_9f20_86a4_3c01,
    0x7f7b_42a2_1c8e_68e3,
    0x80e6_426b_cce9_ceb7,
    0x8201_6fee_2f83_e844,
    0x8228_bad3_c320_157c,
    0x824d_c195_6e7e_38b6,
    0x8258_5ef9_bcdc_4f9f,
    0x8321_0228_2628_1144,
    0x832c_4758_16c3_0320,
    0x8361_a471_72e5_2f1d,
    0x844f_22cb_8257_a385,
    0x84f2_6a52_a0d1_6172,
    0x8563_c39d_693b_36d0,
    0x857b_2e13_c9cc_107f,
    0x862c_8f72_a7bd_f751,
    0x8678_d3f4_3fd2_b498,
    0x867e_5203_05f7_03b2,
    0x86b7_d191_2899_c047,
    0x8755_8b78_c758_0ac2,
    0x8783_6f07_b3b9_8e3d,
    0x8827_97cb_b499_9358,
    0x8883_8524_63c3_c70d,
    0x88aa_1ffc_c2d1_79f2,
    0x88de_84f9_d867_4fa5,
    0x8903_6e16_fa08_1505,
    0x8973_6274_90ff_e1a2,
    0x8977_1a8c_9b01_b095,
    0x899b_c578_934b_c5be,
    0x8a1d_ba33_b00f_c298,
    0x8c0c_0024_c3c5_57dc,
    0x8c47_6a7a_09eb_2f0c,
    0x8c8f_0165_ddd5_199d,
    0x8cb8_6661_966f_b6a5,
    0x9197_6f07_0701_5815,
    0x9214_ed39_1b7f_8483,
    0x9232_e679_014b_64c0,
    0x93b7_1eca_ee34_1239,
    0x94d3_b7ad_ff15_6e18,
    0x94e5_56bd_891d_dd88,
    0x9573_449d_8eca_34c4,
    0x9630_030a_53ec_d8ce,
    0x9735_6b4f_cf9f_bb3f,
    0x98f8_0c44_e029_ee25,
    0x9963_6165_17ea_7bab,
    0x9aff_566c_a0fa_7c98,
    0x9b1c_4962_b856_3f63,
    0x9b89_a04a_a543_7ac8,
    0x9c7a_8b08_e9fa_748a,
    0x9d63_a413_75b8_2d3e,
    0x9dba_6712_6e05_1d99,
    0x9e35_84ab_cc81_9e6c,
    0x9e7c_5b43_68f6_aabb,
    0x9f1f_9587_5944_d82a,
    0x9fac_e328_4b08_13a6,
    0xa03d_ed4d_f6fa_7f8e,
    0xa066_9b30_ea1c_e181,
    0xa108_118d_1cfe_4b92,
    0xa264_22c0_1dcf_5612,
    0xa4e0_1ec2_edc1_766b,
    0xa50e_bb76_790c_ecc5,
    0xa5a6_5da1_ad3c_d81a,
    0xa62a_bba7_a1c3_5478,
    0xa657_e35d_dede_6595,
    0xa663_584c_a599_3a5d,
    0xa6f7_1be5_fde7_9621,
    0xa83d_c955_b7fb_a106,
    0xa8e5_e4f0_2080_1f78,
    0xa9c0_a7dc_863d_3f6e,
    0xaa01_7fca_6b1f_eb21,
    0xab56_a3ca_a428_829c,
    0xab86_c58d_fc01_72fa,
    0xadad_836e_0cab_90b1,
    0xadb3_ace5_98f9_5ee2,
    0xae3d_0039_f994_f11f,
    0xaf6d_42b8_0481_c3a5,
    0xb185_6bbc_5da3_0a9a,
    0xb188_c597_5f64_f080,
    0xb292_e589_19da_c60a,
    0xb340_a286_4901_65b3,
    0xb354_dadf_022c_b415,
    0xb438_a839_d450_2479,
    0xb45b_71b1_4fb3_c5c1,
    0xb471_c603_c04c_8ed9,
    0xb5c1_5e48_df87_9c61,
    0xb723_4704_1b00_6e92,
    0xb864_f695_1c78_6447,
    0xba02_be12_3eaf_8227,
    0xba17_fa9b_8671_76ec,
    0xba8d_52f4_ea1a_1bac,
    0xba98_65c7_1b8d_1947,
    0xbabb_8f7e_f413_ec3b,
    0xbad2_9c92_addf_a881,
    0xbb57_5c21_7fa3_9741,
    0xbcf6_1fb3_80f0_b1c1,
    0xbe51_31f1_197d_06f4,
    0xc0e0_5791_8b4c_b893,
    0xc0f0_db84_d228_f441,
    0xc126_caab_3b3f_9686,
    0xc18c_d310_64bf_3032,
    0xc357_0035_1e9e_92f1,
    0xc464_3041_646f_95d8,
    0xc4ce_2b54_5c60_9ecd,
    0xc5cb_8831_e005_73bd,
    0xc5ff_a556_ab92_6155,
    0xc7d6_de70_cb73_254d,
    0xc7ed_e3ef_60c9_fa72,
    0xc881_e543_ae1c_b529,
    0xc894_89af_d89e_e7f0,
    0xc908_001e_7117_c686,
    0xc962_201c_ddbd_d7dd,
    0xc98d_45f9_c075_7861,
    0xc9de_e8dc_4ad0_7dd4,
    0xcce4_aede_b2a0_45b8,
    0xce44_033f_4c26_7581,
    0xceac_53a1_7bd3_3fec,
    0xcf77_42eb_b435_2857,
    0xcf9e_a039_f3cd_b04d,
    0xd151_4c88_b0af_c854,
    0xd27a_28b2_a81e_6227,
    0xd463_2447_5c33_409b,
    0xd46a_6877_9249_8e95,
    0xd70d_71e1_01ff_8672,
    0xd84e_50da_d3dc_0a3e,
    0xd9ab_e24a_d7bf_e920,
    0xd9b6_b034_9db3_f236,
    0xda22_b2ad_fd4f_76d3,
    0xdab5_c088_9d67_030a,
    0xdb11_1b08_9ace_c79c,
    0xdb48_35a3_6444_9a45,
    0xdb6d_4c82_2a48_2415,
    0xdbbc_6ccc_5696_3935,
    0xdd7a_65a2_d5c7_0fe4,
    0xe135_eaf3_9576_263a,
    0xe4f1_80d7_0ad8_4a74,
    0xe59d_263e_a2af_2987,
    0xe63c_35e6_d930_1ca8,
    0xe6fa_69d4_e90a_75f8,
    0xe729_c472_e7de_8d75,
    0xe831_c973_bd33_5f0d,
    0xe846_8d7d_f5c4_e670,
    0xe8ac_ddeb_40f1_4cdf,
    0xea2f_944e_3742_721c,
    0xeaf1_0cec_1f79_b330,
    0xee50_f0b7_5e76_19c8,
    0xeea2_1ef2_9543_7d8e,
    0xef53_53ad_d296_9464,
    0xf0c7_efd2_aceb_2aaa,
    0xf25c_5ab5_336d_f711,
    0xf2d5_722d_81ba_830b,
    0xf33c_c810_7c7d_896c,
    0xf454_8212_e71d_1e87,
    0xf507_ff49_d4aa_dd4b,
    0xf580_4c93_b00e_a73e,
    0xf607_be37_ee4f_ba77,
    0xf698_acc9_d4fa_6bba,
    0xf841_ad74_ec6e_7367,
    0xf8e4_1b8e_fc62_65f2,
    0xf9fd_1dbc_92f3_28cf,
    0xfa74_6ce8_f67d_ac96,
    0xfb4e_ce57_6123_f573,
    0xfc77_1261_a157_cb70,
    0xfd08_d25a_8c75_5b78,
    0xfdd4_57cb_5a6f_39a8,
    0xfee9_ff4d_c2e5_a1ff,
    0xffe3_c803_34de_0d3f,
];
