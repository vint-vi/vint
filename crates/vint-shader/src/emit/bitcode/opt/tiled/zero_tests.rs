//! Allow RDNA's magnitude test in selected pixel and compute programs.
//! A shared predicate can survive for branches and other products. Only
//! its use in this OR becomes a source modifier of the pair's minimum.

use super::{Bin, DEAD, FOLD, Module, Op, REUSE, TypeDef, V, pred, rows, rows::Check};
use crate::emit::{self, by_hash, lower, tuning};
use std::sync::OnceLock;

#[path = "zero_chains.rs"]
mod chains;

const TARGETS: [u64; 8] = [
    0x5cf0_0dc3_9042_edaf,
    0x6608_1415_3af4_3185,
    0x48e7_4d16_cbfa_45e3,
    0x21e7_1a82_55a2_3fba,
    0xe3bc_c531_6b65_b7b0,
    0xa944_b2f7_3276_0372,
    0x1702_071f_810b_ed34,
    0x1cd9_bc63_4417_a981,
];
const REQUIRED: u32 = DEAD | FOLD | REUSE;

fn selected(hash: u64) -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    cfg!(test)
        && TARGETS.contains(&hash)
        && *ON.get_or_init(chains::enabled)
        && (emit::shader_opt() | tuning::extra(hash)) & REQUIRED == REQUIRED
        && emit::host_is_amd_vendor()
        && lower::tiled_rdna()
        && emit::host_rdna_float() & emit::rdna::MAX_MIN != 0
}

pub(in crate::emit) fn feed(hash: u64, f: &mut by_hash::Feed) -> bool {
    if !selected(hash) {
        return false;
    }
    f.u64(19);
    rows::feed(f);
    f.list(
        chains::digest(hash, include_str!("zero_tests.rs")).as_bytes(),
        |f, &b| f.u8(b),
    );
    true
}

impl Module {
    pub(in crate::emit) fn zero_tests(&mut self, passes: u32) {
        let hash = by_hash::current_hash();
        if passes & REQUIRED == REQUIRED && selected(hash) {
            let (shared, total) = self.combine_shared_zero_pairs();
            chains::run(self, hash);
            if cfg!(test) && std::env::var_os("VINT_NATIVE_AUDIT").is_some_and(|v| v == "1") {
                eprintln!("zero tests {hash:016x} shared={shared} total={total}");
            }
        }
    }

    pub(super) fn combine_shared_zero_pairs(&mut self) -> (usize, usize) {
        let uses = Check(self).uses();
        let mut copied = vec![false; uses.len()];
        let mut owner = vec![usize::MAX; self.insts.len()];
        let mut shared = 0;
        for b in 0..self.blocks.len() {
            for &i in &self.blocks[b].body {
                owner[i as usize] = b;
            }
            let old = std::mem::take(&mut self.blocks[b].body);
            self.blocks[b].body.reserve(old.len());
            for i in old {
                if let Op::Bin(Bin::Or, V::Inst(a), V::Inst(d)) = self.insts[i as usize].op
                    && owner[a as usize] == b
                    && owner[d as usize] == b
                    && let Some((other, unique)) = match (uses[a as usize], uses[d as usize]) {
                        (1, 2..) => Some((d, a)),
                        (2.., 1) => Some((a, d)),
                        _ => None,
                    }
                    && let Some((x, zero)) = self.ordered_zero_input(other)
                    && self.ordered_zero_input(unique).is_some()
                {
                    // Keep the original i1 at all other uses, even if they
                    // leave the block. The existing pass turns this private
                    // copy directly into abs(x). Remove the original
                    // only when every single consumer was a qualifying OR.
                    let local = self.cmp(b, pred::OEQ, x, zero);
                    self.insts[i as usize].op = Op::Bin(Bin::Or, local, V::Inst(unique));
                    copied[other as usize] = true;
                    shared += 1;
                }
                self.blocks[b].body.push(i);
            }
        }
        let total = self.combine_zero_pairs();
        if shared != 0 {
            // The first DEAD pass has already compacted function IDs.
            // Only prune predicates made dead here, using fresh use counts.
            let after = Check(self).uses();
            for block in &mut self.blocks {
                block.body.retain(|&i| {
                    let j = i as usize;
                    !copied.get(j).copied().unwrap_or(false) || after[j] != 0
                });
            }
        }
        (shared, total)
    }

    fn ordered_zero_input(&self, i: u32) -> Option<(V, V)> {
        let Op::Cmp(pred::OEQ, x, zero) = self.insts[i as usize].op else {
            return None;
        };
        (matches!(self.types[self.type_of(x).0 as usize], TypeDef::Float)
            && self.float_bits(zero) == Some(0))
        .then_some((x, zero))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::emit::{bitcode::Term, shader::Shader};

    #[test]
    fn zero_tests_preserve_another_branch_and_reject_unordered_comparisons() {
        for (pred_a, pred_d, across, expected) in [
            (pred::OEQ, pred::OEQ, false, 1),
            (pred::UEQ, pred::OEQ, false, 0),
            (pred::OEQ, pred::UEQ, false, 0),
            (pred::OEQ, pred::OEQ, true, 0),
        ] {
            let mut s = Shader::new(false);
            let m = &mut s.m;
            let (first, second, last, exit) =
                (s.entry, m.new_block(), m.new_block(), m.new_block());
            let (x, y, zero) = (m.f32(1), m.f32(0x7fc0_0001), m.f32(0));
            let a = m.cmp(first, pred_a, x, zero);
            let b = if across { second } else { first };
            let d = m.cmp(b, pred_d, y, zero);
            let either = m.bin(b, Bin::Or, d, a);
            m.terminate(first, Term::CondBr(a, second, exit));
            m.terminate(second, Term::CondBr(either, last, exit));
            m.terminate(last, Term::Ret);
            m.terminate(exit, Term::Ret);
            assert_eq!(m.combine_shared_zero_pairs(), (expected, expected));
            assert!(matches!(m.blocks[first].term, Some(Term::CondBr(v, ..)) if v == a));
            assert!(
                matches!(Check(m).op(a), Some(Op::Cmp(p, v, z)) if (*p,*v,*z)==(pred_a,x,zero))
            );
            assert_eq!(
                matches!(Check(m).op(either), Some(Op::Cmp(pred::OEQ, ..))),
                expected == 1
            );
        }
    }

    #[test]
    fn zero_tests_keep_two_shared_predicates_and_unchanged_guards() {
        let mut s = Shader::new(false);
        let m = &mut s.m;
        let (b, mid, last, exit) = (s.entry, m.new_block(), m.new_block(), m.new_block());
        let (x, y, zero) = (m.f32(1), m.f32(0x8000_0000), m.f32(0));
        let a = m.cmp(b, pred::OEQ, x, zero);
        let d = m.cmp(b, pred::OEQ, y, zero);
        let either = m.bin(b, Bin::Or, a, d);
        m.terminate(b, Term::CondBr(either, mid, exit));
        m.terminate(mid, Term::CondBr(a, last, exit));
        m.terminate(last, Term::CondBr(d, mid, exit));
        m.terminate(exit, Term::Ret);
        assert_eq!(m.combine_shared_zero_pairs(), (0, 0));
        assert!(matches!(Check(m).op(either), Some(Op::Bin(Bin::Or, x, y)) if (*x,*y)==(a,d)));
    }
}
