//! Backwards analysis of select arms inspired by larp-more-better's
//! bitcode_passes.rs (GPL-3.0-or-later). Retain a small intersection of
//! conditions from *all* users of a value. Do not move instructions, infer
//! uniformity or assume anything about the values of inactive lanes.

use super::{
    Bin, DEAD, FOLD, MdDef, Module, Op, REUSE, Term, V, for_each_operand, map_operands, resolve,
};
use crate::emit::{self, by_hash, lower, tuning};
use std::sync::OnceLock;

const TARGETS: [u64; 8] = [
    0x5cf0_0dc3_9042_edaf,
    0x6608_1415_3af4_3185,
    0x21e7_1a82_55a2_3fba,
    0xe3bc_c531_6b65_b7b0,
    0x1702_071f_810b_ed34,
    0x1cd9_bc63_4417_a981,
    0x87df_9971_1607_dd60,
    0x915e_d81e_a580_a276,
];
const REQUIRED: u32 = DEAD | FOLD | REUSE;

fn selected(hash: u64) -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    TARGETS.contains(&hash)
        && *ON.get_or_init(|| std::env::var_os("VINT_NATIVE_LANE_DEMAND").is_some_and(|v| v == "1"))
        && (emit::shader_opt() | tuning::extra(hash)) & REQUIRED == REQUIRED
        && emit::host_is_amd_vendor()
        && lower::tiled_rdna()
}

pub(in crate::emit) fn feed(hash: u64, f: &mut by_hash::Feed) -> bool {
    if !selected(hash) {
        return false;
    }
    f.u64(20);
    f.list(
        blake3::hash(include_bytes!("lane_demand.rs")).as_bytes(),
        |f, &b| f.u8(b),
    );
    true
}

// Losing a fact only costs an optimization. A positive entry represents
// a true SSA predicate, a negative entry represents false. Zero is empty.
#[derive(Default, Clone, Copy)]
struct Need([i32; 4]);

impl Need {
    fn add(&mut self, m: &Module, v: V, yes: bool) {
        let V::Inst(i) = v else { return };
        let fact = (i as i32 + 1) * if yes { 1 } else { -1 };
        if self.0.contains(&fact) {
            return;
        }
        let Some(empty) = self.0.iter_mut().find(|p| **p == 0) else {
            return;
        };
        *empty = fact;
        match m.insts[i as usize].op {
            Op::Bin(Bin::And, a, b) if yes => {
                self.add(m, a, true);
                self.add(m, b, true);
            }
            Op::Bin(Bin::Or, a, b) if !yes => {
                self.add(m, a, false);
                self.add(m, b, false);
            }
            Op::Bin(Bin::Xor, a, b) if m.int_k(b) == Some((1, 1)) => self.add(m, a, !yes),
            _ => (),
        }
    }
    fn known(self, v: V) -> Option<bool> {
        let V::Inst(i) = v else { return None };
        let x = i as i32 + 1;
        match (self.0.contains(&x), self.0.contains(&-x)) {
            (true, false) => Some(true),
            (false, true) => Some(false),
            _ => None,
        }
    }
    fn record(self, all: &mut [Option<Need>], v: V) {
        if let V::Inst(i) = v {
            let old = all[i as usize].get_or_insert(self);
            for fact in &mut old.0 {
                if !self.0.contains(fact) {
                    *fact = 0;
                }
            }
        }
    }
}

fn local(m: &Module, op: &Op) -> bool {
    match op {
        Op::Bin(..) | Op::Cast(..) | Op::Cmp(..) => true,
        Op::Call(f, args) => match m.funcs[*f as usize]
            .name
            .strip_prefix("dx.op.")
            .and_then(|s| s.split('.').next())
        {
            // Derivatives also use unary.f32 and observe neighbouring lanes.
            Some("unary") => args
                .first()
                .and_then(|&v| m.int_k(v))
                .is_some_and(|(width, code)| width == 32 && matches!(code, 6..=29)),
            Some(
                "binary" | "tertiary" | "unaryBits" | "isSpecialFloat" | "legacyF16ToF32"
                | "legacyF32ToF16",
            ) => true,
            _ => false,
        },
        _ => false,
    }
}

impl Module {
    pub(in crate::emit) fn lane_demand(&mut self, passes: u32) {
        let hash = by_hash::current_hash();
        if passes & REQUIRED == REQUIRED && selected(hash) {
            let n = self.elide_masked_selects();
            if std::env::var_os("VINT_NATIVE_AUDIT").is_some_and(|v| v == "1") {
                eprintln!("lane demand {hash:016x} removed={n}");
            }
        }
    }

    fn elide_masked_selects(&mut self) -> usize {
        if self.blocks.is_empty() {
            return 0;
        }
        let mut uses = vec![None; self.insts.len()];
        let mut repl = vec![None; self.insts.len()];
        let all = Need::default();
        // Phi edges can cross iterations. Treat each input as fully
        // observable before visiting the remaining, acyclic use graph.
        for block in &self.blocks {
            for &id in &block.phis {
                for_each_operand(&self.insts[id as usize].op, |v| all.record(&mut uses, v));
            }
            if let Some(Term::CondBr(c, ..)) = block.term {
                all.record(&mut uses, c);
            }
        }
        for md in &self.mds {
            if let MdDef::Value(_, v) = *md {
                all.record(&mut uses, v);
            }
        }
        let mut count = 0;
        for &b in self.dominator_tree().order.iter().rev() {
            for &i in self.blocks[b].body.iter().rev() {
                let op = &self.insts[i as usize].op;
                let need = uses[i as usize].unwrap_or_default();
                if let Op::Select(c, t, f) = *op {
                    if let Some(yes) = need.known(c) {
                        let value = if yes { t } else { f };
                        repl[i as usize] = Some(value);
                        need.record(&mut uses, value);
                        count += 1;
                    } else {
                        all.record(&mut uses, c);
                        for (yes, v) in [(true, t), (false, f)] {
                            let mut arm = need;
                            arm.add(self, c, yes);
                            arm.record(&mut uses, v);
                        }
                    }
                } else {
                    // No facts cross a wave operation, address, resource
                    // access or output, including sample gradients.
                    let input = if local(self, op) { need } else { all };
                    for_each_operand(op, |v| input.record(&mut uses, v));
                }
            }
        }
        if count != 0 {
            for block in &mut self.blocks {
                block.body.retain(|&i| repl[i as usize].is_none());
                for &i in &block.body {
                    map_operands(&mut self.insts[i as usize].op, |v| resolve(&repl, v));
                }
            }
        }
        count
    }
}

#[test]
fn lane_demand_requires_a_common_predicate_on_every_consumer() {
    use crate::emit::{bitcode::pred, shader::Shader};
    for (operator, extra, expected) in [
        (Bin::And, false, 1),
        (Bin::Or, false, 0),
        (Bin::And, true, 0),
    ] {
        let mut s = Shader::new(false);
        let m = &mut s.m;
        let b = s.entry;
        let (x, y, z) = (m.i32(1), m.i32(2), m.i32(3));
        let p = m.cmp(b, pred::NE, x, y);
        let q = m.cmp(b, pred::NE, y, z);
        let c = m.bin(b, operator, p, q);
        let inner = m.select(b, p, x, y);
        let sum = m.bin(b, Bin::Add, inner, z);
        let outer = m.select(b, c, sum, y);
        let end = m.new_block();
        let alt = m.new_block();
        let cond = m.cmp(b, pred::NE, outer, if extra { inner } else { y });
        m.terminate(b, Term::CondBr(cond, end, alt));
        m.terminate(end, Term::Ret);
        m.terminate(alt, Term::Ret);
        assert_eq!(m.elide_masked_selects(), expected);
        let V::Inst(i) = sum else { unreachable!() };
        assert!(
            matches!(m.insts[i as usize].op, Op::Bin(Bin::Add, v, _) if v == if expected == 1 {x} else {inner})
        );
    }
}

#[test]
fn lane_demand_stops_at_derivatives_even_with_a_pure_attribute() {
    use crate::emit::{bitcode::Attr, shader::Shader};
    let mut s = Shader::new(true);
    let x = s.m.f32(0);
    for (opcode, pure) in [
        (6, true),
        (83, false),
        (84, false),
        (85, false),
        (86, false),
    ] {
        let v = s.op(s.entry, "unary.f32", Attr::ReadNone, s.t.f32, opcode, &[x]);
        let V::Inst(i) = v else { unreachable!() };
        assert_eq!(local(&s.m, &s.m.insts[i as usize].op), pure);
    }
}
